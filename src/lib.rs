//! Nova Reader's platform entry points. Reader services live in leaf crates.
pub use nova_reader_ui::*;
mod about;
mod addon_icons;
#[cfg(target_os = "android")]
pub mod android_documents;
#[cfg(target_os = "android")]
mod android_downloads;
#[cfg(target_os = "android")]
pub mod android_sync;
mod app;
pub mod appearance;
mod artwork;
pub mod backup;
mod browser;
pub mod capture_settings;
pub mod categories;
pub mod chapter_cache;
mod chapter_capture;
mod chapter_list;
mod chapter_news;
mod cli;
pub mod content_presentation;
mod decode_admission;
#[cfg(not(target_os = "android"))]
mod desktop_dialogs;
mod diagnostics;
mod download_background;
pub mod download_cleanup;
pub mod export_names;
#[cfg(target_os = "android")]
mod frame_rate;
mod i18n;
pub mod image_limits;
mod image_limits_ui;
pub mod image_storage;
mod logs;
mod metadata_refresh;
pub mod page_inventory;
pub mod page_store;
pub mod page_thumbnails;
mod paths;
mod perf;
mod preference_saver;
pub mod profiles;
mod progress_checkpoint;
#[cfg(not(target_os = "android"))]
mod reader_desktop;
mod reader_export;
pub mod reader_modes;
mod reader_navigation;
pub mod reader_settings;
mod reader_settings_ui;
pub mod reading_preferences;
pub mod services;
mod source_browser;
mod source_catalogs;
pub mod source_compression;
mod source_filters;
pub mod sync;
pub mod sync_addons;
pub mod sync_settings;
mod sync_ui;
mod timeline;
mod updates;
pub(crate) use nova_diagnostics::{last_exit, log_file};

/// Kit's cold-start timeline, for this application.
pub mod startup_trace {
    pub use nova_diagnostics::startup_trace::*;
    /// First line of each entry point; names the product for Kit's `begin`.
    pub fn begin(entry: &'static str) {
        nova_diagnostics::startup_trace::begin(&crate::diagnostics::PRODUCT, entry);
    }
}

pub fn main_entry() -> Result<(), Box<dyn std::error::Error>> {
    // The updater's swap helper is a copy of the new nova-reader.exe: it
    // applies the update and exits without ever creating a window.
    #[cfg(all(windows, feature = "update-check"))]
    if let Some(code) = updates::helper_main() {
        std::process::exit(code);
    }
    diagnostics::init();
    // The data dir is known from here on (Android set it in `android_main`).
    // last_exit reads the old log's age before the file is reopened.
    last_exit::begin();
    log_file::start();
    if cli::run()? {
        return Ok(());
    }
    // An AppImage update restart: let the old process release the database
    // before it is opened again.
    #[cfg(all(feature = "update-check", target_os = "linux"))]
    updates::wait_for_previous_instance();
    let services = {
        let _t = startup_trace::section("services_open");
        services::Services::open(&paths::data_dir()?)?
    };
    app::run(services).map_err(Into::into)
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: slint::android::AndroidApp) {
    startup_trace::begin("android_main");
    // Before anything can log or panic: logcat and the panic hook.
    diagnostics::init();
    if let Some(path) = app.internal_data_path() {
        let _ = paths::ANDROID_DATA.set(path.join("nova-reader"));
    }
    nova_android::context::initialize_foreground_context(app.vm_as_ptr(), app.activity_as_ptr());
    frame_rate::initialize(app.clone());
    slint::android::init_with_event_listener(app, |event| {
        use slint::android::android_activity::{MainEvent, PollEvent};
        match event {
            PollEvent::Main(MainEvent::LowMemory) => last_exit::low_memory(),
            PollEvent::Main(MainEvent::Resume { .. }) => {
                last_exit::in_front(true);
                metadata_refresh::set_foreground(true);
                nova_sync::set_foreground(true);
                nova_sync::notify_network_change();
            }
            PollEvent::Main(MainEvent::Pause | MainEvent::Destroy) => {
                last_exit::in_front(false);
                metadata_refresh::set_foreground(false);
                nova_sync::set_foreground(false);
                if matches!(event, PollEvent::Main(MainEvent::Pause)) {
                    app::flush_lifecycle_soon();
                } else {
                    app::flush_lifecycle();
                }
            }
            // The process can be killed after Stop/SaveState without Destroy;
            // persist the reading position and any settling swipe before then.
            PollEvent::Main(MainEvent::Stop | MainEvent::SaveState { .. }) => {
                app::flush_lifecycle();
            }
            _ => {}
        }
    })
    .expect("initialize Android UI");
    startup_trace::mark("android.backend_initialized");
    if let Err(error) = main_entry() {
        tracing::warn!("{error}");
    }
}
