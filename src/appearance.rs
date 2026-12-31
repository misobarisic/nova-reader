//! Device appearance preferences, independent of portable library metadata.
use crate::{Anim, AppWindow, Appearance, preference_saver::Saver};
use serde::{Deserialize, Serialize};
use slint::ComponentHandle;
use std::{cell::RefCell, rc::Rc};

const KEY: &str = "reader:appearance";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Preferences {
    accent_color: i32,
    background_style: i32,
    /// Nova's card style preset: 0 Rounded, 1 Soft, 2 Square. Documents
    /// saved before the presets held free `card_radius`, `button_radius` and
    /// `card_spacing` values; [`migrate_legacy`] reads those once.
    card_style: i32,
    /// Button style preset: 0 Pill, 1 Rounded, 2 Square.
    button_style: i32,
    /// Compact halves the gap between cards (8 to 4).
    compact_cards: bool,
    transparent_navbar: bool,
    animations: bool,
    transitions: bool,
    hover: bool,
    navigation_feedback: bool,
    /// Artwork and details that arrive after a page opens ease in (the
    /// kit's `Anim.content`); off shows them at once.
    fade_content: bool,
    library_list_view: bool,
    /// The library's category lane: 0 underline, 1 sliding track.
    library_category_style: i32,
    library_min_cols: i32,
    browse_min_cols: i32,
    library_sort: i32,
    /// Reverses the chosen sort's natural order (newest, A→Z or most first),
    /// so every sort keeps its existing order by default.
    library_sort_reversed: bool,
    /// Updates: 0 by day and series, 1 by day only. Retired: Updates is now
    /// always one row per chapter grouped by day; kept so stored values
    /// still load. Device-only, like the two History choices below (see
    /// `sync_settings::portable`).
    updates_grouping: i32,
    /// History: 0 session cards, 1 timeline.
    history_view: i32,
    history_shelf_hidden: bool,
    /// Image of chapter rows and shelves: 0 the series cover, 1 the
    /// chapter's first page where one is at hand. Device-only too.
    row_image: i32,
    /// Interface language: 0 English, 1 Croatian (`backend_text::Language`).
    /// Device-only (see `sync_settings::portable`) and kept by the theme reset.
    language: i32,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            accent_color: 0,
            background_style: 0,
            card_style: 0,
            button_style: 0,
            compact_cards: false,
            transparent_navbar: true,
            animations: true,
            transitions: true,
            hover: true,
            navigation_feedback: true,
            fade_content: true,
            library_list_view: false,
            library_category_style: 0,
            library_min_cols: 2,
            browse_min_cols: 3,
            library_sort: 0,
            library_sort_reversed: false,
            updates_grouping: 0,
            history_view: 0,
            history_shelf_hidden: false,
            row_image: 0,
            language: 0,
        }
    }
}

impl Preferences {
    pub(crate) fn valid(&self) -> bool {
        let mut trial = self.clone();
        serde_json::to_value(self)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .is_some_and(|fields| {
                fields.into_iter().all(|(key, value)| {
                    let value = value
                        .as_bool()
                        .map(i32::from)
                        .or_else(|| value.as_i64().and_then(|v| i32::try_from(v).ok()));
                    value.is_some_and(|value| trial.change(&key, value))
                })
            })
    }

    fn apply(&self, ui: &AppWindow) {
        let appearance = ui.global::<Appearance>();
        appearance.set_accent_color(self.accent_color.clamp(0, 7));
        appearance.set_background_style(self.background_style.clamp(0, 2));
        appearance.set_card_style(self.card_style.clamp(0, 2));
        appearance.set_button_style(self.button_style.clamp(0, 2));
        appearance.set_compact_cards(self.compact_cards);
        appearance.set_transparent_navbar(self.transparent_navbar);
        appearance.set_animations(self.animations);
        appearance.set_transitions(self.transitions);
        appearance.set_hover(self.hover);
        appearance.set_navigation_feedback(self.navigation_feedback);
        appearance.set_fade_content(self.fade_content);
        appearance.set_library_list_view(self.library_list_view);
        appearance.set_library_category_style(self.library_category_style.clamp(0, 1));
        appearance.set_library_min_cols(self.library_min_cols.clamp(2, 6));
        appearance.set_browse_min_cols(self.browse_min_cols.clamp(2, 6));
        appearance.set_library_sort(self.library_sort.clamp(0, 4));
        appearance.set_library_sort_reversed(self.library_sort_reversed);
        appearance.set_updates_grouping(self.updates_grouping.clamp(0, 1));
        appearance.set_history_view(self.history_view.clamp(0, 1));
        appearance.set_history_shelf_hidden(self.history_shelf_hidden);
        appearance.set_row_image(self.row_image.clamp(0, 1));
        let language = nova_reader_ui::backend_text::Language::from_index(self.language);
        appearance.set_language(language.index());
        crate::i18n::apply_language(language);
        let anim = ui.global::<Anim>();
        anim.set_enabled(self.animations);
        anim.set_transitions(self.transitions);
        anim.set_hover(self.hover);
        anim.set_nav_slide(self.navigation_feedback);
        anim.set_content(self.fade_content);
        nova_reader_ui::appearance::apply_theme(ui);
    }

    fn change(&mut self, key: &str, value: i32) -> bool {
        match key {
            "accent_color" if (0..8).contains(&value) => self.accent_color = value,
            "background_style" if (0..3).contains(&value) => self.background_style = value,
            "card_style" if (0..3).contains(&value) => self.card_style = value,
            "library_category_style" if (0..2).contains(&value) => {
                self.library_category_style = value
            }
            "button_style" if (0..3).contains(&value) => self.button_style = value,
            "compact_cards" if value == 0 || value == 1 => self.compact_cards = value == 1,
            "transparent_navbar" if value == 0 || value == 1 => {
                self.transparent_navbar = value == 1
            }
            "animations" if value == 0 || value == 1 => self.animations = value == 1,
            "transitions" if value == 0 || value == 1 => self.transitions = value == 1,
            "hover" if value == 0 || value == 1 => self.hover = value == 1,
            "navigation_feedback" if value == 0 || value == 1 => {
                self.navigation_feedback = value == 1
            }
            "fade_content" if value == 0 || value == 1 => self.fade_content = value == 1,
            "library_list_view" if value == 0 || value == 1 => self.library_list_view = value == 1,
            "library_min_cols" if (2..=6).contains(&value) => self.library_min_cols = value,
            "browse_min_cols" if (2..=6).contains(&value) => self.browse_min_cols = value,
            "library_sort" if (0..=4).contains(&value) => self.library_sort = value,
            "library_sort_reversed" if value == 0 || value == 1 => {
                self.library_sort_reversed = value == 1
            }
            "updates_grouping" if value == 0 || value == 1 => self.updates_grouping = value,
            "history_view" if value == 0 || value == 1 => self.history_view = value,
            "history_shelf_hidden" if value == 0 || value == 1 => {
                self.history_shelf_hidden = value == 1
            }
            "row_image" if value == 0 || value == 1 => self.row_image = value,
            "language"
                if (0..nova_reader_ui::backend_text::Language::ALL.len() as i32)
                    .contains(&value) =>
            {
                self.language = value
            }
            _ => return false,
        }
        true
    }
}

/// Rewrite a stored appearance document from before the shape presets: the
/// old free radii and card spacing become the nearest preset, once, unless the
/// document already names one. The old fields are dropped, so they stay
/// readable but are never written again (the schema denies unknown fields).
pub(crate) fn migrate_legacy(mut value: serde_json::Value) -> serde_json::Value {
    let Some(document) = value.as_object_mut() else {
        return value;
    };
    let mut legacy = |key: &str| {
        document
            .remove(key)
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok())
    };
    let card_radius = legacy("card_radius");
    let button_radius = legacy("button_radius");
    let card_spacing = legacy("card_spacing");
    if let Some(radius) = card_radius {
        document
            .entry("card_style")
            .or_insert_with(|| nova_reader_ui::appearance::legacy_card_style(radius).into());
    }
    if let Some(radius) = button_radius {
        document
            .entry("button_style")
            .or_insert_with(|| nova_reader_ui::appearance::legacy_button_style(radius).into());
    }
    if let Some(spacing) = card_spacing {
        document
            .entry("compact_cards")
            .or_insert_with(|| (spacing <= 4).into());
    }
    value
}

static SAVER: Saver<Preferences> = Saver::new();

fn save(ui: &AppWindow, state: &RefCell<Preferences>, next: Preferences) {
    next.apply(ui);
    ui.set_status("".into());
    let previous = state.replace(next.clone());
    SAVER.save(ui, KEY, previous, next, |ui, saved| match saved {
        // Storage may have merged in values from another device.
        Ok(stored) => adopt(ui, stored),
        Err((error, previous)) => {
            adopt(ui, previous);
            ui.set_status(
                format!(
                    "{}: {error}",
                    nova_reader_ui::backend_text::tr("Could not save appearance")
                )
                .into(),
            );
        }
    });
}

fn adopt(ui: &AppWindow, stored: Preferences) {
    let state = DRAFT.with(|draft| draft.borrow().clone());
    if let Some(state) = state
        && *state.borrow() != stored
    {
        stored.apply(ui);
        state.replace(stored);
    }
}

thread_local! {
    // The UI-thread draft that the callbacks edit; a profile switch replaces its value.
    static DRAFT: RefCell<Option<Rc<RefCell<Preferences>>>> = const { RefCell::new(None) };
}

fn parse(json: &str) -> serde_json::Result<Preferences> {
    serde_json::from_str(json)
        .map(migrate_legacy)
        .and_then(serde_json::from_value)
}

fn load(ui: &AppWindow) -> Result<Preferences, String> {
    if let Some(unsaved) = SAVER.pending(KEY) {
        return Ok(unsaved);
    }
    Ok(
        match reader_domain::profile::kv::try_get_str(KEY).map_err(|e| e.to_string())? {
            Some(json) => match parse(&json) {
                Ok(prefs) => prefs,
                Err(e) => {
                    // A cosmetic preference must not prevent opening the reader.
                    // Keep the raw value until a deliberate successful user edit.
                    tracing::warn!("invalid appearance preferences: {e}");
                    ui.set_status(
                        nova_reader_ui::backend_text::tr(
                            "Could not read appearance preferences; using defaults.",
                        )
                        .into(),
                    );
                    Preferences::default()
                }
            },
            None => Preferences::default(),
        },
    )
}

/// Re-read the active profile's appearance after a profile switch.
pub fn reload(ui: &AppWindow) -> Result<(), String> {
    let prefs = load(ui)?;
    prefs.apply(ui);
    DRAFT.with(|draft| {
        if let Some(state) = draft.borrow().as_ref() {
            *state.borrow_mut() = prefs;
        }
    });
    Ok(())
}

/// Call after Services initializes Reader's storage and before showing the UI.
pub fn init(ui: &AppWindow) -> Result<(), String> {
    let prefs = load(ui)?;
    prefs.apply(ui);
    let state = Rc::new(RefCell::new(prefs));
    DRAFT.with(|draft| *draft.borrow_mut() = Some(state.clone()));
    let weak = ui.as_weak();
    let current = state.clone();
    ui.global::<Appearance>()
        .on_setting_changed(move |key, value| {
            if let Some(ui) = weak.upgrade() {
                let mut next = current.borrow().clone();
                if next.change(&key, value) {
                    save(&ui, &current, next);
                }
            }
        });
    let weak = ui.as_weak();
    ui.global::<Appearance>().on_restore_theme(move || {
        if let Some(ui) = weak.upgrade() {
            // Nova's theme reset does not reset the separate motion choices.
            let current = state.borrow();
            let next = Preferences {
                animations: current.animations,
                transitions: current.transitions,
                hover: current.hover,
                navigation_feedback: current.navigation_feedback,
                fade_content: current.fade_content,
                library_list_view: current.library_list_view,
                library_min_cols: current.library_min_cols,
                browse_min_cols: current.browse_min_cols,
                library_sort: current.library_sort,
                library_sort_reversed: current.library_sort_reversed,
                updates_grouping: current.updates_grouping,
                history_view: current.history_view,
                history_shelf_hidden: current.history_shelf_hidden,
                row_image: current.row_image,
                language: current.language,
                ..Preferences::default()
            };
            drop(current);
            save(&ui, &state, next);
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_shape_choices_read_once_as_presets() {
        let old = serde_json::json!({
            "accent_color": 2,
            "card_radius": 0,
            "button_radius": 24,
            "card_spacing": 4,
        });
        let prefs: Preferences = serde_json::from_value(migrate_legacy(old)).unwrap();
        assert_eq!(
            (prefs.card_style, prefs.button_style, prefs.compact_cards),
            (2, 0, true)
        );
        assert_eq!(prefs.accent_color, 2);
        assert!(prefs.valid());
        // The old fields are never written again.
        let saved = serde_json::to_value(&prefs).unwrap();
        assert!(saved.get("card_radius").is_none());
        // A stored preset wins over a stale legacy field.
        let both = serde_json::json!({"card_style": 1, "card_radius": 0});
        let prefs: Preferences = serde_json::from_value(migrate_legacy(both)).unwrap();
        assert_eq!(prefs.card_style, 1);
    }
}
