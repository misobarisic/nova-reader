//! Cutting a decoded page into the tiles the window shows.
use super::*;

// Texture dimensions stay bounded while logical progress continues to refer
// to the original page. Full decode admission remains the engine's responsibility.
#[cfg(test)]
pub(super) fn display_tiles(pixels: &[u8], width: u32, height: u32) -> Vec<TileRow> {
    display_window_tiles(pixels, width, height, 0, height)
}

pub(super) fn same_response(previous: Option<&WeakPage>, current: &WeakPage) -> bool {
    previous.is_some_and(|previous| previous.strong_count() > 0 && previous.ptr_eq(current))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct TileRect {
    pub(super) left: u32,
    pub(super) top: u32,
    pub(super) width: u32,
    pub(super) height: u32,
    full_width: u32,
    pub(super) full_height: u32,
}

pub(super) struct PreparedTile {
    pub(super) rect: TileRect,
    // None retains the existing strip's image AND its Slint delegate.
    pub(super) pixels: Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>,
}

pub(super) fn tile_rects(plan: reader_engine::DisplayWindowPlan) -> Vec<TileRect> {
    let mut result = Vec::new();
    let mut top = plan.first_row;
    let end = plan.first_row + plan.rows;
    while top < end {
        // Sub-rects stay on the global upload grid (inside the 2,048-row strip
        // alignment), so overlapping windows share identical rects.
        let bottom =
            (top / reader_engine::DISPLAY_UPLOAD_ROWS + 1) * reader_engine::DISPLAY_UPLOAD_ROWS;
        let height = bottom.min(end) - top;
        for left in (0..plan.width).step_by(2048) {
            result.push(TileRect {
                left,
                top,
                width: 2048.min(plan.width - left),
                height,
                full_width: plan.width,
                full_height: plan.full_height,
            });
        }
        top += height;
    }
    result
}

pub(super) fn mount_tile(tile: PreparedTile) -> TileRow {
    let rect = tile.rect;
    TileRow {
        image: slint::Image::from_rgba8(tile.pixels.expect("new tile has pixels")),
        offset: rect.top as f32 / rect.full_height as f32,
        fraction: rect.height as f32 / rect.full_height as f32,
        left: rect.left as f32 / rect.full_width as f32,
        right: (rect.left + rect.width) as f32 / rect.full_width as f32,
        bottom: (rect.top + rect.height) as f32 / rect.full_height as f32,
    }
}

/// Preserve the model and surviving repeated items. Slint's renderer can cache
/// a dynamic image on its item, so a new model defeats image-handle reuse.
pub(super) fn reconcile_display_tiles(
    current: &ModelRc<TileRow>,
    previous: Option<reader_engine::DisplayWindowPlan>,
    prepared: Vec<PreparedTile>,
) -> Option<ModelRc<TileRow>> {
    let mut keys = previous.map(tile_rects).unwrap_or_default();
    let has_reuse = prepared.iter().any(|tile| tile.pixels.is_none());
    if has_reuse
        && (keys.len() != current.row_count()
            || prepared
                .iter()
                .any(|tile| tile.pixels.is_none() && !keys.contains(&tile.rect)))
    {
        return None;
    }
    let model = current.as_any().downcast_ref::<VecModel<TileRow>>();
    let owned = model
        .is_none()
        .then(|| ModelRc::new(VecModel::<TileRow>::default()));
    let model = match model {
        Some(model) => model,
        None if has_reuse => return None,
        None => owned
            .as_ref()
            .unwrap()
            .as_any()
            .downcast_ref::<VecModel<TileRow>>()
            .unwrap(),
    };
    if keys.len() != model.row_count() {
        // This is an initial mount or a fully new response, never a reused
        // completion with missing backing rows (validated above).
        while model.row_count() > 0 {
            model.remove(model.row_count() - 1);
        }
        keys.clear();
    }
    // Drop outgoing model references before allocating entering image handles.
    // In particular, reverse scrolling and disjoint jumps must not temporarily
    // append a second window alongside the complete old one.
    let desired = prepared
        .iter()
        .map(|tile| tile.rect)
        .collect::<BTreeSet<_>>();
    for index in (0..keys.len()).rev() {
        if !desired.contains(&keys[index]) {
            model.remove(index);
            keys.remove(index);
        }
    }
    let count = prepared.len();
    for (index, tile) in prepared.into_iter().enumerate() {
        if let Some(found) = keys[index..].iter().position(|key| *key == tile.rect) {
            for _ in 0..found {
                model.remove(index);
                keys.remove(index);
            }
            if tile.pixels.is_some() {
                model.set_row_data(index, mount_tile(tile));
            }
        } else {
            let key = tile.rect;
            model.insert(index, mount_tile(tile));
            keys.insert(index, key);
        }
    }
    while keys.len() > count {
        model.remove(count);
        keys.remove(count);
    }
    Some(owned.unwrap_or_else(|| current.clone()))
}

#[cfg(test)]
pub(super) fn display_window_tiles(
    pixels: &[u8],
    width: u32,
    height: u32,
    first_row: u32,
    full_height: u32,
) -> Vec<TileRow> {
    prepare_display_tiles_from_pixels(pixels, width, height, first_row, full_height, None)
        .into_iter()
        .map(mount_tile)
        .collect()
}

/// Copy tiles out of an already rendered window (progressive previews, fixtures).
pub(super) fn prepare_display_tiles_from_pixels(
    pixels: &[u8],
    width: u32,
    height: u32,
    first_row: u32,
    full_height: u32,
    previous: Option<reader_engine::DisplayWindowPlan>,
) -> Vec<PreparedTile> {
    let stride = width as usize * 4;
    prepare_display_tiles(
        reader_engine::DisplayWindowPlan {
            width,
            full_height,
            first_row,
            rows: height,
        },
        previous,
        |rect, out| {
            let row_bytes = rect.width as usize * 4;
            for (row, target) in out.chunks_exact_mut(row_bytes).enumerate() {
                let source = (rect.top as usize - first_row as usize + row) * stride
                    + rect.left as usize * 4;
                target.copy_from_slice(&pixels[source..source + row_bytes]);
            }
            Ok(())
        },
    )
    .unwrap()
}

/// Allocate upload buffers for the strips that are not already mounted and let
/// `render` fill each one. Strips present in `previous` stay untouched.
pub(super) fn prepare_display_tiles(
    plan: reader_engine::DisplayWindowPlan,
    previous: Option<reader_engine::DisplayWindowPlan>,
    mut render: impl FnMut(&TileRect, &mut [u8]) -> reader_engine::Result<()>,
) -> reader_engine::Result<Vec<PreparedTile>> {
    let old = previous.map(tile_rects).unwrap_or_default();
    tile_rects(plan)
        .into_iter()
        .map(|rect| {
            let pixels = if old.contains(&rect) {
                None
            } else {
                let mut buffer =
                    slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(rect.width, rect.height);
                render(&rect, buffer.make_mut_bytes())?;
                Some(buffer)
            };
            Ok(PreparedTile { rect, pixels })
        })
        .collect()
}
