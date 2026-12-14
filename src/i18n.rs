//! Interface language (Settings → Display → Language).
//!
//! The interface strings are Slint's: user-facing literals in the `.slint`
//! files are wrapped in `@tr("…")`, and `crates/ui/build-support.rs` bundles
//! the gettext catalogs under `crates/ui/translations/<code>/` into the window
//! and every compiled page library. Switching language is a single Slint call:
//! it selects the catalog whose folder name is the language code and marks
//! every translation dirty, so all `@tr` bindings re-evaluate in place.
//! Rust-built text (`nova_reader_ui::backend_text`) follows the same choice;
//! model text formatted before a switch updates the next time its page
//! refreshes.
//!
//! English is the source language: `"en"` restores the built-in strings and is
//! the fallback whenever a catalog (or a single string) is missing.
use nova_reader_ui::backend_text::{self, Language};
use std::cell::RefCell;

/// State of the bundled catalogs, so `apply_language` can run on every
/// appearance apply (startup, edits, profile switches, sync) without
/// re-selecting the same language or re-reporting a build that has none.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
enum Catalogs {
    /// Nothing selected yet.
    #[default]
    Unset,
    /// A language is in place (Slint's selected catalog).
    Selected(&'static str),
    /// `select_bundled_translation` failed: this build has no catalogs, so
    /// stop trying (and logging) on this thread.
    Unavailable,
}

impl Catalogs {
    fn needs_select(self, code: &str) -> bool {
        match self {
            Catalogs::Unset => true,
            Catalogs::Selected(selected) => selected != code,
            Catalogs::Unavailable => false,
        }
    }
}

thread_local! {
    /// Thread-local, like Slint's own translation context: a window built on a
    /// fresh UI thread (an Android activity restart) starts from `Unset`.
    static CATALOGS: RefCell<Catalogs> = const { RefCell::new(Catalogs::Unset) };
}

/// Point Slint's catalogs and the backend text at `language`. Call on the UI
/// thread after a window exists.
pub(crate) fn apply_language(language: Language) {
    let code = language.code();
    if !CATALOGS.with(|state| state.borrow().needs_select(code)) {
        return;
    }
    let mut failure = None;
    CATALOGS.with(|state| match slint::select_bundled_translation(code) {
        Ok(()) => {
            *state.borrow_mut() = Catalogs::Selected(code);
            backend_text::set_language(language);
        }
        Err(err) => {
            *state.borrow_mut() = Catalogs::Unavailable;
            backend_text::set_language(Language::English);
            failure = Some(err);
        }
    });
    if let Some(err) = failure {
        eprintln!(
            "Nova Reader: UI translations are not bundled in this build ({err}); \
             the interface stays in English."
        );
    }
}
