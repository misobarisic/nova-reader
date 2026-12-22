//! Reader input and preference projection; shared by desktop and Android.
use super::*;
use crate::reader_settings::{self, Background, ReaderSettings, Rotation};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

thread_local! { static PRE_READER_FULLSCREEN: Cell<Option<bool>> = const { Cell::new(None) }; }
const MIN_ZOOM: f32 = 0.5;
const MAX_ZOOM: f32 = 8.;

/// A fixed source anchor avoids drift while an axis changes from contained to
/// pannable during an animated zoom. Webtoon image points are page-local so
/// fixed chapter gaps can be reprojected independently of image scaling.
#[derive(Clone)]
struct ZoomAnchor {
    source: (f32, f32),
    target: (f32, f32),
    webtoon: Option<WebtoonZoomAnchor>,
}

#[derive(Clone)]
struct WebtoonZoomAnchor {
    page_id: slint::SharedString,
    fraction: f32,
    // Frame snapshots share the rebase cache without holding an animation
    // RefCell borrow across Slint callbacks. Missing pages stay unresolved.
    index: Rc<Cell<Option<usize>>>,
}

impl WebtoonZoomAnchor {
    fn capture(ui: &AppWindow, source_y: f32) -> Option<Self> {
        let rows = ui.get_pages();
        let (mut low, mut high) = (0, rows.row_count());
        while low < high {
            let mid = low + (high - low) / 2;
            if rows.row_data(mid)?.position <= source_y {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        let index = low.checked_sub(1)?;
        let row = rows.row_data(index)?;
        let fraction = (source_y - row.position) / row.ratio;
        // A gap has no image point. Preserve the established global fallback.
        if row.page_id.is_empty()
            || row.ratio <= 0.
            || !fraction.is_finite()
            || !(0. ..1.).contains(&fraction)
        {
            return None;
        }
        Some(Self {
            page_id: row.page_id,
            fraction,
            index: Rc::new(Cell::new(Some(index))),
        })
    }

    fn source_y(&self, ui: &AppWindow, width: f32) -> Option<f32> {
        let rows = ui.get_pages();
        let index = self.index.get()?;
        let row = rows
            .row_data(index)
            .filter(|row| row.page_id == self.page_id)
            .or_else(|| {
                // Prepend/prune can move the stable page. Search once, then
                // use its new index in every subsequent animation snapshot.
                let found = (0..rows.row_count()).find_map(|index| {
                    rows.row_data(index)
                        .filter(|row| row.page_id == self.page_id)
                        .map(|row| (index, row))
                });
                self.index.set(found.as_ref().map(|(index, _)| *index));
                found.map(|(_, row)| row)
            })?;
        Some((row.position + self.fraction * row.ratio) * width)
    }
}

fn zoom_geometry(ui: &AppWindow) -> (f32, f32, f32) {
    let paged = ui.get_reading_mode() != 0;
    let width = if paged {
        ui.get_reader_paged_width()
    } else {
        ui.get_reader_width()
    }
    .max(1.);
    let height = if paged {
        ui.get_reader_paged_height()
    } else {
        width
    }
    .max(1.);
    let margin = if paged && !ui.get_reader_split_page() {
        (ui.get_reader_viewport_height() - height).max(0.) / 2.
    } else {
        0.
    };
    (width, height, margin)
}

impl ZoomAnchor {
    fn capture(ui: &AppWindow, from: (f32, f32), to: (f32, f32)) -> Self {
        let vw = ui.get_reader_viewport_width().max(1.);
        let vh = ui.get_reader_viewport_height().max(1.);
        let (width, height, margin) = zoom_geometry(ui);
        let source = (
            (from.0.clamp(0., 1.) * vw - ui.get_scroll_x() - (vw - width).max(0.) / 2.) / width,
            (from.1.clamp(0., 1.) * vh - ui.get_scroll_y() - margin) / height,
        );
        Self {
            source,
            target: (to.0.clamp(0., 1.), to.1.clamp(0., 1.)),
            webtoon: (ui.get_reading_mode() == 0)
                .then(|| WebtoonZoomAnchor::capture(ui, source.1))
                .flatten(),
        }
    }

    fn apply(&self, ui: &AppWindow, zoom: f32) {
        ui.set_zoom(zoom.clamp(MIN_ZOOM, MAX_ZOOM));
        let vw = ui.get_reader_viewport_width().max(1.);
        let vh = ui.get_reader_viewport_height().max(1.);
        let (width, height, margin) = zoom_geometry(ui);
        ui.set_scroll_x(
            -((vw - width).max(0.) / 2. + self.source.0 * width - self.target.0 * vw)
                .clamp(0., (width - vw).max(0.)),
        );
        let content_height = if ui.get_reading_mode() != 0 {
            height
        } else {
            ui.get_total_ratio() * width
        };
        let source_y = self
            .webtoon
            .as_ref()
            .filter(|_| ui.get_reading_mode() == 0)
            .and_then(|anchor| anchor.source_y(ui, width))
            .unwrap_or(self.source.1 * height);
        ui.set_scroll_y(
            -(margin + source_y - self.target.1 * vh).clamp(0., (content_height - vh).max(0.)),
        );
    }
}

/// Keep the source point beneath moving fingers, including contained margins.
fn apply_zoom_transform(
    ui: &AppWindow,
    zoom: f32,
    from: (f32, f32),
    to: (f32, f32),
) -> Option<ZoomAnchor> {
    if ![zoom, from.0, from.1, to.0, to.1]
        .into_iter()
        .all(f32::is_finite)
    {
        return None;
    }
    let anchor = ZoomAnchor::capture(ui, from, to);
    anchor.apply(ui, zoom);
    Some(anchor)
}

#[derive(Clone)]
struct ZoomAnimation {
    anchor: ZoomAnchor,
    start: f32,
    target: f32,
}

/// The next scroll position inside a paged frame that a non-Screen Fit made
/// taller than the viewport, or None when the page edge is reached.
fn fitted_page_scroll(ui: &AppWindow, forward: bool) -> Option<f32> {
    if ui.get_reader_paged_fit() == 0 {
        return None;
    }
    let viewport = ui.get_reader_viewport_height();
    let overflow = (ui.get_reader_paged_height() - viewport).max(0.);
    let position = -ui.get_reader_scroll_goal();
    let room = if forward {
        overflow - position
    } else {
        position
    };
    (overflow > 0.5 && room > 0.5).then(|| {
        let step = viewport * 0.8 * if forward { 1. } else { -1. };
        -(position + step).clamp(0., overflow)
    })
}

pub(super) fn mode_label(mode: ReadingMode, gaps: bool) -> &'static str {
    match mode {
        ReadingMode::Webtoon if gaps => "Long strip with gaps",
        ReadingMode::Webtoon => "Webtoon",
        ReadingMode::LeftToRight => "Paged (left to right)",
        ReadingMode::RightToLeft => "Paged (right to left)",
        ReadingMode::Vertical => "Paged (vertical)",
    }
}

fn display_options(prefs: &ReaderSettings, mode: ReadingMode) -> reader_engine::DisplayOptions {
    let layout = if mode == ReadingMode::Webtoon {
        prefs.webtoon
    } else {
        prefs.paged
    };
    reader_engine::DisplayOptions {
        crop_borders: layout.crop_borders,
        split_wide: layout.split_wide,
        rotate_wide: layout.rotate_wide,
        flip_wide: layout.flip_wide,
        rtl: mode == ReadingMode::RightToLeft,
        reverse_page: !cfg!(target_os = "android") && prefs.rotation == Rotation::ReversePortrait,
        color_filter: prefs.color_filter,
        filter_color: prefs.filter_color,
        filter_intensity: prefs.filter_intensity,
        grayscale: prefs.grayscale,
        invert_colors: prefs.invert_colors,
    }
}

/// Reading with the Fullscreen preference hides both Android system bars for
/// the whole session, as Nova's player hides them during playback. Controls
/// being visible must not pull the bars back in: that would resize the reader
/// every time the OSD toggles.
fn immersive_reading(reading: bool, fullscreen: bool) -> bool {
    reading && fullscreen
}

/// What the OSD Fullscreen button shows. Android has no window fullscreen
/// state to query, so the immersive system-bar state is the only truth there.
fn osd_fullscreen(android: bool, immersive: bool, window_fullscreen: bool) -> bool {
    if android {
        immersive
    } else {
        window_fullscreen
    }
}

pub(super) fn platform(ui: &AppWindow) {
    let prefs = reader_settings::snapshot();
    let reading = ui.get_section() == 6;
    if !reading {
        crate::reader_settings_ui::apply(ui, &prefs);
    }
    let immersive = immersive_reading(reading, prefs.fullscreen);
    #[cfg(target_os = "android")]
    if let Err(error) = crate::android_documents::set_reader_presentation(
        reading,
        immersive,
        ui.get_reader_orientation(),
        prefs.keep_awake,
        prefs.cutout,
    ) {
        tracing::warn!("{error}");
    }
    #[cfg(not(target_os = "android"))]
    {
        crate::reader_desktop::keep_awake(reading && prefs.keep_awake);
        PRE_READER_FULLSCREEN.with(|previous| {
            if reading {
                if previous.get().is_none() {
                    previous.set(Some(ui.window().is_fullscreen()));
                }
                ui.window().set_fullscreen(prefs.fullscreen);
            } else if let Some(fullscreen) = previous.take() {
                ui.window().set_fullscreen(fullscreen);
            }
        });
    }
    ui.set_reader_window_fullscreen(osd_fullscreen(
        cfg!(target_os = "android"),
        immersive,
        ui.window().is_fullscreen(),
    ));
}

pub(super) fn wire(app: &Arc<Controller>, ui: &AppWindow) {
    let prefs = reader_settings::snapshot();
    crate::reader_settings_ui::apply(ui, &prefs);
    ui.set_reader_platform_android(cfg!(target_os = "android"));
    ui.global::<crate::ReaderSettings>().on_settings_changed({
        let app = app.clone();
        let weak = ui.as_weak();
        move |key, value| {
            if let Some(ui) = weak.upgrade() {
                let series = if ui.get_section() == 6 {
                    app.view().reader.as_ref().map(|r| r.chapter.series.clone())
                } else {
                    None
                };
                let result = if let Some(series) = series.as_ref().filter(|_| {
                    key.starts_with("paged_")
                        || key.starts_with("webtoon_")
                        || key == "reset_series"
                }) {
                    if key == "reset_series" {
                        reader_settings::reset_series(series).map(|_| ())
                    } else {
                        reader_settings::update_series(series, &key, value).map(|_| ())
                    }
                } else {
                    reader_settings::update(&key, value).map(|_| ())
                };
                match result {
                    Ok(()) => {
                        ui.set_status("".into());
                        app.apply_reader_preferences(&ui);
                    }
                    Err(message) => {
                        ui.set_status(
                            format!("{}: {message}", text::tr("Could not save reader settings"))
                                .into(),
                        );
                    }
                }
                let values = series
                    .as_ref()
                    .map(reader_settings::effective)
                    .unwrap_or_else(reader_settings::snapshot);
                crate::reader_settings_ui::apply(&ui, &values);
            }
        }
    });
    ui.on_reader_rotation_changed({
        let app = app.clone();
        let weak = ui.as_weak();
        move |value| {
            if let Some(ui) = weak.upgrade() {
                let series = app.view().reader.as_ref().map(|r| r.chapter.series.clone());
                if let Some(series) = series {
                    if let Err(error) = reader_settings::update_series(&series, "rotation", value) {
                        ui.set_status(
                            format!("{}: {error}", text::tr("Could not save reader settings"))
                                .into(),
                        );
                    }
                    app.apply_reader_preferences(&ui);
                }
            }
        }
    });
    ui.on_reader_action({
        let app = app.clone();
        let weak = ui.as_weak();
        move |action| {
            if let Some(ui) = weak.upgrade() {
                app.reader_action(&ui, &action);
            }
        }
    });
    ui.on_reader_seek({
        let app = app.clone();
        let weak = ui.as_weak();
        move |progress| {
            if let Some(ui) = weak.upgrade() {
                app.reader_seek(&ui, progress);
            }
        }
    });
    ui.on_reader_tap({
        let app = app.clone();
        let weak = ui.as_weak();
        move |x, y| {
            if let Some(ui) = weak.upgrade() {
                app.reader_tap(&ui, x, y);
            }
        }
    });
    let zoom_animation = Rc::new(RefCell::new(None::<ZoomAnimation>));
    ui.on_reader_zoom_frame({
        let weak = ui.as_weak();
        let animation = zoom_animation.clone();
        move |progress| {
            let frame = animation.borrow().clone();
            if let Some(ui) = weak.upgrade()
                && let Some(frame) = frame
            {
                frame
                    .anchor
                    .apply(&ui, frame.start + (frame.target - frame.start) * progress);
                if progress >= 1. {
                    // Drop the borrow before the settling callback takes state.
                    ui.invoke_finish_reader_zoom();
                }
            }
        }
    });
    ui.on_reader_zoom_cancel({
        let app = app.clone();
        let weak = ui.as_weak();
        let animation = zoom_animation.clone();
        move |finish| {
            let frame = animation.borrow_mut().take();
            if let (Some(ui), Some(frame)) = (weak.upgrade(), frame) {
                if ui.get_section() != 6 {
                    return;
                }
                let zoom = if finish { frame.target } else { ui.get_zoom() };
                let anchor = if finish {
                    frame.anchor
                } else {
                    ZoomAnchor::capture(&ui, frame.anchor.target, frame.anchor.target)
                };
                anchor.apply(&ui, zoom);
                // One final display request uses the settled geometry; frames
                // only scale existing artwork and never enqueue decode work.
                app.reflow(&ui, ui.get_reader_width(), ui.get_reader_viewport_height());
                anchor.apply(&ui, zoom);
            }
        }
    });
    ui.on_reader_double_tap({
        let app = app.clone();
        let weak = ui.as_weak();
        let animation = zoom_animation.clone();
        move |x, y| {
            if !x.is_finite() || !y.is_finite() {
                return;
            }
            if let Some(ui) = weak.upgrade() {
                let previous_target = animation
                    .borrow()
                    .as_ref()
                    .map(|frame| frame.target)
                    .unwrap_or(ui.get_zoom());
                ui.invoke_cancel_reader_zoom();
                let target = if previous_target > 1.01 { 1. } else { 2. };
                if !ui.get_reader_zoom_motion() {
                    app.reader_zoom(&ui, target, x, y);
                    return;
                }
                *animation.borrow_mut() = Some(ZoomAnimation {
                    anchor: ZoomAnchor::capture(&ui, (x, y), (x, y)),
                    start: ui.get_zoom(),
                    target,
                });
                ui.invoke_start_reader_zoom();
            }
        }
    });
    ui.on_reader_zoom_by({
        let app = app.clone();
        let weak = ui.as_weak();
        move |factor, x, y| {
            if let Some(ui) = weak.upgrade() {
                app.reader_transform(&ui, factor, (x, y), (x, y));
            }
        }
    });
    ui.on_reader_transform({
        let app = app.clone();
        let weak = ui.as_weak();
        move |factor, from_x, from_y, to_x, to_y| {
            if let Some(ui) = weak.upgrade() {
                app.reader_transform(&ui, factor, (from_x, from_y), (to_x, to_y));
            }
        }
    });
    ui.on_immersive_changed({
        let weak = ui.as_weak();
        move |_| {
            if let Some(ui) = weak.upgrade() {
                platform(&ui);
            }
        }
    });
    platform(ui);
}

impl Controller {
    pub(super) fn reload_synced_reader_mode(&self) {
        let mut view = self.view();
        if let Some(reader) = view.reader.as_mut()
            && let Ok(choice) = crate::reader_modes::load(&reader.chapter.series, None)
        {
            reader.mode_choice = choice;
        }
    }
    pub(super) fn apply_reader_preferences(&self, ui: &AppWindow) {
        crate::reader_settings_ui::apply(ui, &reader_settings::snapshot());
        if ui.get_section() != 6 {
            platform(ui);
            return;
        }
        let mut view = self.view();
        let Some(reader) = view.reader.as_mut() else {
            drop(view);
            platform(ui);
            return;
        };
        ui.global::<crate::ReaderSettings>()
            .set_series_settings_key(
                reader_settings::series_sync_key(&reader.chapter.series).into(),
            );
        ui.global::<crate::ReaderSettings>()
            .set_series_mode_key(crate::reader_modes::sync_key(&reader.chapter.series).into());
        let mut prefs = reader_settings::effective(&reader.chapter.series);
        let previous_mode = reader.mode;
        if reader.collection && reader.mode_choice == ModeChoice::Default {
            // Gallery defaults are a transient presentation layer. Apply only
            // explicit per-entry paged choices over single-image defaults.
            prefs.paged = reader_settings::series_snapshot(&reader.chapter.series)
                .paged
                .apply(reader_settings::LayoutPreferences::default());
            reader.mode = ReadingMode::LeftToRight;
        } else {
            reader.mode = reader.mode_choice.resolve(reader.automatic_mode);
        }
        let gaps = if reader.mode == ReadingMode::Webtoon && reader.mode_choice.is_gapped() {
            16.
        } else {
            0.
        };
        let layout = if reader.mode == ReadingMode::Webtoon {
            prefs.webtoon
        } else {
            prefs.paged
        };
        let options = display_options(&prefs, reader.mode);
        let options_changed = options != reader.display_options;
        if options_changed {
            reader.display_options = options;
            // Keep visible buffers until their replacements arrive. Empty
            // quality markers demand a new display recipe without a refetch.
            reader.decoded_widths.clear();
            reader.decoded_responses.clear();
            reader.presentations.clear();
        }
        let geometry_changed = reader.gap_pixels != gaps
            || previous_mode != reader.mode
            || reader.chapter_boundaries != prefs.chapter_transition;
        reader.chapter_boundaries = prefs.chapter_transition;
        reader.gap_pixels = gaps;
        reader.mode_switching = true;
        reader.budget_blocked.clear();
        let (mode, choice, index) = (reader.mode, reader.mode_choice, reader.anchor.page_index);
        let rotation =
            reader_settings::series_snapshot(&reader.chapter.series).rotation_selection();
        let background = match prefs.background {
            // Page grounds; app.slint derives the on-page ink from the colour.
            Background::Black => slint::Color::from_rgb_u8(0, 0, 0),
            Background::Dark => slint::Color::from_rgb_u8(0x1b, 0x18, 0x15),
            Background::Sepia => slint::Color::from_rgb_u8(0xef, 0xe4, 0xcc),
            Background::Paper => slint::Color::from_rgb_u8(0xf6, 0xf3, 0xee),
            Background::White => slint::Color::from_rgb_u8(255, 255, 255),
            Background::Auto => reader
                .presentations
                .get(&index)
                .map(|p| {
                    slint::Color::from_argb_u8(
                        p.background_color[3],
                        p.background_color[0],
                        p.background_color[1],
                        p.background_color[2],
                    )
                })
                .unwrap_or(slint::Color::from_rgb_u8(0, 0, 0)),
        };
        drop(view);
        if options_changed {
            let rows = ui.get_pages();
            for index in 0..rows.row_count() {
                if let Some(mut row) = rows
                    .row_data(index)
                    .filter(|row| row.preview && !row.loaded)
                {
                    super::reader_progressive::clear_preview(&mut row);
                    rows.set_row_data(index, row);
                }
            }
        }
        crate::reader_settings_ui::apply(ui, &prefs);
        ui.set_reader_mode_choice(choice.selection());
        ui.set_reading_mode(mode_index(mode));
        if previous_mode != mode && mode != ReadingMode::Webtoon {
            ui.set_scroll_x(0.);
            ui.set_scroll_y(0.);
        }
        ui.set_reader_mode_label(text::tr(mode_label(mode, gaps > 0.)).into());
        ui.set_reader_rotation_choice(rotation);
        ui.set_reader_orientation(prefs.rotation.into());
        ui.set_reader_gap(gaps);
        ui.set_reader_side_padding(i32::from(layout.side_padding));
        ui.set_reader_double_tap_enabled(layout.double_tap_zoom);
        // Webtoon is always width-fit; Fit only scales paged frames.
        let fit = if mode == ReadingMode::Webtoon {
            0
        } else {
            i32::from(layout.fit)
        };
        if ui.get_reader_paged_fit() != fit {
            ui.set_reader_paged_fit(fit);
            if mode != ReadingMode::Webtoon {
                // The new frame starts at its top-left edge like a page turn.
                ui.set_scroll_x(0.);
                ui.set_scroll_y(0.);
            }
        }
        ui.set_reader_background(background);
        if geometry_changed {
            self.update_reader_geometry(ui);
        }
        self.restore_position(ui);
        if let Some(reader) = self.view().reader.as_mut() {
            reader.mode_switching = false;
        }
        self.publish_reader_controls(ui);
        self.request_images(ui, index);
        crate::sync_settings::refresh_metadata_in_background(ui);
        platform(ui);
    }

    pub(super) fn publish_reader_controls(&self, ui: &AppWindow) {
        let view = self.view();
        let Some(reader) = &view.reader else {
            return;
        };
        let index = reader
            .anchor
            .page_index
            .min(reader.pages.len().saturating_sub(1));
        let split = reader.presentations.get(&index).is_some_and(|p| p.split);
        let segment = reader.chapter_segment(index);
        let first = segment.map(|s| s.start).unwrap_or(0);
        let end = segment.map(|s| s.end).unwrap_or(reader.pages.len());
        let start_position = reader.page_position(first);
        let total = reader.page_position(end - 1) + reader.ratios[end - 1] - start_position;
        let offset = reader.page_position(index) - start_position
            + reader.ratios[index] * reader.anchor.offset() as f32;
        ui.set_reader_progress(if total > 0. {
            (offset / total).clamp(0., 1.)
        } else {
            0.
        });
        ui.set_reader_local_page(reader.local_index(index) as i32 + 1);
        ui.set_reader_page_count(reader.active_count() as i32);
        ui.set_reader_bookmarked(reader.bookmarked_chapters.contains(reader.owner(index)));
        let boundaries = reader
            .segments
            .windows(2)
            .map(|pair| crate::ReaderBoundaryRow {
                position: reader.page_position(pair[1].start)
                    - reader.gap_after(pair[1].start - 1) / reader.viewport_width.max(1.),
                previous: pair[0].title.clone().into(),
                next: pair[1].title.clone().into(),
            })
            .collect::<Vec<_>>();
        let current = ui.get_reader_boundaries();
        if current.row_count() != boundaries.len()
            || boundaries
                .iter()
                .enumerate()
                .any(|(i, row)| current.row_data(i).as_ref() != Some(row))
        {
            ui.set_reader_boundaries(ModelRc::new(VecModel::from(boundaries)));
        }
        ui.set_reader_split_page(split && reader.mode != ReadingMode::Webtoon);
        // Fit Original sizes the current frame from its displayed pixels
        // (after crop, split and rotation); 0 falls back to fit-to-screen.
        ui.set_reader_paged_source_width(
            reader
                .presentations
                .get(&index)
                .map_or(0, |p| i32::try_from(p.effective.width).unwrap_or(i32::MAX)),
        );
        ui.set_reader_split_half(i32::from(reader.anchor.offset() >= 0.5));
        if ui.global::<crate::ReaderSettings>().get_background() == 3
            && let Some(p) = reader.presentations.get(&index)
        {
            let c = p.background_color;
            ui.set_reader_background(slint::Color::from_argb_u8(c[3], c[0], c[1], c[2]));
        }
        let fallback_chapter = text::tr("Chapter");
        let title = reader
            .chapter_segment(index)
            .map(|s| s.title.as_str())
            .or_else(|| {
                view.chapters
                    .iter()
                    .find(|c| c.id == reader.chapter)
                    .map(|c| c.title.as_str())
            })
            .unwrap_or(fallback_chapter.as_str());
        if ui.get_reader_chapter_title().as_str() != title {
            if !ui.get_reader_chapter_title().is_empty() {
                ui.invoke_show_reader_transition(ui.get_reader_chapter_title(), title.into());
            }
            ui.set_reader_chapter_title(title.into());
        }
    }

    pub(super) fn update_reader_geometry(&self, ui: &AppWindow) {
        let view = self.view();
        let Some(reader) = &view.reader else {
            return;
        };
        let model = ui.get_pages();
        for i in 0..reader.pages.len() {
            if let Some(mut row) = model.row_data(i) {
                row.ratio = reader.ratios[i];
                row.position = reader.page_position(i);
                model.set_row_data(i, row);
            }
        }
        ui.set_total_ratio(reader.total_extent());
    }

    pub(super) fn reader_seek(self: &Arc<Self>, ui: &AppWindow, progress: f32) {
        if !progress.is_finite() {
            return;
        }
        let mut view = self.view();
        let Some(reader) = view.reader.as_mut() else {
            return;
        };
        reader.completion_eligible = true;
        reader.reverse_demand = None;
        reader.window_demand = None;
        reader.chapter_navigation = None;
        let previous_index = reader.anchor.page_index;
        let start = reader
            .chapter_segment(reader.anchor.page_index)
            .map(|s| s.start)
            .unwrap_or(0);
        let end = reader
            .chapter_segment(reader.anchor.page_index)
            .map(|s| s.end)
            .unwrap_or(reader.pages.len());
        let extent =
            reader.page_position(end - 1) + reader.ratios[end - 1] - reader.page_position(start);
        let mut remaining = extent * progress.clamp(0., 1.);
        let mut index = start;
        while index + 1 < end
            && remaining
                >= reader.ratios[index] + reader.gap_after(index) / reader.viewport_width.max(1.)
        {
            remaining -=
                reader.ratios[index] + reader.gap_after(index) / reader.viewport_width.max(1.);
            index += 1;
        }
        let fraction = (remaining / reader.ratios[index]).clamp(0., 1.);
        reader.anchor = ResumeAnchor::new(reader.page_id(index), index, f64::from(fraction))
            .unwrap_or_default();
        if index != previous_index {
            reader.continuity_backwards = index < previous_index;
        }
        reader.completed |=
            reader.chapter_finished() || reader.selected_image_finishes_chapter(index);
        view.pending = Some(reader.progress_record());
        drop(view);
        ui.set_current_page(index as i32);
        if ui.get_reading_mode() != 0 {
            ui.set_scroll_x(0.);
            ui.set_scroll_y(0.);
        }
        self.restore_position(ui);
        self.publish_reader_controls(ui);
        self.request_images(ui, index);
        self.maybe_preload_next(ui);
    }

    pub(super) fn reader_tap(self: &Arc<Self>, ui: &AppWindow, x: f32, y: f32) {
        let view = self.view();
        let Some(reader) = &view.reader else {
            return;
        };
        // A zoomed image has no page-turn zones, and an image collection is a
        // photo viewer: any tap shows or hides the chrome. Swipes, the wheel,
        // keys and the filmstrip move between images instead of edge taps.
        if ui.get_zoom() > 1.01 || ui.get_reader_collection() {
            drop(view);
            ui.set_reader_osd(!ui.get_reader_osd());
            return;
        }
        let prefs = reader_settings::effective(&reader.chapter.series);
        let layout = if reader.mode == ReadingMode::Webtoon {
            prefs.webtoon
        } else {
            prefs.paged
        };
        let action = crate::reader_navigation::tap_action(
            x,
            y,
            layout.tap_zones,
            layout.invert_taps,
            reader.mode,
        );
        drop(view);
        match action {
            crate::reader_navigation::TapAction::ToggleControls => {
                ui.set_reader_osd(!ui.get_reader_osd())
            }
            crate::reader_navigation::TapAction::Previous => self.reader_action(ui, "backward"),
            crate::reader_navigation::TapAction::Next => self.reader_action(ui, "forward"),
        }
    }

    pub(super) fn reader_zoom(&self, ui: &AppWindow, zoom: f32, x: f32, y: f32) {
        ui.invoke_cancel_reader_zoom();
        if let Some(anchor) = apply_zoom_transform(ui, zoom, (x, y), (x, y)) {
            self.reflow(ui, ui.get_reader_width(), ui.get_reader_viewport_height());
            // Fixed gaps are reprojected at settled widths. Slint's width
            // notification can arrive later, so settle explicitly first.
            anchor.apply(ui, zoom);
        }
    }

    fn reader_transform(&self, ui: &AppWindow, factor: f32, from: (f32, f32), to: (f32, f32)) {
        ui.invoke_cancel_reader_zoom();
        if !factor.is_finite() || factor <= 0. {
            return;
        }
        let zoom = ui.get_zoom() * factor;
        if let Some(anchor) = apply_zoom_transform(ui, zoom, from, to) {
            self.reflow(ui, ui.get_reader_width(), ui.get_reader_viewport_height());
            anchor.apply(ui, zoom);
        }
    }

    pub(super) fn reader_action(self: &Arc<Self>, ui: &AppWindow, action: &str) {
        if matches!(action, "back" | "pages" | "chapters")
            && self.view().overview.as_ref().is_some_and(|o| o.collection)
        {
            self.gallery_return(ui);
            return;
        }
        match action {
            "back" => self.navigate(
                ui,
                if ui.get_reader_opening() {
                    ui.get_reader_return_section()
                } else {
                    5
                },
            ),
            "chapters" => self.navigate(ui, 5),
            "pages" => self.open_page_overview(ui),
            "previous-chapter" => self.step_chapter(ui, -1),
            "next-chapter" => self.step_chapter(ui, 1),
            "previous-page" => self.step_page(ui, -1),
            "next-page" => self.step_page(ui, 1),
            "fit-width" => self.reader_zoom(ui, 1., 0.5, 0.5),
            "zoom" => self.reader_zoom(
                ui,
                if ui.get_zoom() >= MAX_ZOOM - 0.1 {
                    1.
                } else {
                    ui.get_zoom() + 0.25
                },
                0.5,
                0.5,
            ),
            "zoom-in" => self.reader_zoom(ui, ui.get_zoom() + 0.25, 0.5, 0.5),
            "zoom-out" => self.reader_zoom(ui, ui.get_zoom() - 0.25, 0.5, 0.5),
            "fullscreen" => {
                match reader_settings::update(
                    "fullscreen",
                    i32::from(!reader_settings::snapshot().fullscreen),
                ) {
                    Ok(_) => self.apply_reader_preferences(ui),
                    Err(error) => ui.set_status(
                        format!("{}: {error}", text::tr("Could not change fullscreen")).into(),
                    ),
                }
            }
            "bookmark" => {
                let point = self.view().reader.as_ref().map(|r| {
                    let p = r.progress_record();
                    (p.chapter, p.anchor)
                });
                if let Some((chapter, anchor)) = point {
                    // Saved on the domain writer, off the page being read.
                    let bookmarked = Arc::new(std::sync::atomic::AtomicBool::new(false));
                    let set = bookmarked.clone();
                    let edited = chapter.clone();
                    self.write_domain(
                        ui,
                        reader_domain::UpdateKind::Local,
                        move |s| {
                            if s.bookmarks.iter().any(|b| b.chapter == edited) {
                                s.bookmarks.retain(|b| b.chapter != edited);
                            } else {
                                s.bookmarks.push(Bookmark {
                                    chapter: edited,
                                    anchor,
                                    note: String::new(),
                                });
                                set.store(true, std::sync::atomic::Ordering::Release);
                            }
                            Ok(())
                        },
                        move |app, ui, result| match result {
                            Ok(()) => {
                                let bookmarked =
                                    bookmarked.load(std::sync::atomic::Ordering::Acquire);
                                let mut view = app.view();
                                let Some(reader) = view.reader.as_mut() else {
                                    return;
                                };
                                if bookmarked {
                                    reader.bookmarked_chapters.insert(chapter.clone());
                                } else {
                                    reader.bookmarked_chapters.remove(&chapter);
                                }
                                // The toggle shows the chapter now on screen.
                                let current = reader.progress_record().chapter == chapter;
                                drop(view);
                                if current {
                                    ui.set_reader_bookmarked(bookmarked);
                                }
                            }
                            Err(message) => ui.set_status(message.into()),
                        },
                    );
                }
            }
            "screencap" => {
                ui.invoke_reader_context_action(ui.get_current_page(), "save-screencap".into());
            }
            "forward" | "backward" => {
                if ui.get_reading_mode() == 0 {
                    let amount = ui.get_reader_viewport_height()
                        * 0.8
                        * if action == "forward" { 1. } else { -1. };
                    let limit = (ui.get_total_ratio() * ui.get_reader_width()
                        - ui.get_reader_viewport_height())
                    .max(0.);
                    ui.invoke_scroll_reader_to(
                        -(-ui.get_reader_scroll_goal() + amount).clamp(0., limit),
                    );
                } else if let Some(target) = fitted_page_scroll(ui, action == "forward") {
                    // Width/Height/Original fits can leave a page taller than
                    // the viewport: read down it before turning the page.
                    ui.invoke_scroll_reader_to(target);
                } else {
                    self.step_page(ui, if action == "forward" { 1 } else { -1 });
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use i_slint_backend_testing::{AccessibleRole, ElementHandle, mock_elapsed_time};
    use i_slint_core::{input::TouchPhase, lengths::LogicalPoint, platform::InternalEvent};
    use slint::platform::{Key, PointerEventButton, WindowEvent};
    use slint::{LogicalPosition, LogicalSize, VecModel};
    use std::{cell::RefCell, rc::Rc, time::Duration};

    fn advance(ms: u64) {
        for _ in 0..ms / 10 {
            mock_elapsed_time(Duration::from_millis(10));
        }
    }
    #[test]
    fn osd_fullscreen_reads_immersive_state_on_android() {
        assert!(osd_fullscreen(true, true, false));
        assert!(!osd_fullscreen(true, false, true));
        assert!(osd_fullscreen(false, false, true));
        assert!(!osd_fullscreen(false, true, false));
    }
    #[test]
    fn android_immersive_bars_follow_reading_not_controls_visibility() {
        assert!(immersive_reading(true, true));
        assert!(
            !immersive_reading(false, true),
            "leaving the reader restores both bars"
        );
        assert!(
            !immersive_reading(true, false),
            "Fullscreen stays user-controlled"
        );
        // `platform` deliberately has no OSD argument: showing controls cannot
        // reveal the bars and resize the reading area mid-scroll.
    }
    fn touch(ui: &AppWindow, id: i32, x: f32, y: f32, phase: TouchPhase) {
        ui.window()
            .dispatch_event(WindowEvent::internal(InternalEvent::Touch {
                id,
                position: LogicalPoint::new(x, y),
                phase,
                event_time: None,
                history: Default::default(),
            }));
    }
    fn tap(ui: &AppWindow, touchscreen: bool, x: f32, y: f32) {
        if touchscreen {
            touch(ui, 1, x, y, TouchPhase::Started);
            advance(50);
            touch(ui, 1, x, y, TouchPhase::Ended);
        } else {
            ui.window().dispatch_event(WindowEvent::PointerPressed {
                position: LogicalPosition::new(x, y),
                button: PointerEventButton::Left,
            });
            ui.window().dispatch_event(WindowEvent::PointerReleased {
                position: LogicalPosition::new(x, y),
                button: PointerEventButton::Left,
            });
        }
        advance(300);
    }
    fn wheel(ui: &AppWindow, x: f32, y: f32, delta: f32, control: bool) {
        if control {
            ui.window().dispatch_event(WindowEvent::KeyPressed {
                text: Key::Control.into(),
            });
        }
        ui.window().dispatch_event(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(x, y),
            delta_x: 0.,
            delta_y: delta,
        });
        if control {
            ui.window().dispatch_event(WindowEvent::KeyReleased {
                text: Key::Control.into(),
            });
        }
        advance(50);
    }
    fn source_at(ui: &AppWindow, x: f32, y: f32) -> (f32, f32) {
        let image = ElementHandle::find_by_accessible_label(ui, "Page 2 image")
            .find(|e| e.accessible_role() == Some(AccessibleRole::Button))
            .unwrap();
        let origin = image.absolute_position();
        let size = image.size();
        ((x - origin.x) / size.width, (y - origin.y) / size.height)
    }

    fn chapter_gap_zoom_anchors_use_reprojected_image_points(
        ui: &AppWindow,
        app: &Arc<Controller>,
    ) {
        ui.set_reading_mode(0);
        ui.set_reader_platform_android(false);
        ui.set_zoom(1.);
        let mut reader = super::super::tests::tall_reader();
        reader.ratios = vec![3.; 2];
        reader.retained = (0..2).collect();
        reader.requested = (0..2).collect();
        reader.anchor = ResumeAnchor::new("page-1", 1, 0.35).unwrap();
        let next = ChapterId::new(reader.chapter.series.clone(), "next");
        reader.segments = vec![
            super::super::reader_continuity::ChapterSegment {
                chapter: reader.chapter.clone(),
                title: "First".into(),
                start: 0,
                end: 1,
                source: None,
                completed: false,
            },
            super::super::reader_continuity::ChapterSegment {
                chapter: next.clone(),
                title: "Next".into(),
                start: 1,
                end: 2,
                source: None,
                completed: false,
            },
        ];
        reader.chapter = next;
        reader.viewport_width = ui.get_reader_width();
        let rows = Rc::new(VecModel::from(
            (0..2)
                .map(|index| PageRow {
                    page_id: reader.row_page_id(index).into(),
                    position: reader.page_position(index),
                    ratio: reader.ratios[index],
                    loaded: true,
                    tiles: ModelRc::new(VecModel::from(vec![TileRow {
                        image: slint::Image::from_rgb8(slint::SharedPixelBuffer::new(200, 600)),
                        fraction: 1.,
                        ..Default::default()
                    }])),
                    ..Default::default()
                })
                .collect::<Vec<_>>(),
        ));
        ui.set_total_ratio(reader.total_extent());
        app.view().reader = Some(reader);
        ui.set_pages(ModelRc::from(rows.clone()));
        ui.set_current_page(1);
        // Include the real delayed Slint width callback as well as the explicit
        // settlement in reader_transform; neither may undo the final anchor.
        ui.on_reader_reflow({
            let app = app.clone();
            let weak = ui.as_weak();
            move |width, height| {
                if let Some(ui) = weak.upgrade() {
                    app.reflow(&ui, width, height);
                }
            }
        });
        ui.global::<crate::Anim>().set_enabled(true);
        ui.global::<crate::ReaderSettings>()
            .set_page_animations(true);
        for (width, height) in [(390., 844.), (1280., 800.)] {
            ui.window().set_size(LogicalSize::new(width, height));
            advance(100);
            app.reader_zoom(ui, 1., 0.5, 0.4);
            let (vw, vh) = (
                ui.get_reader_viewport_width(),
                ui.get_reader_viewport_height(),
            );
            let point = (vw * 0.5, vh * 0.4);
            let row = rows.row_data(1).unwrap();
            ui.set_scroll_y(-(row.position + row.ratio * 0.35) * ui.get_reader_width() + point.1);
            advance(20);
            let expected = source_at(ui, point.0, point.1);
            for factor in [2., 0.5, 1.5, 2. / 3.] {
                ui.invoke_reader_zoom_by(factor, 0.5, 0.4);
                advance(40);
                let actual = source_at(ui, point.0, point.1);
                assert!(
                    (expected.1 - actual.1).abs() < 0.003,
                    "fixed-gap zoom {factor} at {width}x{height}: {expected:?} -> {actual:?}"
                );
                let gap = (rows.row_data(1).unwrap().position - rows.row_data(0).unwrap().ratio)
                    * ui.get_reader_width();
                assert!((gap - 96.).abs() < 0.01, "chapter gap stays 96px");
            }
            ui.invoke_reader_transform(1.5, 0.5, 0.4, 0.5, 0.55);
            advance(40);
            let moved = source_at(ui, point.0, vh * 0.55);
            assert!(
                (expected.1 - moved.1).abs() < 0.003,
                "moving pinch midpoint"
            );
            ui.invoke_reader_transform(2. / 3., 0.5, 0.55, 0.5, 0.4);
            advance(40);
            for _ in 0..2 {
                ui.invoke_reader_double_tap(0.5, 0.4);
                advance(80);
                let frame = source_at(ui, point.0, point.1);
                assert!((expected.1 - frame.1).abs() < 0.003, "animated image point");
                advance(180);
                let settled = source_at(ui, point.0, point.1);
                assert!(
                    (expected.1 - settled.1).abs() < 0.003,
                    "settled image point"
                );
            }
        }

        // A pointer in the gap has no page-local image point to preserve.
        let width = ui.get_reader_width();
        let boundary = rows.row_data(0).unwrap().ratio * width;
        ui.set_scroll_y(-(boundary + 48.) + ui.get_reader_viewport_height() * 0.4);
        assert!(
            ZoomAnchor::capture(ui, (0.5, 0.4), (0.5, 0.4))
                .webtoon
                .is_none()
        );

        let row = rows.row_data(1).unwrap();
        ui.set_scroll_y(
            -(row.position + row.ratio * 0.35) * width + ui.get_reader_viewport_height() * 0.4,
        );
        let anchor = ZoomAnchor::capture(ui, (0.5, 0.4), (0.5, 0.4));
        let snapshot = anchor.clone();
        let prefix = 1. + 96. / width;
        let mut rebased = vec![PageRow {
            page_id: "prepended-page".into(),
            ratio: 1.,
            ..Default::default()
        }];
        for mut row in rows.iter() {
            row.position += prefix;
            rebased.push(row);
        }
        ui.set_pages(ModelRc::new(VecModel::from(rebased.clone())));
        ui.set_total_ratio(ui.get_total_ratio() + prefix);
        anchor.apply(ui, ui.get_zoom());
        let cached = snapshot.webtoon.as_ref().unwrap();
        assert_eq!(
            cached.index.get(),
            Some(2),
            "frame snapshots share the rebased index"
        );
        let resolved = cached.source_y(ui, width).unwrap();
        assert!((resolved - (rebased[2].position + 0.35 * rebased[2].ratio) * width).abs() < 0.01);
        rebased.pop();
        ui.set_pages(ModelRc::new(VecModel::from(rebased)));
        assert!(cached.source_y(ui, width).is_none());
        assert_eq!(
            cached.index.get(),
            None,
            "a pruned anchor does not rescan every frame"
        );
    }

    #[test]
    fn native_zoom_and_zoomed_taps_use_production_controller() {
        const CHILD: &str = "READER_ZOOM_CONTROL_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "app::reader_controls::tests::native_zoom_and_zoomed_taps_use_production_controller", "--nocapture"])
                .env(CHILD, "1").status().unwrap();
            assert!(status.success());
            return;
        }
        i_slint_backend_testing::init_no_event_loop();
        let directory = tempfile::tempdir().unwrap();
        nova_storage::init_at(directory.path());
        reader_settings::init().unwrap();
        reader_settings::update("fullscreen", 0).unwrap();
        reader_settings::update("keep_awake", 0).unwrap();
        let ui = AppWindow::new().unwrap();
        let services = Services::open(&directory.path().join("reader")).unwrap();
        let mut reader = super::super::tests::tall_reader();
        reader.pages = (0..3)
            .map(|index| PageInput::Local {
                path: PathBuf::new(),
                id: format!("page-{index}"),
            })
            .collect();
        reader.ratios = vec![1.5; 3];
        reader.anchor = ResumeAnchor::new("page-1", 1, 0.).unwrap();
        reader.retained = (0..3).collect();
        reader.requested = (0..3).collect();
        let series = reader.chapter.series.clone();
        let (images, _receiver) = mpsc::channel();
        let app = Arc::new(Controller {
            progress_checkpoint: crate::progress_checkpoint::ProgressWriter::new(
                services.domain.clone(),
            )
            .unwrap(),
            artwork: crate::artwork::ArtworkLoader::new(
                services.clone(),
                ui.as_weak(),
                directory.path().join("posters"),
            ),
            services,
            chapter_cache: Arc::new(crate::chapter_cache::ChapterCache::new(
                directory.path().join("cache"),
            )),
            image_worker_live: AtomicBool::new(true),
            view: Mutex::new(View {
                section: 6,
                reader: Some(reader),
                ..View::default()
            }),
            generation: AtomicU64::new(1),
            cancel: Mutex::new(CancelToken::default()),
            images,
            download_serial: Mutex::new(()),
            active_image: Mutex::new(None),
            continuation_work: Default::default(),
            capture_originals: Mutex::default(),
            thumbnail_service: OnceLock::new(),
            metadata_refresh: Arc::default(),
        });
        wire(&app, &ui);
        let steps = Rc::new(RefCell::new(Vec::new()));
        ui.on_page_step({
            let steps = steps.clone();
            move |step| steps.borrow_mut().push(step)
        });
        ui.set_pages(ModelRc::new(VecModel::from(
            (0..3)
                .map(|index| PageRow {
                    page_id: format!("page-{index}").into(),
                    position: index as f32 * 1.5,
                    ratio: 1.5,
                    loaded: true,
                    tiles: ModelRc::new(VecModel::from(vec![TileRow {
                        image: slint::Image::from_rgb8(slint::SharedPixelBuffer::new(200, 300)),
                        fraction: 1.,
                        ..Default::default()
                    }])),
                    ..Default::default()
                })
                .collect::<Vec<_>>(),
        )));
        ui.set_total_ratio(4.5);
        ui.set_section(6);
        ui.set_current_page(1);
        ui.show().unwrap();
        advance(100);

        for (width, height) in [(390., 844.), (1280., 800.)] {
            ui.window().set_size(LogicalSize::new(width, height));
            advance(100);
            for (mode, native_mode) in [
                (0, ReadingMode::Webtoon),
                (1, ReadingMode::LeftToRight),
                (2, ReadingMode::RightToLeft),
                (3, ReadingMode::Vertical),
            ] {
                app.view().reader.as_mut().unwrap().mode = native_mode;
                ui.set_reading_mode(mode);
                ui.set_current_page(1);
                ui.set_reader_platform_android(false);
                if mode == 0 && width > 1100. {
                    app.reader_zoom(&ui, 1., 0.5, 0.5);
                    ui.set_scroll_x(0.);
                    ui.set_scroll_y(-1.5 * ui.get_reader_width());
                    advance(100);
                    // The narrower desktop column remains fitted at 1.2x;
                    // a fitted axis stays centered and has no horizontal pan.
                    let point = (width * 0.5, height * 0.45);
                    let before = source_at(&ui, point.0, point.1);
                    wheel(&ui, point.0, point.1, 120., true);
                    let after = source_at(&ui, point.0, point.1);
                    assert!(
                        (before.0 - after.0).abs() < 0.003 && (before.1 - after.1).abs() < 0.003,
                        "Webtoon cursor anchor accounts for the centered desktop fit column"
                    );
                }
                // A contained image has no pan range on a still-fitted axis.
                // Begin this strict off-center check with room on both axes.
                let initial_zoom = if mode == 0 { 2. } else { 4. };
                app.reader_zoom(&ui, initial_zoom, 0.5, 0.5);
                ui.set_scroll_x(-(ui.get_reader_paged_width() - width).max(0.) / 2.);
                ui.set_scroll_y(if mode == 0 {
                    -1.5 * ui.get_reader_width()
                } else {
                    -(ui.get_reader_paged_height() - height).max(0.) / 2.
                });
                advance(100);
                let (x, y) = (width * 0.55, height * 0.45);
                let before = source_at(&ui, x, y);
                let page_steps = steps.borrow().len();
                wheel(&ui, x, y, 120., true);
                assert!(
                    (ui.get_zoom() - initial_zoom * 1.2).abs() < 0.001,
                    "Ctrl+wheel zooms mode {mode}"
                );
                let after = source_at(&ui, x, y);
                assert!(
                    (before.0 - after.0).abs() < 0.003 && (before.1 - after.1).abs() < 0.003,
                    "cursor source anchor at mode {mode}: {before:?} -> {after:?}"
                );
                assert_eq!(steps.borrow().len(), page_steps, "Ctrl wheel never pages");
                wheel(&ui, x, y, -120., true);
                assert!((ui.get_zoom() - initial_zoom).abs() < 0.001);
                for _ in 0..12 {
                    wheel(&ui, x, y, 120., true);
                }
                assert_eq!(ui.get_zoom(), MAX_ZOOM);
                assert!(
                    ui.get_reader_width() > 1100.,
                    "desktop magnification exceeds fit-width cap"
                );
                for _ in 0..24 {
                    wheel(&ui, x, y, -120., true);
                }
                assert_eq!(ui.get_zoom(), MIN_ZOOM);

                // Every zone/inversion is bypassed while magnified. These are
                // native presses reaching the real reader_tap handler above.
                for zone in [0, 1, 2, 3, 4] {
                    for inversion in [0, 1, 2, 3] {
                        let prefix = if mode == 0 { "webtoon" } else { "paged" };
                        reader_settings::update_series(
                            &series,
                            &format!("{prefix}_tap_zones"),
                            zone,
                        )
                        .unwrap();
                        reader_settings::update_series(
                            &series,
                            &format!("{prefix}_invert_taps"),
                            inversion,
                        )
                        .unwrap();
                        for zoom in [2., 4.] {
                            app.reader_zoom(&ui, zoom, 0.5, 0.5);
                            ui.set_reader_double_tap_enabled(false);
                            for touchscreen in [false, true] {
                                for fraction in [0.1, 0.5, 0.9] {
                                    ui.set_reader_osd(false);
                                    tap(&ui, touchscreen, width * fraction, height * 0.4);
                                    assert!(
                                        ui.get_reader_osd(),
                                        "zoomed tap toggles controls: mode {mode}, zone {zone}, inversion {inversion}"
                                    );
                                    assert_eq!(
                                        app.view().reader.as_ref().unwrap().anchor.page_index,
                                        1
                                    );
                                    assert_eq!(ui.get_current_page(), 1);
                                }
                            }
                        }
                    }
                }
                ui.set_reader_osd(false);
                ui.set_reader_double_tap_enabled(true);
                // Switch the simulated platform before computing the anchor;
                // Android and desktop now have different fitted strip widths.
                ui.set_reader_platform_android(true);
                app.reader_zoom(&ui, 1., 0.5, 0.5);
                ui.set_scroll_x(0.);
                ui.set_scroll_y(if mode == 0 {
                    -ui.get_reader_width() * 1.5
                } else {
                    0.
                });
                advance(100);
                let (cx, cy) = (width / 2., height * 0.4);
                // Exercise the production frame callbacks before native double
                // taps below, including switches and interruption. Off-center
                // source coordinates must remain fixed throughout the zoom.
                ui.global::<crate::Anim>().set_enabled(true);
                ui.global::<crate::ReaderSettings>()
                    .set_page_animations(true);
                // A contained axis must remain centered until it has pan
                // range. Test off-center anchoring on the already fitted axis.
                let anchor_x = if mode != 0 && ui.get_reader_paged_width() < width {
                    cx
                } else {
                    cx + 2.
                };
                let anchor_y = if mode != 0 && ui.get_reader_paged_height() < height {
                    height / 2.
                } else {
                    cy
                };
                let anchor = source_at(&ui, anchor_x, anchor_y);
                ui.invoke_reader_double_tap(anchor_x / width, anchor_y / height);
                advance(80);
                assert!(
                    ui.get_zoom() > 1. && ui.get_zoom() < 2.,
                    "double tap exposes intermediate scale: zoom={}, motion={}, active={}, mode={mode}",
                    ui.get_zoom(),
                    ui.get_reader_zoom_motion(),
                    ui.get_reader_zoom_animating()
                );
                let intermediate = source_at(&ui, anchor_x, anchor_y);
                assert!(
                    (anchor.0 - intermediate.0).abs() < 0.003
                        && (anchor.1 - intermediate.1).abs() < 0.003,
                    "animated anchor mode={mode} viewport={width}x{height} zoom={}: {anchor:?} -> {intermediate:?}",
                    ui.get_zoom()
                );
                advance(180);
                assert_eq!(ui.get_zoom(), 2.);
                let final_anchor = source_at(&ui, anchor_x, anchor_y);
                assert!(
                    (anchor.0 - final_anchor.0).abs() < 0.003
                        && (anchor.1 - final_anchor.1).abs() < 0.003
                );
                app.reader_zoom(&ui, 1., 0.5, 0.5);
                for (master, reader_motion) in [(false, true), (true, false)] {
                    ui.global::<crate::Anim>().set_enabled(master);
                    ui.global::<crate::ReaderSettings>()
                        .set_page_animations(reader_motion);
                    ui.invoke_reader_double_tap(0.5, 0.4);
                    assert_eq!(ui.get_zoom(), 2., "disabled animation settles immediately");
                    assert!(!ui.get_reader_zoom_animating());
                    app.reader_zoom(&ui, 1., 0.5, 0.5);
                }
                ui.global::<crate::Anim>().set_enabled(true);
                ui.global::<crate::ReaderSettings>()
                    .set_page_animations(true);
                ui.invoke_reader_double_tap(0.5, 0.4);
                advance(80);
                app.reader_zoom(&ui, 1.5, 0.5, 0.4);
                advance(300);
                assert_eq!(
                    ui.get_zoom(),
                    1.5,
                    "direct input cancels the animated target"
                );
                app.reader_zoom(&ui, 1., 0.5, 0.5);
                ui.invoke_reader_double_tap(0.5, 0.4);
                advance(80);
                ui.global::<crate::Anim>().set_enabled(false);
                advance(20);
                assert_eq!(ui.get_zoom(), 2., "disabling motion settles the target");
                assert!(!ui.get_reader_zoom_animating());
                ui.global::<crate::Anim>().set_enabled(true);
                app.reader_zoom(&ui, 1., 0.5, 0.5);
                ui.invoke_reader_double_tap(0.5, 0.4);
                advance(80);
                ui.invoke_reader_double_tap(0.5, 0.4);
                advance(250);
                assert_eq!(
                    ui.get_zoom(),
                    1.,
                    "a new double tap replaces the animated target"
                );
                ui.invoke_reader_double_tap(0.5, 0.4);
                advance(80);
                ui.set_section(5);
                advance(20);
                let interrupted_zoom = ui.get_zoom();
                advance(250);
                assert_eq!(
                    ui.get_zoom(),
                    interrupted_zoom,
                    "navigation cancels stale frames"
                );
                assert!(!ui.get_reader_zoom_animating());
                ui.set_section(6);
                app.reader_zoom(&ui, 1., 0.5, 0.5);
                advance(50);
                for expected in [2., 1.] {
                    ui.set_reader_osd(false);
                    touch(&ui, 1, cx, cy, TouchPhase::Started);
                    advance(30);
                    touch(&ui, 1, cx, cy, TouchPhase::Ended);
                    advance(70);
                    touch(&ui, 1, cx + 2., cy, TouchPhase::Started);
                    advance(30);
                    touch(&ui, 1, cx + 2., cy, TouchPhase::Ended);
                    advance(80);
                    assert!(
                        ui.get_zoom() > 1. && ui.get_zoom() < 2.,
                        "native double tap animates in mode {mode}"
                    );
                    advance(220);
                    assert!(
                        (ui.get_zoom() - expected).abs() < 0.001,
                        "double tap remains fit/2x in mode {mode}"
                    );
                    assert!(!ui.get_reader_osd());
                }
                let page_steps = steps.borrow().len();
                touch(&ui, 11, cx - 20., cy, TouchPhase::Started);
                advance(50);
                touch(&ui, 22, cx + 20., cy, TouchPhase::Started);
                advance(800);
                assert!(
                    !ui.get_reader_osd() && !ui.get_reader_context_visible(),
                    "second finger cancels taps/hold before pinch threshold"
                );
                touch(&ui, 11, cx - 30., cy, TouchPhase::Moved);
                advance(20);
                for (right, expected) in [
                    (45., 1.5),
                    (70., 2.),
                    (20., 1.),
                    (45., 1.5),
                    (170., 4.),
                    (-30., 0.5),
                    (20., 1.),
                    (70., 2.),
                    (20., 1.),
                ] {
                    touch(&ui, 22, cx + right, cy, TouchPhase::Moved);
                    advance(20);
                    assert!(
                        (ui.get_zoom() - expected).abs() < 0.005,
                        "raw finger distance gives exact scale {expected} in mode {mode}, got {}",
                        ui.get_zoom()
                    );
                }
                touch(&ui, 11, cx - 30., cy, TouchPhase::Ended);
                advance(800);
                touch(&ui, 22, cx + 20., cy, TouchPhase::Ended);
                advance(400);
                assert_eq!(steps.borrow().len(), page_steps);
                assert!(
                    !ui.get_reader_osd() && !ui.get_reader_context_visible(),
                    "remaining finger is consumed through release"
                );
                assert_eq!(ui.get_current_page(), 1);
                ui.set_reader_double_tap_enabled(false);
                for lifted in [11, 22] {
                    for phase in [TouchPhase::Ended, TouchPhase::Cancelled] {
                        touch(&ui, 11, cx - 20., cy, TouchPhase::Started);
                        advance(50);
                        touch(&ui, 22, cx + 20., cy, TouchPhase::Started);
                        advance(800);
                        touch(&ui, lifted, cx, cy, phase);
                        advance(800);
                        let remaining = if lifted == 11 { 22 } else { 11 };
                        touch(&ui, remaining, cx + 5., cy, TouchPhase::Moved);
                        touch(&ui, remaining, cx + 5., cy, TouchPhase::Ended);
                        advance(400);
                        assert!(
                            !ui.get_reader_osd() && !ui.get_reader_context_visible(),
                            "unrecognized two-finger input never becomes a tap/hold"
                        );
                        assert_eq!(steps.borrow().len(), page_steps);
                        tap(&ui, true, cx, cy);
                        assert!(
                            ui.get_reader_osd(),
                            "fresh independent contact works after both fingers release"
                        );
                        ui.set_reader_osd(false);
                    }
                }
            }
        }
        chapter_gap_zoom_anchors_use_reprojected_image_points(&ui, &app);
        app.invalidate();
    }
}
