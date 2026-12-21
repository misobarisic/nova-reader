//! One pending undo (ported from Nova's `src/app/undo.rs`): a title removed
//! from the library, or reads removed from History. The removal applies at
//! once and the undo bar (`crates/ui/undo-bar.slint`) offers it back for a few
//! seconds; a new offer replaces the old one.
//!
//! Undoing is a new edit that puts the entries back, never a snapshot
//! restore, so device sync sees it as the user's latest choice.
use super::*;
use reader_domain::{HistoryEntry, LibraryEntry, ReaderState, UpdateKind};

/// What was removed, each with its former position.
#[derive(Clone, Default)]
pub(super) struct Removed {
    library: Vec<(usize, LibraryEntry)>,
    history: Vec<(usize, HistoryEntry)>,
}

pub(super) struct PendingUndo {
    serial: i32,
    /// The entries belong to this profile only.
    profile: String,
    removed: Removed,
}

fn take<T>(items: &mut Vec<T>, gone: impl Fn(&T) -> bool) -> Vec<(usize, T)> {
    let mut taken = Vec::new();
    let mut kept = Vec::with_capacity(items.len());
    for (index, item) in std::mem::take(items).into_iter().enumerate() {
        if gone(&item) {
            taken.push((index, item));
        } else {
            kept.push(item);
        }
    }
    *items = kept;
    taken
}

/// Ascending former positions put each entry back where it was, unless it
/// was added again meanwhile.
fn put_back<T>(items: &mut Vec<T>, taken: Vec<(usize, T)>, same: impl Fn(&T, &T) -> bool) {
    for (index, item) in taken {
        if !items.iter().any(|other| same(other, &item)) {
            items.insert(index.min(items.len()), item);
        }
    }
}

impl Removed {
    pub(super) fn title(state: &mut ReaderState, series: &reader_domain::SeriesId) -> Self {
        Self {
            library: take(&mut state.library, |entry| &entry.series == series),
            ..Self::default()
        }
    }

    pub(super) fn reads(state: &mut ReaderState, chapters: &[ChapterId]) -> Self {
        Self {
            history: take(&mut state.history, |entry| {
                chapters.contains(&entry.chapter)
            }),
            ..Self::default()
        }
    }

    fn is_empty(&self) -> bool {
        self.library.is_empty() && self.history.is_empty()
    }

    fn restore(self, state: &mut ReaderState) {
        put_back(&mut state.library, self.library, |a, b| {
            a.series == b.series
        });
        put_back(&mut state.history, self.history, |a, b| {
            a.chapter == b.chapter
        });
    }
}

impl Controller {
    /// Apply `remove`, then offer its entries back under `message`.
    pub(super) fn remove_with_undo(
        self: &Arc<Self>,
        ui: &AppWindow,
        message: String,
        remove: impl FnOnce(&mut ReaderState) -> Removed + Send + 'static,
    ) {
        let taken = Arc::new(std::sync::Mutex::new(Removed::default()));
        let out = taken.clone();
        self.write_domain(
            ui,
            UpdateKind::Local,
            move |state| {
                *out.lock().unwrap_or_else(|e| e.into_inner()) = remove(state);
                Ok(())
            },
            move |app, ui, result| {
                let removed = std::mem::take(&mut *taken.lock().unwrap_or_else(|e| e.into_inner()));
                if result.is_ok() && !removed.is_empty() {
                    app.offer_undo(ui, message, removed);
                }
                rendered(app, ui, result);
            },
        );
    }

    fn offer_undo(&self, ui: &AppWindow, message: String, removed: Removed) {
        let serial = ui.get_undo_serial().wrapping_add(1).max(1);
        self.view().pending_undo = Some(PendingUndo {
            serial,
            profile: reader_domain::profile::active(),
            removed,
        });
        ui.set_undo_message(message.into());
        ui.set_undo_serial(serial);
        ui.set_undo_visible(true);
    }

    fn take_undo(&self, ui: &AppWindow, serial: i32) -> Option<PendingUndo> {
        let mut view = self.view();
        if view.pending_undo.as_ref()?.serial != serial {
            return None;
        }
        ui.set_undo_visible(false);
        view.pending_undo.take()
    }

    pub(super) fn undo_expired(&self, ui: &AppWindow, serial: i32) {
        self.take_undo(ui, serial);
    }

    pub(super) fn undo_pressed(self: &Arc<Self>, ui: &AppWindow, serial: i32) {
        let Some(pending) = self.take_undo(ui, serial) else {
            return;
        };
        if pending.profile != reader_domain::profile::active() {
            return;
        }
        self.write_domain(
            ui,
            UpdateKind::Local,
            move |state| {
                pending.removed.restore(state);
                Ok(())
            },
            rendered,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_puts_entries_back_in_place_and_keeps_newer_ones() {
        let mut items = vec![1, 2, 3, 4, 5];
        let taken = take(&mut items, |n| n % 2 == 0);
        assert_eq!(items, [1, 3, 5]);
        assert_eq!(taken, [(1, 2), (3, 4)]);
        let mut again = items.clone();
        put_back(&mut items, taken.clone(), |a, b| a == b);
        assert_eq!(items, [1, 2, 3, 4, 5]);
        // Added again meanwhile: not doubled.
        again.push(4);
        put_back(&mut again, taken, |a, b| a == b);
        assert_eq!(again, [1, 2, 3, 5, 4]);
    }
}
