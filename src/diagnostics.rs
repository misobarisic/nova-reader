//! What Nova Reader tells Kit's `nova-diagnostics` about itself, and where its
//! answers go in the window. Tracing, the saved log, the startup timeline, the
//! last-exit record and the connectivity probe themselves live in Kit.
use crate::AppWindow;
use nova_diagnostics::last_exit::{Entry, Text};
use nova_diagnostics::{Product, connectivity, last_exit};
use nova_reader_ui::backend_text as text;

/// File names, tags and the data folder are what existing installs already
/// have on disk and in `adb logcat` instructions: do not change them.
pub(crate) const PRODUCT: Product = Product {
    name: "Nova Reader",
    version: env!("CARGO_PKG_VERSION"),
    log_name: "nova-reader",
    thread_prefix: "reader",
    logcat_tag: c"NovaReader",
    startup_tag: c"ReaderStartup",
    startup_env: "NOVA_READER_STARTUP_TRACE",
    data_dir,
};

fn data_dir() -> std::path::PathBuf {
    crate::paths::data_dir().unwrap_or_else(|_| std::env::temp_dir().join("nova-reader"))
}

pub(crate) fn init() {
    nova_diagnostics::init(&PRODUCT);
}

/// Fill About's "why it last closed", or clear it once that is no longer
/// recent. Android only keeps the reasons; elsewhere there is never an entry.
pub(crate) fn publish_last_exit(app: &AppWindow) {
    let (title, detail) = last_exit::entry(exit_text)
        .map_or_else(Default::default, |Entry { title, detail }| (title, detail));
    app.set_last_exit_title(title.into());
    app.set_last_exit_detail(detail.into());
}

fn exit_text(sentence: Text) -> String {
    match sentence {
        Text::Crashed => text::tr("Nova Reader crashed"),
        Text::NotResponding => text::tr("Nova Reader stopped responding"),
        Text::LowMemory => text::tr("The device ran low on memory"),
        Text::Killed => text::tr("Android closed Nova Reader"),
        Text::Unknown => text::tr("Nova Reader closed unexpectedly"),
        Text::Ago(seconds) => crate::sync_ui::ago_elapsed(seconds),
    }
}

/// Show the offline pill (`AppWindow.offline`) while there is no network route.
pub(crate) fn watch_connectivity(app: slint::Weak<AppWindow>) {
    connectivity::start(move |offline| {
        let app = app.clone();
        slint::invoke_from_event_loop(move || {
            if let Some(app) = app.upgrade() {
                app.set_offline(offline);
            }
        })
        .is_ok()
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Existing installs keep their log, and the documented `adb logcat` and
    /// environment names keep working.
    #[test]
    fn product_names_match_existing_installs() {
        assert_eq!(PRODUCT.name, "Nova Reader");
        assert_eq!(PRODUCT.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(PRODUCT.log_name, "nova-reader");
        assert_eq!(PRODUCT.thread_prefix, "reader");
        assert_eq!(PRODUCT.logcat_tag, c"NovaReader");
        assert_eq!(PRODUCT.startup_tag, c"ReaderStartup");
        assert_eq!(PRODUCT.startup_env, "NOVA_READER_STARTUP_TRACE");
        if let Ok(dir) = crate::paths::data_dir() {
            assert_eq!((PRODUCT.data_dir)(), dir);
        }
    }

    /// A sentence missing from the translation table stays English.
    #[test]
    fn every_exit_sentence_names_the_app() {
        for sentence in [
            Text::Crashed,
            Text::NotResponding,
            Text::Killed,
            Text::Unknown,
        ] {
            assert!(exit_text(sentence).contains("Nova Reader"), "{sentence:?}");
        }
        assert_eq!(exit_text(Text::Ago(5)), crate::sync_ui::ago_elapsed(5));
    }
}
