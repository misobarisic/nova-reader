use crate::perf::OnUi;
use crate::reader_modes::{self, ModeChoice};
use crate::{
    AppWindow, Appearance, EntryCategoryRow, ExtensionRow, ItemRow, PageRow, SettingRow, TileRow,
    page_store::{PageImage, WeakPage},
    services::{Result, Services, error, now},
};
use nova_reader_ui::backend_text as text;
use reader_domain::{
    Bookmark, Chapter, ChapterId, ReadingMode, ReadingProgress, ResumeAnchor, Series,
};
use reader_sources::{CancelToken, Source, SourceDescriptor};
use serde_json::json;
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
};

mod callbacks;
mod chapter_labels;
mod choices;
mod display_tiles;
mod encoded_pages;
mod entry_actions;
mod image_queue;
mod persistence;
mod reader_context;
mod reading;
mod rendering;
mod retry;
mod screencap;
mod source_actions;
mod window;
mod writer;
pub(crate) use chapter_labels::publish_chapter_filter_counts;
use chapter_labels::*;
use choices::*;
use display_tiles::*;
use encoded_pages::*;
#[cfg(test)]
pub(crate) use entry_actions::toggle_chapter_read;
#[cfg(test)]
use entry_actions::*;
use image_queue::*;
use reader_context::*;
use reading::*;
use retry::*;
#[cfg(test)]
pub(crate) use screencap::DEVICE_SNAPSHOTS;
use screencap::*;
pub use window::run;
pub(crate) use writer::ADDON_WRITER;
pub(crate) use writer::DOMAIN_WRITER;
pub(crate) use writer::Writer;
#[path = "chapter_batch.rs"]
mod chapter_batch;
#[path = "chapter_selection.rs"]
mod chapter_selection;
#[path = "downloads.rs"]
mod downloads;

#[path = "browse_page.rs"]
mod browse_page;
#[path = "library_navigation.rs"]
mod library_navigation;
#[path = "library_pager.rs"]
mod library_pager;
#[path = "library_pick.rs"]
mod library_pick;
#[path = "library_selection.rs"]
mod library_selection;
#[path = "library_view.rs"]
mod library_view;
#[path = "undo.rs"]
mod undo;
pub(crate) use browse_page::set_global_posters;
pub(crate) use library_pager::set_posters as set_pager_posters;
pub(crate) use library_pick::set_poster as set_pick_poster;
#[path = "timeline_groups.rs"]
mod timeline_groups;
#[path = "timeline_page.rs"]
pub(crate) mod timeline_page;

thread_local! {
    // The Library category the main list last showed (see `render`).
    static SHOWN_CATEGORY: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

static LIFECYCLE: OnceLock<Weak<Controller>> = OnceLock::new();
/// A sync batch arrived while the reader covered the library.
/// A sync batch's profile changes, held while a book was open.
static PROFILES_SYNCED_WHILE_READING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static SYNCED_WHILE_READING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
#[path = "backup_actions.rs"]
mod backup_actions;
#[path = "gallery_presentation.rs"]
mod gallery_presentation;
#[path = "page_overview.rs"]
mod page_overview;
#[path = "profile_actions.rs"]
mod profile_actions;
#[path = "reader_band_read_ahead.rs"]
mod reader_band_read_ahead;
#[path = "reader_capture_editor.rs"]
mod reader_capture_editor;
#[path = "reader_capture_sources.rs"]
mod reader_capture_sources;
#[path = "reader_chapter_navigation.rs"]
mod reader_chapter_navigation;
#[path = "reader_continuity.rs"]
mod reader_continuity;
#[path = "reader_controls.rs"]
mod reader_controls;
#[cfg(test)]
#[path = "reader_handoff_tests.rs"]
mod reader_handoff_tests;
#[path = "reader_open.rs"]
mod reader_open;
#[cfg(test)]
#[path = "reader_preview.rs"]
mod reader_preview;
#[path = "reader_progressive.rs"]
mod reader_progressive;
#[cfg(test)]
#[path = "reader_read_ahead_tests.rs"]
mod reader_read_ahead_tests;
#[path = "reader_save_image.rs"]
mod reader_save_image;
#[path = "reader_scroll_admission.rs"]
mod reader_scroll_admission;
#[path = "thumbnail_cache_settings.rs"]
mod thumbnail_cache_settings;
#[cfg(target_os = "android")]
/// Android Stop, SaveState and Destroy: the process may be killed next, so
/// wait for the save, but at most `LIFECYCLE_WAIT`. Android delivers these on
/// the UI thread, which also reads input: a save stuck behind a library
/// rewrite or a sync commit held it for seconds, and a pending tap or key
/// then gets the app killed as not responding.
pub fn flush_lifecycle() {
    if let Some(app) = LIFECYCLE.get().and_then(Weak::upgrade) {
        app.metadata_refresh.pause();
        app.flush_bounded(LIFECYCLE_WAIT);
    }
}

#[cfg(target_os = "android")]
/// Android Pause: queue the save and return. Stop follows when the app
/// really leaves the screen, and waits there.
pub fn flush_lifecycle_soon() {
    if let Some(app) = LIFECYCLE.get().and_then(Weak::upgrade) {
        app.metadata_refresh.pause();
        app.flush_detached();
    }
}

#[cfg(target_os = "android")]
const LIFECYCLE_WAIT: std::time::Duration = std::time::Duration::from_secs(2);
#[derive(Clone)]
enum Row {
    Series(Series),
    Chapter(Chapter),
}
/// Counts scroll frames that reached the reader, so a frame deferred by view
/// contention is replayed only if nothing newer has been applied since.
static POSITION_FRAME: AtomicU64 = AtomicU64::new(0);
/// A reflow lost to view-lock contention. The next scroll frame replays it;
/// otherwise the stale width would make every later frame bail out.
static REFLOW_PENDING: AtomicBool = AtomicBool::new(false);
#[derive(Clone)]
enum PageInput {
    Verified(Box<crate::page_inventory::Resource>),
    #[cfg(test)]
    Local {
        path: PathBuf,
        id: String,
    },
    Remote(reader_sources::Page),
}
impl PageInput {
    fn read(&self, source: Option<&Source>, cancel: &CancelToken) -> Result<PageImage> {
        cancel.check().map_err(error)?;
        let cap = reader_engine::current_limits().max_encoded_bytes;
        let page = match self {
            Self::Verified(resource) => resource.read(cancel)?,
            #[cfg(test)]
            Self::Local { path, id } => {
                use std::io::Read;
                reader_handoff_tests::PAGE_READS
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(id.clone());
                let file = std::fs::File::open(path).map_err(error)?;
                if file.metadata().map_err(error)?.len() > cap as u64 {
                    return Err(text::tr("Image exceeds byte limit"));
                }
                let mut bytes = Vec::new();
                file.take(cap as u64 + 1)
                    .read_to_end(&mut bytes)
                    .map_err(error)?;
                PageImage::from_stored(bytes)?
            }
            Self::Remote(page) => PageImage::from_encoded(
                source
                    .ok_or_else(|| text::tr("Source unavailable"))?
                    .fetch_page_limited(&page.url, &page.headers, cancel, cap)
                    .map_err(error)?,
            ),
        };
        cancel.check().map_err(error)?;
        if page.encoded_len() > cap {
            return Err(text::tr("Image exceeds byte limit"));
        }
        Ok(page)
    }
}
/// Sleep in bounded slices so pause/cancel/shutdown release the queue quickly.
/// Whether `token` belongs to the library refresh this view still shows.
fn refresh_is_current(view: &View, token: &CancelToken) -> bool {
    view.timeline
        .refresh_cancel
        .as_ref()
        .is_some_and(|running| running.same(token))
}
struct CatalogueState {
    source_id: String,
    rows: Vec<Series>,
    query: String,
    catalogue: String,
    page: usize,
    has_more: bool,
    page_error: String,
    selected: usize,
    filters_active: bool,
}
#[derive(Default)]
struct View {
    section: i32,
    /// The current visit to a title's detail screen, kept through the reader
    /// and page overview so its "new" chapters stay marked until it is left.
    chapter_news: Option<crate::chapter_news::Visit>,
    /// Chapters selected on the detail screen; `Some` while selecting.
    chapter_selection: Option<BTreeSet<ChapterId>>,
    /// Titles selected in My Library; `Some` while selecting.
    library_selection: Option<library_selection::Selection>,
    /// The open Pick for me sheet.
    library_pick: Option<library_pick::Session>,
    rows: Vec<Row>,
    downloads: downloads::DownloadView,
    download_states: BTreeMap<ChapterId, reader_downloads::JobStatus>,
    download_refreshing: bool,
    download_refresh_again: bool,
    download_revision: u64,
    choices: Vec<Choice>,
    selected: usize,
    series: Option<Series>,
    chapters: Vec<Chapter>,
    reader: Option<Reader>,
    overview: Option<page_overview::Overview>,
    reader_open: Option<ChapterId>,
    /// Detail's "Read again": the next prepare for this chapter ignores its
    /// stored place and starts at image one.
    reread: Option<ChapterId>,
    catalogue: String,
    query: String,
    page: usize,
    has_more: bool,
    catalogue_page_error: String,
    pending: Option<ReadingProgress>,
    library_navigation: library_navigation::State,
    /// The state the last render drew. Switching Library category changes no
    /// data, so it re-filters this instead of re-reading the database.
    rendered: Option<Arc<reader_domain::ReaderState>>,
    /// The last position queued for saving, until a flush confirms it.
    left_progress: Option<ReadingProgress>,
    settings_package: Option<String>,
    source_filters: crate::source_filters::FilterSet,
    source_browser: crate::source_browser::SourceBrowser,
    source_filters_loaded: bool,
    source_filters_loading: bool,
    /// Filter values captured when the user pressed Apply. Pagination must keep
    /// sending these even while the draft in `source_filters` is being edited.
    applied_filters: serde_json::Value,
    filters_active: bool,
    saved_catalogue: Option<CatalogueState>,
    artwork_rows: Vec<Option<Series>>,
    /// Cover keys of the Library's swipe pages, kept beside the visible ones.
    pager_artwork: BTreeSet<String>,
    artwork_seen: BTreeMap<usize, std::time::Instant>,
    artwork_pruned: Option<std::time::Instant>,
    /// Updates and History: grouping state and the published lines.
    timeline: timeline_page::State,
    /// The removal the undo bar offers back.
    pending_undo: Option<undo::PendingUndo>,
    /// Browse: search across sources.
    global_search: browse_page::GlobalSearch,
}
fn reader_series_title(view: &View) -> Option<&str> {
    let reader = view.reader.as_ref()?;
    view.series
        .as_ref()
        .filter(|series| series.id == reader.chapter.series)
        .map(|series| series.title.as_str())
}

/// The finish of a chapter-row edit: the Downloads list redraws itself.
fn entry_written(app: &Arc<Controller>, ui: &AppWindow, result: Result<()>) {
    if let Err(message) = result {
        ui.set_status(message.into());
    } else if app.view().section == 7 {
        app.download_list(ui);
    } else {
        app.render(ui);
    }
}

/// The usual finish of a library edit: report a failure, draw the result.
fn rendered(app: &Arc<Controller>, ui: &AppWindow, result: Result<()>) {
    if let Err(message) = result {
        ui.set_status(message.into());
    }
    app.render(ui);
}

struct Controller {
    services: Services,
    progress_checkpoint: crate::progress_checkpoint::ProgressWriter,
    artwork: crate::artwork::ArtworkLoader,
    chapter_cache: Arc<crate::chapter_cache::ChapterCache>,
    capture_originals: Mutex<reader_capture_sources::Originals>,
    thumbnail_service: OnceLock<Arc<crate::page_thumbnails::PageThumbnails>>,
    image_worker_live: AtomicBool,
    view: Mutex<View>,
    generation: AtomicU64,
    cancel: Mutex<CancelToken>,
    images: mpsc::Sender<ImageTask>,
    download_serial: Mutex<()>,
    active_image: Mutex<Option<(usize, CancelToken)>>,
    continuation_work: reader_continuity::ContinuationWork,
    metadata_refresh: Arc<crate::metadata_refresh::Scheduler>,
}

/// More's index search: every query word must appear in the destination's
/// title or keywords, ignoring case.
fn more_search_matches(text: &str, query: &str) -> bool {
    let text = text.to_lowercase();
    query
        .split_whitespace()
        .all(|word| text.contains(&word.to_lowercase()))
}

impl Controller {
    fn refresh_synced(self: &Arc<Self>, ui: &AppWindow) {
        // Two profile-directory reads and a new profiles model per batch;
        // while a book is open that waits until it closes (`navigate`).
        if self.view().section == 6 {
            PROFILES_SYNCED_WHILE_READING.store(true, Ordering::Release);
        } else {
            self.reconcile_profiles(ui);
        }
        let settings_package = { self.view().settings_package.clone() };
        if ui.get_section() == 8
            && let Some(package) = settings_package
        {
            crate::source_compression::select(ui, &package);
        }
        if self.view().section == 6 {
            // The open book covers the library. Rebuilding every row for
            // each sync batch held the UI thread (page turns, input) for
            // nothing; leaving the book draws it once (`navigate`).
            SYNCED_WHILE_READING.store(true, Ordering::Release);
            return;
        }
        self.refresh_library(ui);
        self.refresh_download_states(ui);
        if self.view().section != 3 || ui.get_source_catalog_open() {
            return;
        }
        let generation = self.generation.load(Ordering::Acquire);
        let adult = ui.get_show_adult();
        let app = self.clone();
        let weak = ui.as_weak();
        crate::profiles::spawn(move || {
            let sources = app.browse_sources(adult);
            let _ = weak.on_ui(move |ui| {
                if app.generation.load(Ordering::Acquire) == generation
                    && app.view().section == 3
                    && !ui.get_source_catalog_open()
                    && ui.get_show_adult() == adult
                {
                    match sources {
                        Ok(sources) => app.publish_sources(&ui, sources),
                        Err(error) => ui.set_status(error.into()),
                    }
                }
            });
        });
    }
    fn metadata_refresh_allowed(&self, ui: &AppWindow) -> bool {
        crate::metadata_refresh::foreground()
            && crate::metadata_refresh::surface_allowed(self.view().section)
            && ui.window().is_visible()
            && !ui.window().is_minimized()
            && !ui.get_busy()
    }
    fn refresh_metadata(self: &Arc<Self>, ui: &AppWindow) {
        if !self.metadata_refresh_allowed(ui) {
            self.metadata_refresh.pause();
            return;
        }
        let weak = ui.as_weak();
        let app = Arc::downgrade(self);
        // Each refreshed title renders as soon as its source answers rather
        // than after the slowest source in the batch.
        self.metadata_refresh
            .tick(self.services.clone(), move |done| {
                let app = app.clone();
                let _ = weak.on_ui(move |ui| {
                    if let Some(app) = app.upgrade()
                        && app.metadata_refresh_allowed(&ui)
                    {
                        crate::startup_trace::mark("metadata_refresh.first_title_rendered");
                        if done {
                            crate::startup_trace::mark("metadata_refresh.batch_rendered");
                        }
                        app.refresh_library(&ui);
                    }
                });
            });
    }
    fn view(&self) -> std::sync::MutexGuard<'_, View> {
        self.view.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn invalidate(&self) -> (u64, CancelToken) {
        self.metadata_refresh.pause();
        if let Some(service) = self.thumbnail_service.get() {
            service.cancel();
        }
        self.artwork.invalidate();
        self.chapter_cache.deactivate();
        let generation = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        let mut current = self.cancel.lock().unwrap_or_else(|e| e.into_inner());
        current.cancel();
        self.continuation_work.cancel();
        if let Some((_, cancel)) = self
            .active_image
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            cancel.cancel();
        }
        *current = CancelToken::default();
        (generation, current.clone())
    }
    fn chapter_cache_maintenance(self: &Arc<Self>, ui: &AppWindow, clear: bool) {
        if self
            .chapter_cache
            .maintenance_busy
            .swap(true, Ordering::AcqRel)
        {
            return;
        }
        if clear {
            self.chapter_cache.invalidate_writes();
        }
        let settings = ui.global::<crate::ImageStorageSettings>();
        settings.set_chapter_cache_busy(true);
        settings.set_chapter_cache_status("".into());
        let cache = self.chapter_cache.clone();
        let weak = ui.as_weak();
        crate::profiles::spawn(move || {
            let removed = clear.then(|| cache.clear());
            let (bytes, files) = cache.usage();
            let failed = cache.clone();
            if weak
                .on_ui(move |ui| {
                    cache.maintenance_busy.store(false, Ordering::Release);
                    let settings = ui.global::<crate::ImageStorageSettings>();
                    settings.set_chapter_cache_busy(false);
                    settings.set_chapter_cache_info(
                        format!(
                            "{}: {files} {} · {:.1} MiB",
                            text::tr("Viewed chapter cache"),
                            text::tr("files"),
                            bytes as f64 / (1024. * 1024.)
                        )
                        .into(),
                    );
                    if let Some((_, count)) = removed {
                        settings.set_chapter_cache_status(
                            format!("{}: {count}", text::tr("Temporary chapter files removed"))
                                .into(),
                        );
                    }
                    // Page entry requests both counters. The shared maintenance
                    // guard may defer the thumbnail query until this one ends.
                    settings.invoke_thumbnail_cache_refresh();
                })
                .is_err()
            {
                failed.maintenance_busy.store(false, Ordering::Release);
            }
        });
    }
    fn task<T: Send + 'static>(
        self: &Arc<Self>,
        ui: &AppWindow,
        work: impl FnOnce(&Arc<Self>, &CancelToken) -> Result<T> + Send + 'static,
        complete: impl FnOnce(&Arc<Self>, &AppWindow, T) + Send + 'static,
    ) {
        // Queue the positions here; the worker stores them before `work`
        // reads the library. Waiting for that save on the UI thread held
        // every tap that starts a task behind a whole-library write.
        self.checkpoint_library();
        self.checkpoint_progress();
        let (generation, cancel) = self.invalidate();
        ui.set_busy(true);
        ui.set_status("".into());
        let app = self.clone();
        let weak = ui.as_weak();
        crate::profiles::spawn(move || {
            app.save_queued();
            let result = work(&app, &cancel);
            let _ = weak.on_ui(move |ui| {
                if app.generation.load(Ordering::Acquire) != generation {
                    return;
                }
                ui.set_busy(false);
                match result {
                    Ok(value) => complete(&app, &ui, value),
                    Err(error) => ui.set_status(text::tr(&error).into()),
                }
            });
        });
    }
    fn request_artwork(&self, ui: &AppWindow, first: i32, last: i32) {
        // Viewport changes can arrive while render publishes a new model.
        // That render hydrates cached pixels itself; cold loads retry next turn.
        let mut view = match self.view.try_lock() {
            Ok(view) => view,
            Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return,
        };
        if view.section == 5 {
            let series = view.series.clone();
            drop(view);
            if ui.get_series_poster().size().width == 0
                && let Some(series) = series
            {
                self.artwork.request(&series);
            }
            return;
        }
        if ![0, 1, 2, 3].contains(&view.section) {
            return;
        }
        let first = (first.max(0) as usize).min(view.artwork_rows.len());
        let last = (last.max(0) as usize).min(view.artwork_rows.len());
        let now = std::time::Instant::now();
        let model = ui.get_items();
        let mut requests = Vec::new();
        for i in first..last {
            view.artwork_seen.insert(i, now);
            if model
                .row_data(i)
                .is_some_and(|r| r.poster.size().width == 0)
                && let Some(s) = view.artwork_rows[i].clone()
            {
                requests.push(s);
            }
        }
        if view
            .artwork_pruned
            .is_none_or(|t| now.duration_since(t).as_secs() >= 1)
        {
            let desired = view
                .artwork_seen
                .iter()
                .filter(|(_, t)| now.duration_since(**t).as_millis() <= 600)
                .filter_map(|(i, _)| view.artwork_rows.get(*i).and_then(|s| s.as_ref()))
                .map(crate::artwork::key)
                .chain(
                    view.pager_artwork
                        .iter()
                        .filter(|_| view.section == 0)
                        .cloned(),
                )
                .chain(
                    view.library_pick
                        .as_ref()
                        .and_then(|pick| pick.poster_key()),
                )
                .filter(|key| !key.is_empty())
                .collect::<BTreeSet<_>>();
            self.artwork.retain(&desired);
            view.artwork_pruned = Some(now);
        }
        drop(view);
        for series in requests {
            self.artwork.request(&series);
        }
    }
    fn navigate(self: &Arc<Self>, ui: &AppWindow, section: i32) {
        let _timer = crate::perf::Timer::new("ui.navigate");
        if section != 6 && PROFILES_SYNCED_WHILE_READING.swap(false, Ordering::AcqRel) {
            self.reconcile_profiles(ui);
        }
        // The startup picker cannot be left without choosing a profile.
        if section != 24 && self.profile_selection_required(ui) {
            return;
        }
        if section == 24 {
            self.publish_profiles(ui);
        } else {
            ui.global::<crate::ProfilesBridge>().set_error("".into());
        }
        ui.invoke_remember_library_position();
        if section == 23 && self.gallery_return(ui) {
            return;
        }
        self.clear_overview_images(ui);
        self.view().overview = None;
        if section != 23 {
            // Drop the tiles too: the overview timer would otherwise keep
            // rewriting every row of a large gallery for the whole session.
            ui.set_overview_tiles(ModelRc::default());
        }
        if section == 22 {
            crate::image_limits_ui::refresh(ui);
        }
        if section == 21
            && let Ok(state) = self.services.domain.shared()
        {
            crate::download_cleanup::refresh(ui, &state);
        }
        if section == 3 {
            ui.set_source_catalog_open(false);
        }
        // About's "why it last closed" (Android keeps the reasons).
        if section == 13 {
            crate::diagnostics::publish_last_exit(ui);
        }
        self.flush_in_background(ui);
        self.invalidate();
        ui.set_busy(false);
        ui.set_status("".into());
        if section != 6 {
            ui.set_pages(ModelRc::default());
            ui.set_total_ratio(0.0);
            {
                let mut view = self.view();
                view.reader = None;
                view.reader_open = None;
            }
            ui.set_reader_opening(false);
        }
        {
            let mut view = self.view();
            view.section = section;
            view.has_more = false;
            if section == 0 {
                view.query = ui.get_library_query().to_string();
            } else if section != 3 {
                view.query.clear();
            }
        }
        if section == 3 {
            let adult = ui.get_show_adult();
            self.task(
                ui,
                move |app, _| app.browse_sources(adult),
                |app, ui, sources| app.publish_sources(ui, sources),
            );
        } else if section == 7 {
            self.download_list(ui);
        } else if section == 4 && SYNCED_WHILE_READING.swap(false, Ordering::AcqRel) {
            // A sync arrived while a book was open (`refresh_synced`): the
            // retained series page still shows what came before it.
            self.render(ui);
        } else if section == 4 || section >= 9 {
            // These retained pages own their content. Publishing their route
            // must not deserialize/rebuild a potentially large library first.
            ui.set_section(section);
            crate::perf::set_reading(false);
        } else {
            self.render(ui);
            if section == 5 {
                self.refresh_download_states(ui);
            }
        }
        self.refresh_metadata(ui);
    }
    fn return_to_catalogue(self: &Arc<Self>, ui: &AppWindow) {
        ui.invoke_prepare_catalogue_return();
        self.flush_in_background(ui);
        self.invalidate();
        let vanished;
        {
            let mut view = self.view();
            view.rows.clear();
            view.has_more = false;
            view.page = 0;
            view.catalogue_page_error.clear();
            let saved = view.saved_catalogue.take();
            // The saved catalogue may have been hidden or its addon removed while
            // the user was away; reopening it would show some other source.
            vanished = saved
                .as_ref()
                .is_some_and(|saved| !view.choices.iter().any(|c| c.id == saved.source_id));
            if let Some(mut saved) = saved
                && let Some(selected) = view.choices.iter().position(|c| c.id == saved.source_id)
            {
                saved.selected = selected;
                view.rows = saved.rows.iter().cloned().map(Row::Series).collect();
                view.query = saved.query.clone();
                view.catalogue = saved.catalogue.clone();
                view.page = saved.page;
                view.has_more = saved.has_more;
                view.catalogue_page_error = saved.page_error.clone();
                view.selected = saved.selected;
                view.filters_active = saved.filters_active;
                view.saved_catalogue = Some(saved);
            }
            view.section = 3;
            view.reader = None;
        }
        ui.set_pages(ModelRc::default());
        ui.set_total_ratio(0.);
        ui.set_busy(false);
        ui.set_status("".into());
        if vanished {
            ui.set_source_catalog_open(false);
            self.navigate(ui, 3);
            return;
        }
        ui.set_source_catalog_open(true);
        self.render(ui);
    }
    fn browse(self: &Arc<Self>, ui: &AppWindow, kind: &str, query: Option<String>, next: bool) {
        if next && ui.get_busy() {
            return;
        }
        if next {
            let view = self.view();
            if view.section != 3
                || !ui.get_source_catalog_open()
                || (!view.has_more && view.page > 0)
            {
                return;
            }
        }
        let choice = {
            let view = self.view();
            view.choices.get(view.selected).cloned()
        };
        let Some(choice) = choice else {
            ui.set_status(text::tr("Install and choose a source first.").into());
            return;
        };
        if !choice.enabled {
            ui.set_status(text::tr("Enable this source to browse it.").into());
            return;
        }
        let (op, query, page, catalogue, filters) = {
            let mut view = self.view();
            view.section = 3;
            view.catalogue_page_error.clear();
            if let Some(saved) = &mut view.saved_catalogue {
                saved.page_error.clear();
            }
            ui.set_catalogue_page_error("".into());
            if let Some(query) = query {
                view.query = query;
            }
            if !next {
                view.page = 0;
                view.has_more = false;
                view.saved_catalogue = None;
                ui.set_has_more(false);
                ui.set_catalogue_scroll_y(0.);
                view.rows.clear();
                crate::artwork::set_items(ui, ModelRc::default());
                if !kind.is_empty() {
                    view.catalogue = kind.into();
                    view.filters_active = kind == "filtered";
                }
            }
            (
                if view.query.is_empty() && !view.filters_active {
                    "browse"
                } else {
                    "search"
                },
                view.query.clone(),
                if next {
                    view.page.saturating_add(1).max(1)
                } else {
                    1
                },
                view.catalogue.clone(),
                applied_browse_filters(&view),
            )
        };
        let source_id = choice.id.clone();
        self.task(
            ui,
            move |app, cancel| {
                // Keep source failures inside the successful task envelope so
                // generation-checked completion owns pagination's retry state.
                Ok((|| {
                    let source = app
                        .services
                        .sources
                        .source(&choice.package)
                        .map_err(error)?;
                    let response = source
                        .call_cancelled(
                            op,
                            &json!({
                                "sourceId": choice.id,
                                "catalogue": catalogue,
                                "query": query,
                                "page": page,
                                "filters": filters,
                            }),
                            cancel,
                        )
                        .map_err(error)?;
                    let listing: reader_sources::Listing =
                        serde_json::from_value(response).map_err(error)?;
                    let series = listing
                        .items
                        .into_iter()
                        .map(|s| app.services.series_listing(&choice.id, s))
                        .collect::<Vec<_>>();
                    Ok((series, listing.has_next_page))
                })())
            },
            move |app, ui, result| app.complete_browse(ui, source_id, page, next, result),
        );
    }
    fn complete_browse(
        &self,
        ui: &AppWindow,
        source_id: String,
        page: usize,
        next: bool,
        result: Result<(Vec<Series>, bool)>,
    ) {
        let mut view = self.view();
        let result = result.and_then(|(series, more)| {
            if more
                && !series.iter().any(|series| {
                    !view
                        .rows
                        .iter()
                        .any(|r| matches!(r, Row::Series(s) if s.id == series.id))
                })
            {
                Err(text::tr(
                    "The source returned no new titles. Retry to load this page again.",
                ))
            } else {
                Ok((series, more))
            }
        });
        let (series, more) = match result {
            Ok(result) => result,
            Err(error) => {
                view.catalogue_page_error = text::tr(&error);
                if let Some(saved) = &mut view.saved_catalogue {
                    saved.page_error = text::tr(&error);
                }
                ui.set_catalogue_page_error(view.catalogue_page_error.clone().into());
                return;
            }
        };
        view.catalogue_page_error.clear();
        if !next {
            view.rows.clear();
        }
        for series in series {
            if !view
                .rows
                .iter()
                .any(|r| matches!(r,Row::Series(s) if s.id == series.id))
            {
                view.rows.push(Row::Series(series));
            }
        }
        view.has_more = more;
        view.page = page;
        view.saved_catalogue = Some(CatalogueState {
            source_id,
            rows: view
                .rows
                .iter()
                .filter_map(|r| {
                    if let Row::Series(s) = r {
                        Some(s.clone())
                    } else {
                        None
                    }
                })
                .collect(),
            query: view.query.clone(),
            catalogue: view.catalogue.clone(),
            page: view.page,
            has_more: more,
            selected: view.selected,
            filters_active: view.filters_active,
            page_error: String::new(),
        });
        drop(view);
        self.render(ui);
    }
    fn open_series(self: &Arc<Self>, ui: &AppWindow, series: Series) {
        ui.invoke_remember_library_position();
        if crate::content_presentation::Settings::load(&series.id)
            .unwrap_or_default()
            .effective()
            == crate::content_presentation::Presentation::Gallery
        {
            self.open_gallery(ui, series);
            return;
        }
        self.clear_overview_images(ui);
        self.view().overview = None;
        ui.set_detail_origin(self.view().section);
        if self.view().series.as_ref().map(|current| &current.id) != Some(&series.id) {
            ui.set_chapter_filter(0);
        }
        self.flush_in_background(ui);
        {
            let mut view = self.view();
            view.series = Some(series.clone());
            view.section = 5;
        }
        let cached = self
            .services
            .domain
            .shared()
            .map(|s| s.chapters.iter().any(|c| c.id.series == series.id))
            .unwrap_or(false);
        // The catalogue already gives us enough to show the hero. Publish it
        // before starting provider work, so slow chapter lists never hold the
        // user on Browse or leave the previous entry's chapters on screen.
        ui.set_status("".into());
        ui.set_busy(false);
        self.render(ui);
        if cached {
            self.invalidate();
            self.refresh_download_states(ui);
            return;
        }
        self.task(
            ui,
            move |app, cancel| app.services.details(&series, cancel),
            |app, ui, (series, chapters)| {
                let mut view = app.view();
                view.series = Some(series);
                view.chapters = chapters;
                view.section = 5;
                drop(view);
                app.render(ui);
                app.refresh_download_states(ui);
            },
        );
    }
    fn mount_pages(&self, ui: &AppWindow) {
        let view = self.view();
        let Some(reader) = &view.reader else {
            return;
        };
        let positions = reader.page_positions();
        let rows = reader
            .ratios
            .iter()
            .enumerate()
            .map(|(i, ratio)| PageRow {
                page_id: reader.row_page_id(i).into(),
                image: slint::Image::default(),
                tiles: ModelRc::default(),
                ratio: *ratio,
                position: positions[i],
                loaded: false,
                preview: false,
                error: "".into(),
            })
            .collect::<Vec<_>>();
        ui.set_total_ratio(reader.total_extent());
        ui.set_pages(ModelRc::new(VecModel::from(rows)));
    }
    fn restore_position(&self, ui: &AppWindow) {
        let view = self.view();
        let Some(reader) = &view.reader else {
            return;
        };
        let index = reader
            .anchor
            .page_index
            .min(reader.pages.len().saturating_sub(1));
        if reader.mode != ReadingMode::Webtoon {
            // Paged frames have their own local pan. Chapter-stacked resume
            // coordinates belong only to the scrolling Webtoon canvas.
            return;
        }
        let gap = reader
            .anchor_gap
            .as_ref()
            .filter(|(page, _)| reader.anchor.offset() >= 1.0 && *page == reader.anchor.page_id)
            .map_or(0., |(_, gap)| {
                gap.min(reader.gap_after(index) / ui.get_reader_width())
            });
        let offset = reader.page_position(index)
            + reader.ratios[index] * reader.anchor.offset() as f32
            + gap;
        ui.set_scroll_y(-offset * ui.get_reader_width());
    }
    fn choose_reader_mode(
        self: &Arc<Self>,
        ui: &AppWindow,
        index: i32,
        write: impl FnOnce(&reader_domain::SeriesId, ModeChoice) -> Result<()>,
    ) {
        let (series, previous) = {
            let view = self.view();
            let Some(reader) = view.reader.as_ref() else {
                return;
            };
            (reader.chapter.series.clone(), reader.mode_choice)
        };
        let Some(choice) = ModeChoice::from_selection(index) else {
            ui.set_reader_mode_choice(previous.selection());
            return;
        };
        if let Err(message) = write(&series, choice) {
            ui.set_reader_mode_choice(previous.selection());
            ui.set_status(format!("{}: {message}", text::tr("Could not save reading mode")).into());
            return;
        }
        let mode = {
            let mut view = self.view();
            let Some(reader) = view.reader.as_mut() else {
                return;
            };
            if reader.chapter.series != series {
                return;
            }
            // Leave `reader.mode` for apply_reader_preferences to resolve: it
            // compares the old and new mode to decide whether the 96px chapter
            // gaps change row positions.
            reader.mode_choice = choice;
            reader.mode_switching = true;
            reader.budget_blocked.clear();
            choice.resolve(reader.automatic_mode)
        };
        ui.set_reader_mode_choice(choice.selection());
        ui.set_reading_mode(mode_index(mode));
        self.apply_reader_preferences(ui);
        self.restore_position(ui);
        if let Some(reader) = self.view().reader.as_mut() {
            reader.mode_switching = false;
        }
        self.step_page(ui, 0);
    }
    fn reflow(&self, ui: &AppWindow, width: f32, height: f32) {
        if !width.is_finite() || width <= 0. || !height.is_finite() || height <= 0. {
            return;
        }
        let Ok(mut view) = self.view.try_lock() else {
            REFLOW_PENDING.store(true, Ordering::Release);
            return;
        };
        REFLOW_PENDING.store(false, Ordering::Release);
        if view.section != 6 {
            return;
        }
        let mut width_changed = false;
        let mut viewport_changed = false;
        if let Some(reader) = &mut view.reader {
            width_changed = (reader.viewport_width - width).abs() > f32::EPSILON;
            viewport_changed =
                width_changed || (reader.viewport_height - height).abs() > f32::EPSILON;
            reader.viewport_width = width;
            reader.viewport_height = height;
        }
        drop(view);
        if width_changed {
            // Row positions include fixed-pixel gaps normalized by column
            // width. Reproject settled geometry without replacing tile handles.
            self.update_reader_geometry(ui);
            self.publish_reader_controls(ui);
        }
        if viewport_changed {
            self.restore_position(ui);
        }
        let index = { self.view().reader.as_ref().map(|r| r.anchor.page_index) };
        if let Some(index) = index {
            self.request_images(ui, index);
        }
    }
    /// A new press on the artwork means the user took over again.
    fn reader_pressed(&self) {
        if let Some(reader) = self.view().reader.as_mut() {
            reader.chapter_navigation = None;
        }
    }
    fn position(self: &Arc<Self>, ui: &AppWindow, offset: f32, width: f32, viewport: f32) {
        self.position_internal(ui, offset, width, viewport, PositionOrigin::User);
    }
    fn position_internal(
        self: &Arc<Self>,
        ui: &AppWindow,
        offset: f32,
        width: f32,
        viewport: f32,
        origin: PositionOrigin,
    ) {
        if width <= 0.0 || !offset.is_finite() || !width.is_finite() {
            return;
        }
        if REFLOW_PENDING.load(Ordering::Acquire) {
            self.reflow(ui, ui.get_reader_width(), ui.get_reader_viewport_height());
        }
        let Ok(mut view) = self.view.try_lock() else {
            // Another thread (the sync persistence barrier) owns the view. Do
            // not lose this frame, which may be the last one of a fling:
            // replay it on the UI thread unless a newer frame lands first.
            let frame = POSITION_FRAME.load(Ordering::Acquire);
            let (app, weak) = (self.clone(), ui.as_weak());
            let _ = slint::invoke_from_event_loop(move || {
                if POSITION_FRAME.load(Ordering::Acquire) == frame
                    && let Some(ui) = weak.upgrade()
                {
                    app.position_internal(&ui, offset, width, viewport, origin);
                }
            });
            return;
        };
        POSITION_FRAME.fetch_add(1, Ordering::AcqRel);
        if view.section != 6 {
            return;
        }
        let Some(reader) = &mut view.reader else {
            return;
        };
        if origin == PositionOrigin::OverviewSettlement {
            reader.completion_eligible = false;
        }
        if reader.mode != ReadingMode::Webtoon || reader.mode_switching {
            return;
        }
        // A changed layout restores the logical anchor before interpreting pixels.
        if reader.viewport_width > 0. && (reader.viewport_width - width).abs() > 0.5 {
            return;
        }
        reader.viewport_width = width;
        reader.viewport_height = viewport;
        if origin == PositionOrigin::Restoration && reader.chapter_navigation.is_some() {
            return;
        }

        let rows = ui.get_pages();
        let requested_offset = offset;
        let current = (reader.page_position(reader.anchor.page_index)
            + reader.ratios[reader.anchor.page_index] * reader.anchor.offset() as f32)
            * width;
        if origin == PositionOrigin::User {
            if (offset - current).abs() > 0.5 {
                reader.continuity_backwards = offset < current;
                reader.retain_window_direction(offset > current);
                // A pending explicit chapter jump survives scroll frames (a
                // running fling keeps delivering them); a new press cancels it.
            }
            reader.observe_reverse_scroll(offset, width, |index| {
                rows.row_data(index)
                    .is_some_and(|row| row.loaded || !row.error.is_empty())
            });
        }
        let mut offset = reader.loaded_scroll_offset(offset, width, viewport, |index| {
            // A terminal failure remains skippable; only in-flight images block.
            rows.row_data(index)
                .is_some_and(|row| row.loaded || !row.error.is_empty())
        });
        if origin == PositionOrigin::User {
            offset = reader.decoded_scroll_offset(offset, width, viewport);
        }
        if origin == PositionOrigin::User && (offset - current).abs() > 0.5 {
            // Restoring scroll-y can emit this same callback. Only an admitted
            // new source position starts reading again after neutral Pages.
            reader.completion_eligible = true;
        }
        // Keep Flickable itself at the admitted position, not just the durable
        // anchor; otherwise loading would reveal content above a blank scroll.
        if (offset - requested_offset).abs() > 0.5 {
            ui.set_scroll_y(-offset);
        }
        let mut remaining = offset / width;
        let mut index = 0;
        while index + 1 < reader.pages.len()
            && remaining >= reader.ratios[index] + reader.gap_after(index) / width
        {
            remaining -= reader.ratios[index] + reader.gap_after(index) / width;
            index += 1;
        }
        if matches!(
            origin,
            PositionOrigin::ZoomSettlement | PositionOrigin::OverviewSettlement
        ) && remaining > reader.ratios[index]
        {
            // ResumeAnchor cannot encode a gap. Admit its preceding real-image
            // edge and keep the actual canvas at that same source coordinate.
            remaining = reader.ratios[index];
            offset = (reader.page_position(index) + remaining) * width;
            ui.set_scroll_y(-offset);
        }
        // A viewport top inside the 96px chapter gap anchors at the preceding
        // image's end (ResumeAnchor cannot encode a gap). Remember how far into
        // the gap the canvas really is so a chapter-change rebase does not snap
        // it to the image edge and shove the content below by the whole gap.
        let into_gap = (remaining - reader.ratios[index]).max(0.);
        let fraction = (remaining / reader.ratios[index]).clamp(0.0, 1.0);
        let settlement_progress = origin != PositionOrigin::OverviewSettlement
            && (origin != PositionOrigin::ZoomSettlement
                || (reader.has_visible_pixels(reader.anchor.page_index)
                    && reader
                        .navigation_target_chapter()
                        .is_none_or(|target| target != &reader.chapter)));
        let (departing, changed_chapter) =
            if origin == PositionOrigin::OverviewSettlement || !reader.completion_eligible {
                let owner = reader.owner(index).clone();
                let changed = owner != reader.chapter;
                if changed {
                    let completed = reader.completed;
                    // Carry existing manual/visit flags between live owners; a
                    // neutral overview snapshot does not finish the chapter left.
                    let source = reader.source_for(index);
                    reader.completed = reader.continuity_completion(index, completed);
                    reader.chapter = owner;
                    reader.source = source;
                }
                (None, changed)
            } else {
                let departing = reader.activate_page(index);
                let changed = departing.is_some();
                (departing, changed)
            };
        if let Some(previous) = departing
            && settlement_progress
        {
            let _ = self.progress_checkpoint.enqueue(previous);
        }
        reader.anchor = ResumeAnchor::new(reader.page_id(index), index, f64::from(fraction))
            .unwrap_or_default();
        reader.anchor_gap = (into_gap > 0.).then(|| (reader.anchor.page_id.clone(), into_gap));
        if reader.reverse_demand.is_some() && reader.reverse_target().is_none() {
            reader.reverse_demand = None;
        }
        if origin != PositionOrigin::OverviewSettlement {
            reader.completed |= reader.chapter_finished();
        }
        // Chapter preparation reconciles the live viewport for pixel admission,
        // but only the eventual covered entry commits destination progress.
        let record = reader.completion_eligible
            && (!reader.collection || reader.has_visible_pixels(reader.anchor.page_index))
            && !matches!(
                origin,
                PositionOrigin::ZoomSettlement | PositionOrigin::OverviewSettlement
            );
        if record && reader.chapter_navigation.is_none() {
            let progress = reader.progress_record();
            view.pending = Some(progress);
        }
        drop(view);
        if changed_chapter
            && !matches!(
                origin,
                PositionOrigin::ZoomSettlement | PositionOrigin::OverviewSettlement
            )
        {
            ui.invoke_cancel_reader_zoom();
            ui.set_zoom(1.);
            ui.set_scroll_x(0.);
            // `restore_position` keeps the viewport inside the gap itself.
            self.restore_position(ui);
        }
        ui.set_current_page(index as i32);
        self.publish_reader_controls(ui);
        self.request_images(ui, index);
        self.maybe_preload_next(ui);
    }
    fn step_page(self: &Arc<Self>, ui: &AppWindow, step: i32) {
        let mut view = self.view();
        let Some(reader) = &mut view.reader else {
            return;
        };
        reader.completion_eligible = true;
        reader.reverse_demand = None;
        reader.window_demand = None;
        reader.chapter_navigation = None;
        if step != 0 {
            reader.continuity_backwards = step < 0;
        }
        let current = reader.anchor.page_index;
        let split = reader.mode != ReadingMode::Webtoon && reader.is_split(current);
        let second = reader.anchor.offset() >= 0.5;
        let (index, fraction) = if step == 0 {
            (current, reader.anchor.offset())
        } else if step > 0 && split && !second {
            (current, 0.5)
        } else if step < 0 && split && second {
            (current, 0.)
        } else {
            let i = (current as i32 + step).clamp(0, reader.pages.len() as i32 - 1) as usize;
            (
                i,
                if step < 0 && reader.mode != ReadingMode::Webtoon && reader.is_split(i) {
                    0.5
                } else {
                    0.
                },
            )
        };
        if step == 0 {
            reader.failed.remove(&index);
            reader.image_retries.remove(&index);
            reader.image_retry_due.remove(&reader.row_page_id(index));
            reader.budget_blocked.remove(&index);
        }
        let moved = step_moves(current, second, index, fraction);
        let departing = reader.activate_page(index);
        let changed_chapter = departing.is_some();
        if let Some(previous) = departing {
            let _ = self.progress_checkpoint.enqueue(previous);
        }
        reader.anchor =
            ResumeAnchor::new(reader.page_id(index), index, fraction).unwrap_or_default();
        if !reader.collection {
            reader.completed |= reader.chapter_finished()
                || reader.selected_image_finishes_chapter(reader.anchor.page_index);
        }
        // The selected image is what the OSD and gallery highlight show, so it
        // is what progress stores even if its pixels have not decoded yet.
        let progress = reader.progress_record();
        view.pending = Some(progress);
        drop(view);
        if changed_chapter {
            ui.invoke_cancel_reader_zoom();
            ui.set_zoom(1.);
            ui.set_scroll_x(0.);
            self.restore_position(ui);
        }
        ui.set_current_page(index as i32);
        if ui.get_reading_mode() != 0 {
            ui.set_scroll_x(0.);
            ui.set_scroll_y(0.);
        }
        self.restore_position(ui);
        self.publish_reader_controls(ui);
        // Stepping past either end clamps in place: nothing changed on screen,
        // so a flash or page animation would only flicker.
        if step != 0 && moved {
            ui.invoke_flash_reader_page();
            ui.invoke_animate_reader_page();
        }
        self.request_images(ui, index);
        self.maybe_preload_next(ui);
    }
    fn step_chapter(self: &Arc<Self>, ui: &AppWindow, step: i32) {
        if step != 0 {
            if let Some(reader) = self.view().reader.as_mut() {
                reader.window_demand = None;
                reader.continuity_backwards = step < 0;
            }
            self.navigate_chapter(ui, step < 0);
            return;
        }
        let chapter = {
            let view = self.view();
            if step == 0 {
                let state = self.services.domain.shared().unwrap_or_default();
                resume_chapter(&view.chapters, &state.progress).map(|c| c.id.clone())
            } else {
                view.reader
                    .as_ref()
                    .and_then(|r| view.chapters.iter().position(|c| c.id == r.chapter))
                    .and_then(|i| usize::try_from(i as i64 + i64::from(step)).ok())
                    .and_then(|i| view.chapters.get(i))
                    .map(|c| c.id.clone())
            }
        };
        if let Some(chapter) = chapter {
            if step == 0 {
                let completed = self.services.domain.shared().is_ok_and(|s| {
                    s.progress
                        .iter()
                        .any(|p| p.chapter == chapter && p.completed)
                });
                self.view().reread = completed.then(|| chapter.clone());
            }
            self.open_chapter(ui, chapter);
        }
    }
}

/// Whether a page step lands on a different page or split half.
fn step_moves(current: usize, second_half: bool, index: usize, fraction: f64) -> bool {
    index != current || (fraction >= 0.5) != second_half
}
fn mode_index(mode: ReadingMode) -> i32 {
    match mode {
        ReadingMode::Webtoon => 0,
        ReadingMode::LeftToRight => 1,
        ReadingMode::RightToLeft => 2,
        ReadingMode::Vertical => 3,
    }
}

/// The detail title menu's summary line and its download counts.
fn publish_title_menu(
    view: &View,
    snapshot: &reader_domain::ReaderState,
    series: &reader_domain::SeriesId,
    ui: &AppWindow,
) {
    let chapters: Vec<&Chapter> = snapshot
        .chapters
        .iter()
        .filter(|c| &c.id.series == series)
        .collect();
    let unread = chapters
        .iter()
        .filter(|c| {
            !snapshot
                .progress
                .iter()
                .any(|p| p.chapter == c.id && p.completed)
        })
        .count();
    let downloaded = chapters
        .iter()
        .filter(|c| view.download_states.get(&c.id) == Some(&reader_downloads::JobStatus::Complete))
        .count();
    let bytes: u64 = view
        .downloads
        .jobs
        .iter()
        .filter(|j| {
            &j.chapter.series == series && j.status == reader_downloads::JobStatus::Complete
        })
        .map(|j| j.downloaded_bytes())
        .sum();
    let mut parts = Vec::new();
    if let Some(entry) = snapshot
        .library
        .iter()
        .find(|entry| &entry.series == series)
    {
        // The open detail title, or (from Library) the stored series.
        let status = view
            .series
            .as_ref()
            .filter(|s| &s.id == series)
            .or_else(|| snapshot.series.iter().find(|s| &s.id == series))
            .map(|s| s.publication_status)
            .unwrap_or_default();
        parts.push(text::tr(
            reader_domain::library_bucket(entry, &snapshot.chapters, &snapshot.progress, status)
                .label(),
        ));
    }
    parts.push(format!("{unread} {}", text::tr("unread")));
    parts.push(format!("{downloaded} {}", text::tr("downloaded")));
    if bytes > 0 {
        parts.push(text::file_size(bytes as usize));
    }
    ui.set_detail_menu_summary(parts.join(" · ").into());
    let count = |pick| {
        chapter_batch::to_download(snapshot, series, None, pick, &view.download_states).len() as i32
    };
    ui.set_detail_unread_to_download(count(chapter_batch::Pick::Unread));
    ui.set_detail_all_to_download(count(chapter_batch::Pick::All));
}

/// The title's layout choice (0 default, 1 reader, 2 gallery) for the title
/// menu's Layout page and the entry menu.
fn publish_presentation_choice(ui: &AppWindow, key: &str) {
    let settings = serde_json::from_str::<reader_domain::SeriesId>(key)
        .map_err(error)
        .and_then(|id| crate::content_presentation::Settings::load(&id));
    match settings {
        Ok(settings) => ui.set_entry_menu_presentation(match settings.user {
            crate::content_presentation::UserPreference::Default => 0,
            crate::content_presentation::UserPreference::Reader => 1,
            crate::content_presentation::UserPreference::Gallery => 2,
        }),
        Err(error) => {
            ui.set_entry_menu_presentation(0);
            ui.set_status(error.into());
        }
    }
}

/// Names compare case-insensitively after trimming, like the visible label.
fn category_exists(categories: &[reader_domain::Category], name: &str) -> bool {
    let wanted = name.trim().to_lowercase();
    categories
        .iter()
        .any(|category| category.name.trim().to_lowercase() == wanted)
}

#[cfg(test)]
mod tests;
