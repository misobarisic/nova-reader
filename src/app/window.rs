//! Creating the window, connecting its callbacks and running the event loop.
use super::*;

pub fn run(services: Services) -> Result<()> {
    crate::startup_trace::mark("app::run");
    let ui = {
        let _t = crate::startup_trace::section("create_window");
        AppWindow::new().map_err(error)?
    };
    let licenses = crate::startup_trace::section("licenses");
    ui.set_app_version(env!("CARGO_PKG_VERSION").into());
    ui.set_touch_menus(cfg!(target_os = "android"));
    crate::about::prepare_license_text(&ui);
    ui.set_license_sources(ModelRc::new(VecModel::from(
        crate::about::open_source_license_sources(),
    )));
    drop(licenses);
    // Nova's About source-link guard and platform browser dispatch.
    ui.on_license_source_requested(move |url| {
        if !url.starts_with("https://") {
            tracing::warn!("refusing non-HTTPS license source URL");
            return;
        }
        if let Err(error) = crate::browser::open_browser(&url) {
            tracing::warn!("could not open license source page {url}: {error}");
        }
    });
    let settings_section = crate::startup_trace::section("settings_restore");
    crate::appearance::init(&ui)?;
    crate::capture_settings::init(&ui)?;
    crate::download_cleanup::init(&ui, services.domain.clone());
    crate::image_storage::init(&ui)?;
    crate::source_compression::init(&ui, services.clone());
    crate::reading_preferences::init(&ui)?;
    if let Err(error) = crate::reader_settings::init() {
        ui.set_status(
            format!(
                "{}: {error}",
                text::tr("Could not read reader settings; using defaults")
            )
            .into(),
        );
    }
    drop(settings_section);
    let controller_section = crate::startup_trace::section("controller_setup");
    let (sender, receiver) = mpsc::channel();
    let artwork = crate::artwork::ArtworkLoader::new(
        services.clone(),
        ui.as_weak(),
        crate::paths::cache_dir()?.join("posters"),
    );
    let app = Arc::new(Controller {
        progress_checkpoint: crate::progress_checkpoint::ProgressWriter::new_with_cleanup(
            services.domain.clone(),
            services.downloads.clone(),
        )
        .map_err(error)?,
        services,
        artwork,
        chapter_cache: Arc::new(crate::chapter_cache::ChapterCache::new(
            crate::paths::chapter_cache_dir()?,
        )),
        capture_originals: Mutex::default(),
        thumbnail_service: OnceLock::new(),
        image_worker_live: AtomicBool::new(true),
        view: Mutex::new(View {
            source_browser: crate::source_browser::SourceBrowser::load(),
            library_navigation: library_navigation::State::load(),
            ..View::default()
        }),
        generation: AtomicU64::new(0),
        cancel: Mutex::new(CancelToken::default()),
        images: sender,
        download_serial: Mutex::new(()),
        active_image: Mutex::new(None),
        continuation_work: Default::default(),
        metadata_refresh: Arc::default(),
    });
    let limits_app = Arc::downgrade(&app);
    crate::image_limits_ui::init(&ui, move || {
        if let Some(app) = limits_app.upgrade() {
            app.artwork.apply_image_limits();
        }
    });
    let _ = LIFECYCLE.set(Arc::downgrade(&app));
    let barrier = Arc::downgrade(&app);
    nova_sync::set_persistence_barrier(Arc::new(move || {
        if let Some(app) = barrier.upgrade() {
            app.checkpoint_progress();
            app.progress_checkpoint
                .flush(None)
                .map_err(anyhow::Error::msg)?;
        }
        Ok(())
    }));
    let remote = Arc::downgrade(&app);
    let reapply = Arc::downgrade(&app);
    crate::sync_settings::install_reapply(move |ui| {
        if let Some(app) = reapply.upgrade() {
            app.reload_synced_reader_mode();
            app.apply_reader_preferences(ui);
        }
    });
    drop(controller_section);
    let sync = {
        let _t = crate::startup_trace::section("sync_settings_init");
        crate::sync_ui::SyncController::initialize(app.services.clone(), &ui, move |ui| {
            if let Some(app) = remote.upgrade() {
                app.refresh_synced(ui);
            }
        })?
    };
    let wiring_section = crate::startup_trace::section("ui_callback_wiring");
    let weak = ui.as_weak();
    app.chapter_cache.on_gc(Arc::new(move || {
        let _ = weak.on_ui(|ui| {
            ui.global::<crate::ImageStorageSettings>()
                .invoke_chapter_cache_refresh();
            ui.global::<crate::ImageStorageSettings>()
                .invoke_thumbnail_cache_refresh()
        });
    }));
    wire_reader_context(&app, &ui);
    timeline_page::wire(&app, &ui);
    library_view::wire(&app, &ui);
    library_selection::wire(&app, &ui);
    library_pick::wire(&app, &ui);
    browse_page::wire(&app, &ui);
    profile_actions::wire(&app, &ui);
    backup_actions::wire(&app, &ui);
    reader_controls::wire(&app, &ui);
    reader_open::wire(&app, &ui);
    let _overview_timer = page_overview::wire(&app, &ui);
    thumbnail_cache_settings::wire(&app, &ui);
    {
        let app = app.clone();
        let weak = ui.as_weak();
        ui.on_retry_continuation(move || {
            if let Some(ui) = weak.upgrade() {
                app.retry_continuation(&ui);
            }
        });
    }
    let worker = Arc::downgrade(&app);
    let weak = ui.as_weak();
    std::thread::spawn(move || Controller::image_worker(worker, receiver, weak));
    callbacks::wire(&app, &ui);
    // About's update controls and the update dialog (nova-update). The
    // timer lives as long as the window.
    let _updates_timer = crate::updates::install(&ui);
    crate::diagnostics::watch_connectivity(ui.as_weak());
    {
        let app = app.clone();
        // Library Back on Android yields to the system, which finishes the
        // Activity; its Stop then waits for this save (`flush_lifecycle`).
        ui.on_flush_progress(move || app.flush_detached());
    }
    downloads::wire(&app, &ui);
    crate::logs::install(&ui);
    let _periodic_timer = start_periodic_work(&app, &ui, &sync);
    let initial = Arc::downgrade(&app);
    let initial_ui = ui.as_weak();
    slint::Timer::single_shot(std::time::Duration::from_secs(1), move || {
        if let (Some(app), Some(ui)) = (initial.upgrade(), initial_ui.upgrade()) {
            app.refresh_metadata(&ui);
        }
    });
    let close = app.clone();
    ui.window().on_close_requested(move || {
        close.metadata_refresh.pause();
        close.flush();
        slint::CloseRequestResponse::HideWindow
    });
    drop(wiring_section);
    {
        let _t = crate::startup_trace::section("initial_render");
        app.render(&ui);
        app.refresh_download_states(&ui);
        if app.profile_selection_required(&ui) {
            app.navigate(&ui, 24);
        }
    }
    start_services_after_first_frame(&app, &ui, &sync);
    crate::startup_trace::mark("event_loop_entered");
    let result = ui.run().map_err(error);
    app.metadata_refresh.pause();
    app.image_worker_live.store(false, Ordering::Release);
    app.invalidate();
    crate::reader_export::shutdown();
    app.flush();
    sync.shutdown();
    nova_sync::set_persistence_barrier(Arc::new(|| Ok(())));
    app.invalidate();
    result
}

/// Progress checkpoints, sync and download states, and the metadata refresh.
/// Runs for as long as the returned timer lives.
fn start_periodic_work(
    app: &Arc<Controller>,
    ui: &AppWindow,
    sync: &Arc<crate::sync_ui::SyncController>,
) -> slint::Timer {
    let timer = slint::Timer::default();
    let checkpoint = app.clone();
    let refresh_ui = ui.as_weak();
    let mut inventory_check = std::time::Instant::now();
    let sync_timer = sync.clone();
    timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_millis(600),
        move || {
            checkpoint.checkpoint_progress();
            if let Some(ui) = refresh_ui.upgrade() {
                sync_timer.tick(&ui);
                let download_surface = matches!(checkpoint.view().section, 5 | 7);
                if download_surface {
                    checkpoint.refresh_download_states(&ui);
                }
            }
            if let Some(ui) = refresh_ui.upgrade()
                && !checkpoint.metadata_refresh_allowed(&ui)
            {
                checkpoint.metadata_refresh.pause();
            }
            if inventory_check.elapsed() >= std::time::Duration::from_secs(60) {
                inventory_check = std::time::Instant::now();
                if let Some(ui) = refresh_ui.upgrade() {
                    checkpoint.refresh_metadata(&ui);
                }
            }
        },
    );
    timer
}

/// Nothing here is needed to draw the first page, so it waits for the
/// first frame: resuming the download queue (which may start Android's
/// foreground service) and the sync endpoint (whose attach makes Android's
/// JobScheduler call).
fn start_services_after_first_frame(
    app: &Arc<Controller>,
    ui: &AppWindow,
    sync: &Arc<crate::sync_ui::SyncController>,
) {
    let deferred_services: Box<dyn FnOnce()> = {
        let startup = app.clone();
        let startup_ui = ui.as_weak();
        let sync = sync.clone();
        Box::new(move || {
            let _t = crate::startup_trace::section("deferred_services");
            sync.start_if_enabled();
            // Recovery already reset interrupted jobs; resume the queue from the
            // manifests without hashing stored pages (workers verify as they go).
            crate::profiles::spawn(move || {
                let queued = startup.services.downloads.snapshot().map(|jobs| {
                    jobs.into_iter()
                        .filter(|job| job.status == reader_downloads::JobStatus::Queued)
                        .map(|job| job.chapter)
                        .collect::<Vec<_>>()
                });
                if let Ok(queued) = queued {
                    let _ = startup_ui.on_ui(move |ui| {
                        startup.download_many(&ui, queued);
                        startup.refresh_download_states(&ui);
                    });
                }
            });
        })
    };
    let after_first_frame = std::rc::Rc::new(std::cell::Cell::new(Some(deferred_services)));
    let first_frame_job = after_first_frame.clone();
    let notifier = ui.window().set_rendering_notifier(move |state, _| {
        if matches!(state, slint::RenderingState::AfterRendering) {
            #[cfg(target_os = "android")]
            crate::frame_rate::rendered();
            crate::startup_trace::mark("first_frame_rendered");
            if let Some(job) = first_frame_job.take() {
                // Leave the rendering notifier before starting workers or
                // touching models: the graphics context still belongs to Slint.
                slint::Timer::single_shot(std::time::Duration::ZERO, job);
            }
        }
    });
    // Renderers without notifier support (the software renderer) start the
    // services as soon as the event loop runs, and a window that is not drawn
    // within a few seconds (hidden or backgrounded at launch) does not hold
    // them back indefinitely.
    let fallback_delay = if notifier.is_ok() {
        std::time::Duration::from_secs(3)
    } else {
        std::time::Duration::ZERO
    };
    slint::Timer::single_shot(fallback_delay, move || {
        if let Some(job) = after_first_frame.take() {
            job();
        }
    });
}
