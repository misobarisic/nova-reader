//! Update checks and the in-app updater, shared with Nova through nova-kit's
//! `nova-update` (GitHub check, the per-device file, verified download,
//! Android installer / Windows swap / AppImage replace, leftover cleanup).
//! This module is Reader's side: the [`Product`] description and the `Host`
//! that maps the flow onto About and the update dialog, the device-local
//! `reader:updates:v1` key and Reader's texts.
use crate::AppWindow;

#[cfg(feature = "update-check")]
mod imp {
    use crate::AppWindow;
    use nova_reader_ui::backend_text as text;
    use nova_update::Product;
    use nova_update::flow::{Host, Text, Updater};
    use slint::ComponentHandle;

    /// Device-local and never synced or profile-scoped: whether to check and
    /// what to skip is a per-device choice.
    const KEY: &str = "reader:updates:v1";

    /// Nova Reader as the updater sees it. Release files are named by
    /// `.github/scripts/package-{android.py,windows.sh,linux.sh}`.
    pub fn product() -> Product {
        Product {
            name: "Nova Reader",
            repo: "misobarisic/nova-reader",
            asset_prefix: "Nova-Reader",
            version: env!("CARGO_PKG_VERSION"),
            // Debug builds are development builds: no automatic checks.
            release_build: !cfg!(debug_assertions),
            temp_prefix: ".nova-reader-update-",
            windows_exe: "nova-reader.exe",
            windows_required: &["nova-reader.exe"],
            android_installer: "dev.misob.nova.reader.ReaderUpdateInstaller",
        }
    }

    struct ReaderHost {
        ui: slint::Weak<AppWindow>,
    }

    impl ReaderHost {
        fn with(&self, f: impl FnOnce(&AppWindow)) {
            if let Some(ui) = self.ui.upgrade() {
                f(&ui);
            }
        }
    }

    impl Host for ReaderHost {
        fn load(&self) -> Option<String> {
            nova_storage::get_str(KEY)
        }

        fn store(&self, json: &str) {
            nova_storage::set_str(KEY, json);
        }

        fn foreground(&self) -> bool {
            crate::metadata_refresh::foreground()
        }

        /// Never interrupt reading (section 6) with an unprompted dialog.
        fn busy(&self) -> bool {
            self.ui.upgrade().is_none_or(|ui| ui.get_section() == 6)
        }

        fn set_available(&self, available: bool, latest: &str) {
            self.with(|ui| {
                ui.set_update_available(available);
                ui.set_update_latest_version(latest.into());
            });
        }

        fn set_status(&self, status: i32) {
            self.with(|ui| ui.set_update_status(status));
        }

        fn set_automatic(&self, enabled: bool) {
            self.with(|ui| ui.set_update_automatic(enabled));
        }

        fn set_beta(&self, enabled: bool) {
            self.with(|ui| ui.set_update_beta(enabled));
        }

        /// Reader has no floating notice: About shows the newer version and
        /// "View release".
        fn set_notice_visible(&self, _visible: bool) {}

        fn set_dialog_visible(&self, visible: bool) {
            self.with(|ui| ui.set_update_dialog_visible(visible));
        }

        fn set_dialog(&self, phase: i32, message: &str) {
            self.with(|ui| {
                ui.set_update_dialog_phase(phase);
                ui.set_update_dialog_message(message.into());
            });
        }

        fn set_dialog_notes(&self, notes: &str) {
            self.with(|ui| ui.set_update_dialog_notes(notes.into()));
        }

        fn set_progress(&self, fraction: f32) {
            self.with(|ui| ui.set_update_progress(fraction));
        }

        fn text(&self, message: Text) -> String {
            text::tr(match message {
                Text::NoFile => "This release has no file for Nova Reader's in-app updater.",
                Text::CantUpdateHere => "Nova Reader can't update itself here.",
                Text::CantUpdateReleaseOpened => {
                    "Nova Reader can't update itself here. The release page was opened."
                }
                Text::NotWritable => {
                    "The folder can't be written to, so Nova Reader can't update itself here."
                }
                Text::NoSpaceDisk => "Not enough free disk space for the update.",
                Text::NoSpaceStorage => "Not enough free storage for the update.",
                Text::DownloadFailed => "The update could not be downloaded.",
                Text::DownloadFailedRetry => {
                    "The update could not be downloaded. Check your connection and try again."
                }
                Text::VerifyFailed => "The download did not match the release. Try again.",
                Text::AllowInstall => {
                    "Allow Nova Reader to install apps in Android settings, then come back."
                }
                Text::InstallerReady => {
                    "Android's installer is ready. Confirm there to finish updating."
                }
                Text::InstallerFailed => "Could not start Android's installer.",
                Text::Restarting => "Restarting Nova Reader to finish the update…",
                Text::StartFailed => "Could not start the update. Try again.",
                Text::Updated => "Nova Reader was updated. Restart to use the new version.",
            })
        }

        fn progress_text(&self, done: u64, total: u64) -> String {
            text::update_download_progress(done, total)
        }

        fn open_url(&self, url: &str) {
            if let Err(error) = crate::browser::open_browser(url) {
                tracing::warn!("could not open release: {error}");
            }
        }

        fn quit(&self) {
            let _ = slint::quit_event_loop();
        }
    }

    pub fn install(ui: &AppWindow) -> Option<slint::Timer> {
        let updater = Updater::new(product(), ReaderHost { ui: ui.as_weak() });
        ui.set_update_in_app(updater.in_app());
        ui.set_about_update_checks_enabled(true);
        ui.set_update_is_development(!product().release_build);
        let u = updater.clone();
        ui.on_check_update(move || u.check(true));
        let u = updater.clone();
        ui.on_update_automatic_changed(move |enabled| u.set_automatic(enabled));
        let u = updater.clone();
        ui.on_update_beta_changed(move |enabled| u.set_beta(enabled));
        let u = updater.clone();
        ui.on_update_release_requested(move || u.release_requested());
        let u = updater.clone();
        ui.on_update_dialog_action(move |index| u.dialog_action(index));
        let timer = slint::Timer::default();
        // Fast enough for download progress; checks and notices run once a
        // second inside `tick`.
        timer.start(
            slint::TimerMode::Repeated,
            std::time::Duration::from_millis(200),
            move || updater.tick(),
        );
        Some(timer)
    }

    /// Windows: a start as the update's swap helper (`nova-reader.exe
    /// --apply-update …`) applies the update and exits before any UI exists.
    #[cfg(windows)]
    pub fn helper_main() -> Option<i32> {
        nova_update::swap::helper_main(&product())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn reader_downloads_only_its_own_release_files() {
            let product = product();
            assert_eq!(
                product.download_prefix(),
                "https://github.com/misobarisic/nova-reader/releases/download/"
            );
            assert!(nova_update::assets::apk_newer_than(
                &product,
                "Nova-Reader-Android-universal-999.0.0.apk",
                "0.0.1"
            ));
            assert!(!nova_update::assets::apk_newer_than(
                &product,
                "Nova-Android-universal-999.0.0.apk",
                "0.0.1"
            ));
        }
    }
}

#[cfg(all(feature = "update-check", windows))]
pub use imp::helper_main;
#[cfg(all(feature = "update-check", target_os = "linux"))]
pub use nova_update::appimage::wait_for_previous_instance;

/// Wires About's update controls and the update dialog; keep the returned
/// timer alive for the window's lifetime.
#[cfg(feature = "update-check")]
pub fn install(ui: &AppWindow) -> Option<slint::Timer> {
    imp::install(ui)
}

/// Built without `update-check` (distribution packages): About says so.
#[cfg(not(feature = "update-check"))]
pub fn install(ui: &AppWindow) -> Option<slint::Timer> {
    ui.set_about_update_checks_enabled(false);
    None
}
