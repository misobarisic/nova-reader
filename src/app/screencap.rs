//! Capturing what the reader shows, for export.
use super::*;

pub(super) struct ReaderScreencap {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) pixels: Vec<u8>,
}

pub(super) enum FrozenScreencap {
    Device(ReaderScreencap),
    /// Rendering the scene is the expensive part of opening the context menu, so
    /// a Device capture is taken only when an action needs it. The stamp proves
    /// the scene still has the geometry that was frozen when the menu opened.
    Deferred(ScreencapStamp),
    Chapter(Box<ChapterScreencap>),
}

#[derive(Clone)]
pub(super) struct ChapterScreencap {
    pub(super) viewport: crate::chapter_capture::Rect,
    pub(super) reference: usize,
    pub(super) pages: Vec<crate::chapter_capture::PageRect>,
    pub(super) inputs: BTreeMap<usize, (PageInput, Option<Source>)>,
    pub(super) originals: reader_capture_sources::Session,
    pub(super) options: reader_engine::DisplayOptions,
    pub(super) brightness: u8,
    pub(super) device_scale: f64,
    pub(super) output_scale: Option<f64>,
    pub(super) known_dimensions: BTreeSet<usize>,
    pub(super) layout_anchor: usize,
    pub(super) layout_gaps: Vec<f64>,
    pub(super) paged_fit: Option<PagedCaptureFit>,
    pub(super) naming: BTreeMap<usize, (ChapterId, usize)>,
    pub(super) background: [u8; 4],
}

#[derive(Clone)]
pub(super) struct PagedCaptureFit {
    pub(super) frame: crate::ReaderCaptureViewport,
    pub(super) width: f64,
    pub(super) zoom: f64,
    split_half: i32,
    pub(super) split_pages: BTreeSet<usize>,
}

pub(super) fn layout_paged_capture(
    pages: &mut [crate::chapter_capture::PageRect],
    anchor: usize,
    fit: &PagedCaptureFit,
) -> Result<()> {
    let anchor = pages
        .iter()
        .position(|page| page.index == anchor)
        .ok_or_else(|| text::tr("Capture geometry unavailable"))?;
    // Each source retains its own contained artwork inside a separate frame.
    // Putting neighbors flush against artwork would paint the current frame's
    // black gutters before the user explicitly extends the selection.
    for page in pages.iter_mut() {
        page.rect = paged_capture_rect(
            &fit.frame,
            fit.width,
            page.rect.height / page.rect.width,
            fit.split_pages
                .contains(&page.index)
                .then_some(fit.split_half),
            fit.zoom,
        );
    }
    let top = f64::from(fit.frame.y);
    let bottom = f64::from(fit.frame.y + fit.frame.height);
    let extents = pages
        .iter()
        .map(|page| (top.min(page.rect.y), bottom.max(page.rect.bottom())))
        .collect::<Vec<_>>();
    let mut offsets = vec![0.; pages.len()];
    for index in (0..anchor).rev() {
        offsets[index] = extents[index + 1].0 + offsets[index + 1] - extents[index].1;
    }
    for index in anchor + 1..pages.len() {
        offsets[index] = extents[index - 1].1 + offsets[index - 1] - extents[index].0;
    }
    for (page, offset) in pages.iter_mut().zip(offsets) {
        page.rect.y += offset;
    }
    Ok(())
}

pub(super) fn capture_chapter_request(
    app: &Controller,
    ui: &AppWindow,
    reference: i32,
    advanced: bool,
) -> Result<ChapterScreencap> {
    use crate::chapter_capture::{PageRect, Rect};
    let frame = ui.get_reader_capture_viewport();
    let viewport = Rect {
        x: f64::from(frame.x),
        y: f64::from(frame.y),
        width: f64::from(frame.width),
        height: f64::from(frame.height),
    };
    let reference = usize::try_from(reference).map_err(error)?;
    let view = app.view();
    let reader = view
        .reader
        .as_ref()
        .ok_or_else(|| text::tr("Chapter image is unavailable"))?;
    let width = f64::from(ui.get_reader_width());
    let model = ui.get_pages();
    let mut pages = Vec::new();
    let mut inputs = BTreeMap::new();
    let mut naming = BTreeMap::new();
    if reference >= reader.pages.len() {
        return Err(text::tr("Chapter image is unavailable"));
    }
    let owner = reader.owner(reference).clone();
    for index in 0..model.row_count() {
        if index >= reader.pages.len() {
            continue;
        }
        let Some(row) = model.row_data(index).filter(|row| advanced || row.loaded) else {
            continue;
        };
        if (advanced && reader.owner(index) != &owner)
            || (!advanced && ui.get_reading_mode() != 0 && index != ui.get_current_page() as usize)
        {
            continue;
        }
        let rect = chapter_capture_rect_with_split(
            &frame,
            width,
            ui.get_reading_mode(),
            &row,
            (reader.mode != ReadingMode::Webtoon && reader.is_split(index))
                .then_some(ui.get_reader_split_half()),
            f64::from(ui.get_zoom()),
        );
        if (advanced
            || (rect.x < viewport.x + viewport.width
                && rect.x + rect.width > viewport.x
                && rect.y < viewport.y + viewport.height
                && rect.y + rect.height > viewport.y))
            && let Some(input) = reader.pages.get(index)
        {
            pages.push(PageRect { index, rect });
            inputs.insert(index, (input.clone(), reader.source_for(index)));
            naming.insert(
                index,
                (reader.owner(index).clone(), reader.local_index(index) + 1),
            );
        }
    }
    let paged_fit = (ui.get_reading_mode() != 0).then(|| PagedCaptureFit {
        frame: frame.clone(),
        width,
        zoom: f64::from(ui.get_zoom()),
        split_half: ui.get_reader_split_half(),
        split_pages: pages
            .iter()
            .filter(|page| reader.is_split(page.index))
            .map(|page| page.index)
            .collect(),
    });
    if let Some(fit) = &paged_fit {
        layout_paged_capture(&mut pages, reference, fit)?;
    }
    let layout_gaps = pages
        .windows(2)
        .map(|pair| pair[1].rect.y - pair[0].rect.bottom())
        .collect();
    let known_dimensions = reader
        .native_dimensions
        .keys()
        .chain(reader.presentations.keys())
        .copied()
        .collect();
    // Keep the page geometry tied to the original frame, but export only the
    // visible loaded artwork on desktop (not its centered letterbox gutters).
    let viewport = media_capture_viewport(
        viewport,
        pages
            .iter()
            .filter(|page| model.row_data(page.index).is_some_and(|row| row.loaded))
            .map(|page| page.rect),
        ui.get_reader_platform_android(),
    )?;
    let color = ui.get_reader_capture_background();
    let originals = app
        .capture_originals
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .session(
            app.generation.load(Ordering::Acquire),
            inputs.keys().copied(),
        );
    Ok(ChapterScreencap {
        originals,
        viewport,
        reference,
        pages,
        inputs,
        options: reader.display_options,
        device_scale: f64::from(ui.window().scale_factor()),
        output_scale: None,
        known_dimensions,
        layout_anchor: reference,
        layout_gaps,
        paged_fit,
        naming,
        brightness: if crate::reader_settings::snapshot().custom_brightness {
            crate::reader_settings::snapshot().brightness
        } else {
            100
        },
        background: [color.red(), color.green(), color.blue(), color.alpha()],
    })
}

// Match the reader's actual fit/centering geometry. The viewport and pan are
// frozen by Slint immediately before opening the menu, rather than guessed
// from a saved logical reading anchor or the device's physical resolution.
#[cfg(test)]
pub(super) fn chapter_capture_rect(
    viewport: &crate::ReaderCaptureViewport,
    width: f64,
    mode: i32,
    row: &PageRow,
) -> crate::chapter_capture::Rect {
    chapter_capture_rect_with_split(viewport, width, mode, row, None, 1.)
}

pub(super) fn chapter_capture_rect_with_split(
    viewport: &crate::ReaderCaptureViewport,
    width: f64,
    mode: i32,
    row: &PageRow,
    split: Option<i32>,
    zoom: f64,
) -> crate::chapter_capture::Rect {
    let x = f64::from(viewport.x + viewport.content_x)
        + (f64::from(viewport.width).max(width) - width) / 2.;
    let y = f64::from(viewport.y + viewport.content_y);
    if mode == 0 {
        crate::chapter_capture::Rect {
            x,
            y: y + f64::from(row.position) * width,
            width,
            height: width * f64::from(row.ratio),
        }
    } else {
        paged_capture_rect(viewport, width, f64::from(row.ratio), split, zoom)
    }
}

fn paged_capture_rect(
    viewport: &crate::ReaderCaptureViewport,
    width: f64,
    ratio: f64,
    split: Option<i32>,
    zoom: f64,
) -> crate::chapter_capture::Rect {
    let height = f64::from(viewport.height);
    let zoom = zoom.max(0.01);
    let image_width =
        (width / zoom).min(height / (ratio / if split.is_some() { 2. } else { 1. })) * zoom;
    let image_height = image_width * ratio;
    let visible_height = image_height / if split.is_some() { 2. } else { 1. };
    crate::chapter_capture::Rect {
        x: f64::from(viewport.x + viewport.content_x)
            + (f64::from(viewport.width).max(image_width) - image_width) / 2.,
        y: f64::from(viewport.y + viewport.content_y)
            + split
                .map(|half| -f64::from(half) * image_height / 2.)
                .unwrap_or((height.max(visible_height) - image_height) / 2.),
        width: image_width,
        height: image_height,
    }
}

/// Clip only exterior viewport space, never trim black pixels from the source
/// itself. Internal gaps between visible pages remain part of their composition.
pub(super) fn media_capture_viewport(
    viewport: crate::chapter_capture::Rect,
    media: impl Iterator<Item = crate::chapter_capture::Rect>,
    preserve_frame: bool,
) -> Result<crate::chapter_capture::Rect> {
    if preserve_frame {
        return Ok(viewport);
    }
    media
        .filter_map(|rect| rect.intersection(viewport))
        .reduce(|a, b| {
            let x = a.x.min(b.x);
            let y = a.y.min(b.y);
            crate::chapter_capture::Rect {
                x,
                y,
                width: a.right().max(b.right()) - x,
                height: a.bottom().max(b.bottom()) - y,
            }
        })
        .ok_or_else(|| text::tr("No artwork in the selected area."))
}

/// Everything that places reader media inside the window. If any of it moves
/// while the menu is open, a late render would no longer match the frozen
/// capture viewport, so the action fails instead of exporting the wrong pixels.
#[derive(Clone, PartialEq)]
pub(super) struct ScreencapStamp {
    pub(super) size: (u32, u32),
    pub(super) scale: f32,
    pub(super) scroll: (f32, f32),
    pub(super) zoom: f32,
    pub(super) page: i32,
    pub(super) mode: i32,
    reader_width: f32,
    pub(super) split: (bool, i32),
}

impl ScreencapStamp {
    pub(super) fn of(ui: &AppWindow) -> Self {
        let size = ui.window().size();
        Self {
            size: (size.width, size.height),
            scale: ui.window().scale_factor(),
            scroll: (ui.get_scroll_x(), ui.get_scroll_y()),
            zoom: ui.get_zoom(),
            page: ui.get_current_page(),
            mode: ui.get_reading_mode(),
            reader_width: ui.get_reader_width(),
            split: (ui.get_reader_split_page(), ui.get_reader_split_half()),
        }
    }
}

/// Render the deferred Device capture now, with the menu already hidden and
/// before busy feedback is shown, as the eager capture used to see the scene.
pub(super) fn resolve_deferred_screencap(
    ui: &AppWindow,
    stamp: &ScreencapStamp,
) -> Result<FrozenScreencap> {
    if ScreencapStamp::of(ui) != *stamp {
        return Err(text::tr("Reader screencap is unavailable"));
    }
    capture_reader(ui).map(FrozenScreencap::Device)
}

#[cfg(test)]
pub(crate) static DEVICE_SNAPSHOTS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

pub(super) fn capture_reader(ui: &AppWindow) -> Result<ReaderScreencap> {
    #[cfg(test)]
    DEVICE_SNAPSHOTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // The image limit applies to the cropped artwork below. A 4K window alone
    // exceeds it, so the window itself only gets a loose bound (8K fits).
    let size = ui.window().size();
    if u64::from(size.width) * u64::from(size.height) > 40_000_000 {
        return Err(text::tr("Reader screencap exceeds the image size limit"));
    }
    // Called before the context menu becomes visible. FemtoVG renders the
    // current scene offscreen, so neither the menu nor hidden OSD is captured.
    let image = ui.window().take_snapshot().map_err(error)?;
    let frame = ui.get_reader_capture_viewport();
    let viewport = crate::chapter_capture::Rect {
        x: f64::from(frame.x),
        y: f64::from(frame.y),
        width: f64::from(frame.width),
        height: f64::from(frame.height),
    };
    let model = ui.get_pages();
    let media = (0..model.row_count()).filter_map(|index| {
        let row = model.row_data(index).filter(|row| row.loaded)?;
        if ui.get_reading_mode() != 0 && index != ui.get_current_page() as usize {
            return None;
        }
        Some(chapter_capture_rect_with_split(
            &frame,
            f64::from(ui.get_reader_width()),
            ui.get_reading_mode(),
            &row,
            (ui.get_reading_mode() != 0 && ui.get_reader_split_page())
                .then_some(ui.get_reader_split_half()),
            f64::from(ui.get_zoom()),
        ))
    });
    let bounds = media_capture_viewport(viewport, media, ui.get_reader_platform_android())?;
    let scale = f64::from(ui.window().scale_factor());
    let left = (bounds.x * scale)
        .floor()
        .clamp(0., f64::from(image.width())) as u32;
    let top = (bounds.y * scale)
        .floor()
        .clamp(0., f64::from(image.height())) as u32;
    let right = (bounds.right() * scale)
        .ceil()
        .clamp(f64::from(left), f64::from(image.width())) as u32;
    let bottom = (bounds.bottom() * scale)
        .ceil()
        .clamp(f64::from(top), f64::from(image.height())) as u32;
    let width = right - left;
    let height = bottom - top;
    if width == 0 || height == 0 {
        return Err(text::tr("Reader screencap is unavailable"));
    }
    if u64::from(width) * u64::from(height) > 8_000_000 {
        return Err(text::tr("Reader screencap exceeds the image size limit"));
    }
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    for row in top..bottom {
        let start = (u64::from(row) * u64::from(image.width()) + u64::from(left)) as usize * 4;
        pixels.extend_from_slice(&image.as_bytes()[start..start + width as usize * 4]);
    }
    Ok(ReaderScreencap {
        width,
        height,
        pixels,
    })
}

#[derive(Clone)]
pub(super) struct FrozenExportName {
    pub(super) chapter: ChapterId,
    pub(super) page: usize,
    pub(super) source_y: Option<u32>,
}

pub(super) fn export_source_row(
    page_y: f64,
    page_height: f64,
    viewport_y: f64,
    native_height: u32,
) -> u32 {
    let fraction = ((viewport_y - page_y) / page_height).clamp(0., 1.);
    (fraction * f64::from(native_height))
        .round()
        .min(f64::from(native_height.saturating_sub(1))) as u32
}

pub(super) fn export_name_position(
    app: &Controller,
    ui: &AppWindow,
    index: i32,
    screen: bool,
) -> Result<FrozenExportName> {
    let view = app.view();
    let reader = view
        .reader
        .as_ref()
        .ok_or_else(|| text::tr("Chapter image is unavailable"))?;
    let index = usize::try_from(index).map_err(error)?;
    if !screen {
        if index >= reader.pages.len() {
            return Err(text::tr("Chapter image is unavailable"));
        }
        return Ok(FrozenExportName {
            chapter: reader.owner(index).clone(),
            page: reader.local_index(index) + 1,
            source_y: None,
        });
    }
    let viewport = ui.get_reader_capture_viewport();
    let model = ui.get_pages();
    for page in 0..model.row_count() {
        if ui.get_reading_mode() != 0 && page != ui.get_current_page() as usize {
            continue;
        }
        let Some(row) = model.row_data(page).filter(|row| row.loaded) else {
            continue;
        };
        let rect = chapter_capture_rect_with_split(
            &viewport,
            f64::from(ui.get_reader_width()),
            ui.get_reading_mode(),
            &row,
            (reader.mode != ReadingMode::Webtoon && reader.is_split(page))
                .then_some(ui.get_reader_split_half()),
            f64::from(ui.get_zoom()),
        );
        if rect.y >= f64::from(viewport.y + viewport.height)
            || rect.y + rect.height <= f64::from(viewport.y)
            || rect.x >= f64::from(viewport.x + viewport.width)
            || rect.x + rect.width <= f64::from(viewport.x)
        {
            continue;
        }
        let height = reader
            .native_dimensions
            .get(&page)
            .map(|dimensions| dimensions.height)
            .ok_or_else(|| text::tr("Chapter image dimensions are unavailable"))?;
        let source_y = if let Some(presentation) = reader.presentations.get(&page) {
            let x = ((f64::from(viewport.x).max(rect.x) - rect.x) / rect.width
                * f64::from(presentation.effective.width))
            .clamp(0., f64::from(presentation.effective.width - 1));
            let y = ((f64::from(viewport.y).max(rect.y) - rect.y) / rect.height
                * f64::from(presentation.effective.height))
            .clamp(0., f64::from(presentation.effective.height - 1));
            presentation
                .source_coordinate(x, y)
                .1
                .round()
                .clamp(0., f64::from(height.saturating_sub(1))) as u32
        } else {
            export_source_row(rect.y, rect.height, f64::from(viewport.y), height)
        };
        return Ok(FrozenExportName {
            chapter: reader.owner(page).clone(),
            page: reader.local_index(page) + 1,
            source_y: Some(source_y),
        });
    }
    Err(text::tr("Reader screencap is unavailable"))
}
