//! Select mode in My Library: which titles are selected, and one status,
//! category, read-state or remove change for all of them. Every change is one
//! save and one undo offer (`undo.rs`). The selection outlives category,
//! filter and search changes, so it is kept by series identity, never by grid
//! position; it ends when the Library is left or the profile changes.
use super::*;
use nova_reader_ui::{LibraryBridge, LibrarySelectCategory};
use reader_domain::{ReaderState, ReadingStatus, SeriesId, UpdateKind};

/// A category in the sheet: on none, some or all of the selected titles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    None,
    Some,
    All,
}

#[derive(Clone, Debug, PartialEq)]
struct CategoryDraft {
    id: String,
    name: String,
    before: Mark,
    now: Mark,
}

/// The selection; `View::library_selection` holds one while selecting.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Selection {
    titles: HashSet<SeriesId>,
    /// Where a Shift+click range starts: the last title picked on its own.
    anchor: Option<SeriesId>,
    categories: Vec<CategoryDraft>,
}

impl Selection {
    pub(super) fn contains(&self, title: &SeriesId) -> bool {
        self.titles.contains(title)
    }

    fn add(&mut self, title: SeriesId) {
        self.titles.insert(title.clone());
        self.anchor = Some(title);
    }

    fn toggle(&mut self, title: SeriesId) {
        if self.titles.remove(&title) {
            self.anchor = Some(title);
        } else {
            self.add(title);
        }
    }

    /// Add everything between the last picked title and `title`, as shown.
    fn extend_to(&mut self, shown: &[SeriesId], title: SeriesId) {
        let position = |title: &SeriesId| shown.iter().position(|shown| shown == title);
        let range = self
            .anchor
            .as_ref()
            .and_then(position)
            .zip(position(&title))
            .map(|(from, to)| from.min(to)..=from.max(to));
        match range {
            Some(range) => self.titles.extend(shown[range].iter().cloned()),
            None => self.add(title),
        }
    }

    /// Selected titles the current category, search or filters do not show.
    fn hidden(&self, shown: &[SeriesId]) -> usize {
        let shown: HashSet<&SeriesId> = shown.iter().collect();
        self.titles
            .iter()
            .filter(|title| !shown.contains(title))
            .count()
    }

    /// Drop titles that left the library.
    fn prune(&mut self, state: &ReaderState) {
        let library: HashSet<&SeriesId> = state.library.iter().map(|l| &l.series).collect();
        self.titles.retain(|title| library.contains(title));
    }

    /// Start the Categories sheet from what the selected titles have now.
    fn draft_categories(&mut self, state: &ReaderState) {
        let entries: Vec<_> = state
            .library
            .iter()
            .filter(|entry| self.titles.contains(&entry.series))
            .collect();
        self.categories = state
            .categories
            .iter()
            .map(|category| {
                let having = entries
                    .iter()
                    .filter(|entry| entry.categories.contains(&category.id))
                    .count();
                let mark = match having {
                    0 => Mark::None,
                    all if all == entries.len() => Mark::All,
                    _ => Mark::Some,
                };
                CategoryDraft {
                    id: category.id.clone(),
                    name: category.name.clone(),
                    before: mark,
                    now: mark,
                }
            })
            .collect();
    }

    fn toggle_category(&mut self, id: &str) {
        if let Some(draft) = self.categories.iter_mut().find(|draft| draft.id == id) {
            draft.now = if draft.now == Mark::All {
                Mark::None
            } else {
                Mark::All
            };
        }
    }

    /// The categories to add to (`true`) or take from every selected title.
    fn category_changes(&self) -> Vec<(String, String, bool)> {
        self.categories
            .iter()
            .filter(|draft| draft.now != draft.before)
            .map(|draft| (draft.id.clone(), draft.name.clone(), draft.now == Mark::All))
            .collect()
    }
}

/// The titles on screen, in order.
fn shown(view: &View) -> Vec<SeriesId> {
    view.rows
        .iter()
        .filter_map(|row| match row {
            Row::Series(series) => Some(series.id.clone()),
            _ => None,
        })
        .collect()
}

/// During a render: the selection ends with the Library page, and titles that
/// left the library leave it.
pub(super) fn settle(view: &mut View, state: &ReaderState) {
    if view.section != 0 {
        view.library_selection = None;
    } else if let Some(selection) = view.library_selection.as_mut() {
        selection.prune(state);
    }
}

/// Whether `title`'s card is drawn selected.
pub(super) fn is_selected(view: &View, title: &SeriesId) -> bool {
    view.library_selection
        .as_ref()
        .is_some_and(|selection| selection.contains(title))
}

/// Mirror the selection onto the page: counts, and the marks that changed on
/// the cards of the grid and of the swipe pages beside it.
pub(super) fn publish(view: &View, ui: &AppWindow) {
    let bridge = ui.global::<LibraryBridge>();
    if view.section != 0 {
        bridge.set_selecting(false);
        return;
    }
    let selection = view.library_selection.as_ref();
    let was_selecting = bridge.get_selecting();
    bridge.set_selecting(selection.is_some());
    if selection.is_none() && !was_selecting {
        return;
    }
    let shown = shown(view);
    bridge.set_selected_count(selection.map_or(0, |s| s.titles.len() as i32));
    bridge.set_selected_hidden(selection.map_or(0, |s| s.hidden(&shown) as i32));
    bridge.set_can_select_all(
        selection.is_some_and(|s| shown.iter().any(|title| !s.contains(title))),
    );
    bridge.set_selected_chapters(selection.zip(view.rendered.as_ref()).is_some_and(
        |(selection, state)| {
            state
                .chapters
                .iter()
                .any(|chapter| selection.contains(&chapter.id.series))
        },
    ));
    // Cards carry the series identity as its JSON key.
    let keys: HashSet<String> = selection
        .into_iter()
        .flat_map(|s| &s.titles)
        .filter_map(|title| serde_json::to_string(title).ok())
        .collect();
    let (previous, next) = (bridge.get_pager_prev(), bridge.get_pager_next());
    for model in [
        ui.get_items(),
        previous.cards,
        previous.deep,
        next.cards,
        next.deep,
    ] {
        for index in 0..model.row_count() {
            if let Some(mut row) = model.row_data(index)
                && row.selected != keys.contains(row.series_key.as_str())
            {
                row.selected = !row.selected;
                model.set_row_data(index, row);
            }
        }
    }
}

impl Controller {
    /// Change the selection (starting one if there is none) and show it.
    fn change_library_selection(
        &self,
        ui: &AppWindow,
        change: impl FnOnce(&mut Selection, &[SeriesId]),
    ) {
        let mut view = self.view();
        if view.section != 0 {
            return;
        }
        let shown = shown(&view);
        change(view.library_selection.get_or_insert_default(), &shown);
        publish(&view, ui);
    }

    /// The title menu's Select.
    fn start_library_selection(&self, ui: &AppWindow, key: &str) {
        if let Ok(title) = serde_json::from_str::<SeriesId>(key) {
            self.change_library_selection(ui, |selection, _| selection.add(title));
        }
    }

    /// Tap, Return or Ctrl+click on a card; Shift+click takes the range.
    fn toggle_library_selection(&self, ui: &AppWindow, index: i32, range: bool) {
        let Ok(index) = usize::try_from(index) else {
            return;
        };
        let title = match self.view().rows.get(index) {
            Some(Row::Series(series)) => series.id.clone(),
            _ => return,
        };
        self.change_library_selection(ui, |selection, shown| {
            if range {
                selection.extend_to(shown, title);
            } else {
                selection.toggle(title);
            }
        });
    }

    fn stop_library_selection(&self, ui: &AppWindow) {
        let mut view = self.view();
        view.library_selection = None;
        publish(&view, ui);
    }

    fn open_selection_categories(&self, ui: &AppWindow) {
        let Ok(snapshot) = self.services.domain.shared() else {
            return;
        };
        let mut view = self.view();
        if let Some(selection) = view.library_selection.as_mut() {
            selection.draft_categories(&snapshot);
            publish_categories(selection, ui);
        }
    }

    fn toggle_selection_category(&self, ui: &AppWindow, id: &str) {
        let mut view = self.view();
        if let Some(selection) = view.library_selection.as_mut() {
            selection.toggle_category(id);
            publish_categories(selection, ui);
        }
    }

    /// Run one action on every selected title.
    fn library_selection_action(self: &Arc<Self>, ui: &AppWindow, action: &str) {
        let Ok(snapshot) = self.services.domain.shared() else {
            return;
        };
        let Some(selection) = self.view().library_selection.clone().map(|mut selection| {
            selection.prune(&snapshot);
            selection
        }) else {
            return;
        };
        let titles = selection.titles.clone();
        if titles.is_empty() {
            return;
        }
        let count = titles.len();
        if let Some(status) = action
            .strip_prefix("status:")
            .and_then(|code| code.parse().ok())
            .and_then(ReadingStatus::from_action)
        {
            let label = (status != ReadingStatus::Auto).then(|| status.label());
            self.save_library_selection(
                ui,
                selection,
                UpdateKind::Local,
                text::titles_status_set(count, label),
                move |state| {
                    undo::Change::marks(state, &titles, |entry| entry.reading_status = status)
                },
            );
        } else if action == "categories" {
            let changes = selection.category_changes();
            if changes.is_empty() {
                self.stop_library_selection(ui);
                return;
            }
            let named: Vec<(String, bool)> = changes
                .iter()
                .map(|(_, name, added)| (name.clone(), *added))
                .collect();
            self.save_library_selection(
                ui,
                selection,
                UpdateKind::Local,
                text::titles_categories_set(count, &named),
                move |state| change_categories(state, &titles, &changes),
            );
        } else if action == "remove" {
            self.save_library_selection(
                ui,
                selection,
                UpdateKind::Local,
                text::titles_removed(count),
                move |state| undo::Change::titles(state, &titles),
            );
        } else if action == "read" || action == "unread" {
            // A title whose chapter list was never loaded has nothing to mark.
            let listed: HashSet<&SeriesId> = snapshot
                .chapters
                .iter()
                .map(|chapter| &chapter.id.series)
                .filter(|series| titles.contains(series))
                .collect();
            let marked = listed.len();
            if marked == 0 {
                return;
            }
            let read = action == "read";
            let at = now();
            self.save_library_selection(
                ui,
                selection,
                UpdateKind::ManualProgress,
                text::titles_marked_read(marked, read, count - marked),
                move |state| undo::Change::read_state(state, &titles, read, at),
            );
        }
    }

    /// Leave select mode, then store the change as one save with one undo.
    /// If it cannot be stored, the selection comes back to try again.
    fn save_library_selection(
        self: &Arc<Self>,
        ui: &AppWindow,
        selection: Selection,
        kind: UpdateKind,
        message: String,
        edit: impl FnOnce(&mut ReaderState) -> undo::Change + Send + 'static,
    ) {
        self.stop_library_selection(ui);
        let profile = reader_domain::profile::active();
        self.change_with_undo(ui, kind, message, edit, move |app, ui, result| {
            if result.is_err() {
                let mut view = app.view();
                if view.section == 0
                    && view.library_selection.is_none()
                    && reader_domain::profile::active() == profile
                {
                    view.library_selection = Some(selection);
                }
            }
            rendered(app, ui, result);
        });
    }
}

/// Add or take each category; one that was deleted meanwhile is not added.
fn change_categories(
    state: &mut ReaderState,
    titles: &HashSet<SeriesId>,
    changes: &[(String, String, bool)],
) -> undo::Change {
    let known: HashSet<String> = state.categories.iter().map(|c| c.id.clone()).collect();
    undo::Change::marks(state, titles, |entry| {
        for (id, _, add) in changes {
            if !add {
                entry.categories.remove(id);
            } else if known.contains(id) {
                entry.categories.insert(id.clone());
            }
        }
    })
}

fn publish_categories(selection: &Selection, ui: &AppWindow) {
    let rows: Vec<LibrarySelectCategory> = selection
        .categories
        .iter()
        .map(|draft| LibrarySelectCategory {
            id: draft.id.as_str().into(),
            label: draft.name.as_str().into(),
            mark: match draft.now {
                Mark::None => 0,
                Mark::Some => 1,
                Mark::All => 2,
            },
        })
        .collect();
    let bridge = ui.global::<LibraryBridge>();
    // Rows stay in place while one is toggled, so its state change animates
    // and reads out as such.
    let model = bridge.get_select_categories();
    if model.row_count() == rows.len() {
        for (index, row) in rows.into_iter().enumerate() {
            if model.row_data(index).as_ref() != Some(&row) {
                model.set_row_data(index, row);
            }
        }
    } else {
        bridge.set_select_categories(ModelRc::new(VecModel::from(rows)));
    }
}

/// Connect the Library's select mode.
pub(super) fn wire(app: &Arc<Controller>, ui: &AppWindow) {
    let bridge = ui.global::<LibraryBridge>();
    macro_rules! wire {
        ($register:ident, |$app:ident, $ui:ident $(, $arg:ident)*| $body:expr) => {{
            let owner = Arc::downgrade(app);
            let weak = ui.as_weak();
            bridge.$register(move |$($arg),*| {
                if let (Some($app), Some($ui)) = (owner.upgrade(), weak.upgrade()) {
                    $body
                }
            });
        }};
    }
    wire!(on_select_start, |app, ui, key| app
        .start_library_selection(&ui, &key));
    wire!(on_select_toggle, |app, ui, index, range| app
        .toggle_library_selection(&ui, index, range));
    wire!(on_select_all, |app, ui| app
        .change_library_selection(&ui, |selection, shown| selection
            .titles
            .extend(shown.iter().cloned())));
    wire!(on_select_stop, |app, ui| app.stop_library_selection(&ui));
    wire!(on_select_categories_open, |app, ui| app
        .open_selection_categories(&ui));
    wire!(on_select_category_toggled, |app, ui, id| app
        .toggle_selection_category(&ui, &id));
    wire!(on_select_action, |app, ui, action| app
        .library_selection_action(&ui, &action));
}

#[cfg(test)]
#[path = "library_selection_tests.rs"]
pub(super) mod tests;
