//! Reader preferences use Nova's existing fallible KV transactions. They are
//! application-local metadata, separate from portable library backups.
use crate::{AppWindow, preference_saver::Saver};
use nova_reader_ui::backend_text as text;
use reader_domain::SeriesId;
use slint::ComponentHandle;
use std::{cell::Cell, rc::Rc};

const ADULT_KEY: &str = "reader:show-adult";
const ORDER_PREFIX: &str = "reader:chapter-order:";

static SAVER: Saver<bool> = Saver::new();

fn read_bool(key: &str, default: bool) -> Result<bool, String> {
    if let Some(unsaved) = SAVER.pending(key) {
        return Ok(unsaved);
    }
    match reader_domain::profile::kv::try_get_str(key).map_err(|error| error.to_string())? {
        Some(raw) => serde_json::from_str(&raw).map_err(|error| error.to_string()),
        None => Ok(default),
    }
}

fn write_bool(key: &str, value: bool) -> Result<(), String> {
    crate::sync_settings::persist_preferences(key, &!value, &value).map(|_| ())
}

fn order_key(series: &SeriesId) -> String {
    format!(
        "{ORDER_PREFIX}{}",
        serde_json::to_string(series).expect("SeriesId serializes")
    )
}

/// Invalid/unavailable settings fall back without overwriting their raw value.
pub fn show_adult() -> bool {
    read_bool(ADULT_KEY, false).unwrap_or(false)
}

pub fn set_show_adult(value: bool) -> Result<(), String> {
    write_bool(ADULT_KEY, value)
}

/// The full source-local identity avoids collisions between different sources.
pub fn chapter_descending(series: &SeriesId) -> bool {
    read_bool(&order_key(series), true).unwrap_or(true)
}

pub fn set_chapter_descending(series: &SeriesId, descending: bool) -> Result<(), String> {
    write_bool(&order_key(series), descending)
}

/// Shows the order at once and saves it in the background; `failed` runs on
/// the UI thread when storage refuses it.
pub fn save_chapter_order(
    ui: &AppWindow,
    series: &SeriesId,
    descending: bool,
    failed: impl FnOnce(&AppWindow, String) + Send + 'static,
) {
    ui.set_chapters_descending(descending);
    SAVER.save(
        ui,
        &order_key(series),
        !descending,
        descending,
        |ui, saved| {
            if let Err((error, _)) = saved {
                failed(ui, error);
            }
        },
    );
}

fn change_adult(ui: &AppWindow, saved: &Cell<bool>, next: bool) {
    show_sources(ui, saved, next);
    SAVER.save(ui, ADULT_KEY, !next, next, |ui, result| {
        let saved = SAVED.with(|saved| saved.borrow().clone());
        if let (Some(saved), Err((error, previous))) = (saved, result) {
            adult_failed(ui, &saved, &error, previous);
        }
    });
}

fn show_sources(ui: &AppWindow, saved: &Cell<bool>, adult: bool) {
    saved.set(adult);
    ui.set_show_adult(adult);
    ui.invoke_navigate(3);
}

fn adult_failed(ui: &AppWindow, saved: &Cell<bool>, error: &str, previous: bool) {
    show_sources(ui, saved, previous);
    ui.set_status(format!("{}: {error}", text::tr("Could not save source visibility")).into());
}

thread_local! {
    // Last persisted toggle value, shared by the callback and profile reloads.
    static SAVED: std::cell::RefCell<Option<Rc<Cell<bool>>>> = const { std::cell::RefCell::new(None) };
}

fn load_adult(ui: &AppWindow) -> bool {
    match read_bool(ADULT_KEY, false) {
        Ok(value) => value,
        Err(_) => {
            ui.set_status(text::tr("Could not read source visibility; using defaults.").into());
            false
        }
    }
}

/// Re-read the active profile's source visibility after a profile switch.
pub fn reload(ui: &AppWindow) {
    let adult = load_adult(ui);
    ui.set_show_adult(adult);
    SAVED.with(|saved| {
        if let Some(saved) = saved.borrow().as_ref() {
            saved.set(adult);
        }
    });
}

/// Initialize after the same storage backend used by Nova has opened.
pub fn init(ui: &AppWindow) -> Result<(), String> {
    let adult = load_adult(ui);
    ui.set_show_adult(adult);
    let saved = Rc::new(Cell::new(adult));
    SAVED.with(|cell| *cell.borrow_mut() = Some(saved.clone()));
    let weak = ui.as_weak();
    ui.on_adult_visibility_changed(move |next| {
        if let Some(ui) = weak.upgrade() {
            change_adult(&ui, &saved, next);
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_visibility_write_restores_the_toggle_and_the_sources() {
        i_slint_backend_testing::init_no_event_loop();
        let ui = AppWindow::new().unwrap();
        let saved = Cell::new(true);
        let navigations = Rc::new(Cell::new(0));
        ui.on_navigate({
            let navigations = navigations.clone();
            move |_| navigations.set(navigations.get() + 1)
        });
        show_sources(&ui, &saved, false);
        assert!(!ui.get_show_adult() && !saved.get());
        assert_eq!(navigations.get(), 1);
        adult_failed(&ui, &saved, "write failed", true);
        assert!(ui.get_show_adult() && saved.get());
        assert_eq!(navigations.get(), 2, "the list follows the toggle back");
        assert!(ui.get_status().contains("write failed"));
    }
}
