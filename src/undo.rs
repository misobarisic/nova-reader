//! One pending undo (ported from Nova's `src/app/undo.rs`): titles removed
//! from the library, reads removed from History, or one status, category or
//! read-state change of a Library selection. The edit applies at once and the
//! undo bar (`crates/ui/undo-bar.slint`) offers it back for a few seconds; a
//! new offer replaces the old one.
//!
//! Undoing is a new edit that puts the former values back, never a snapshot
//! restore, so device sync sees it as the user's latest choice. Whatever was
//! changed again since the edit is left alone.
use super::*;
use reader_domain::{HistoryEntry, LibraryEntry, ReaderState, SeriesId, UpdateKind};

/// A title's status and categories.
#[derive(Clone, Debug, PartialEq)]
struct Marks {
    status: reader_domain::ReadingStatus,
    categories: BTreeSet<String>,
}

impl Marks {
    fn of(entry: &LibraryEntry) -> Self {
        Self {
            status: entry.reading_status,
            categories: entry.categories.clone(),
        }
    }
}

/// What an edit changed: removed entries with their former positions, and
/// changed values with what they were before and after.
#[derive(Clone, Default)]
pub(super) struct Change {
    library: Vec<(usize, LibraryEntry)>,
    history: Vec<(usize, HistoryEntry)>,
    marks: Vec<(SeriesId, Marks, Marks)>,
    /// `None` before: the chapter had no progress entry.
    progress: Vec<(Option<ReadingProgress>, ReadingProgress)>,
}

pub(super) struct PendingUndo {
    serial: i32,
    /// The entries belong to this profile only.
    profile: String,
    change: Change,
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

impl Change {
    pub(super) fn title(state: &mut ReaderState, series: &SeriesId) -> Self {
        Self::titles(state, &HashSet::from([series.clone()]))
    }

    pub(super) fn titles(state: &mut ReaderState, titles: &HashSet<SeriesId>) -> Self {
        Self {
            library: take(&mut state.library, |entry| titles.contains(&entry.series)),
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

    /// Edit the status or categories of `titles`.
    pub(super) fn marks(
        state: &mut ReaderState,
        titles: &HashSet<SeriesId>,
        edit: impl Fn(&mut LibraryEntry),
    ) -> Self {
        let marks = state
            .library
            .iter_mut()
            .filter(|entry| titles.contains(&entry.series))
            .filter_map(|entry| {
                let before = Marks::of(entry);
                edit(entry);
                let after = Marks::of(entry);
                (before != after).then(|| (entry.series.clone(), before, after))
            })
            .collect();
        Self {
            marks,
            ..Self::default()
        }
    }

    /// Mark every stored chapter of `titles` read or unread, as the title
    /// menu does for one: no page position stays behind, and no visit is
    /// made up. Chapters that already look so are not touched.
    pub(super) fn read_state(
        state: &mut ReaderState,
        titles: &HashSet<SeriesId>,
        completed: bool,
        at: i64,
    ) -> Self {
        let index: HashMap<ChapterId, usize> = state
            .progress
            .iter()
            .enumerate()
            .filter(|(_, progress)| titles.contains(&progress.chapter.series))
            .map(|(index, progress)| (progress.chapter.clone(), index))
            .collect();
        let mut changed = Vec::new();
        for chapter in &state.chapters {
            if !titles.contains(&chapter.id.series) {
                continue;
            }
            let prior = index.get(&chapter.id).copied();
            let unchanged = match prior {
                Some(index) => {
                    let progress = &state.progress[index];
                    progress.completed == completed && progress.anchor.is_cleared()
                }
                None => !completed,
            };
            if unchanged {
                continue;
            }
            let before = prior.map(|index| state.progress[index].clone());
            let after = ReadingProgress {
                chapter: chapter.id.clone(),
                anchor: ResumeAnchor::cleared(),
                mode: before
                    .as_ref()
                    .map_or(state.preferences.mode, |progress| progress.mode),
                last_read_at: at,
                completed,
            };
            match prior {
                Some(index) => state.progress[index] = after.clone(),
                None => state.progress.push(after.clone()),
            }
            changed.push((before, after));
        }
        Self {
            progress: changed,
            ..Self::default()
        }
    }

    fn is_empty(&self) -> bool {
        self.library.is_empty()
            && self.history.is_empty()
            && self.marks.is_empty()
            && self.progress.is_empty()
    }

    /// Chapters this edit marked read that were not before.
    fn newly_read(&self) -> Vec<ChapterId> {
        self.progress
            .iter()
            .filter(|(before, after)| {
                after.completed && !before.as_ref().is_some_and(|before| before.completed)
            })
            .map(|(_, after)| after.chapter.clone())
            .collect()
    }

    fn kind(&self) -> UpdateKind {
        if self.progress.is_empty() {
            UpdateKind::Local
        } else {
            // Read marks reach other devices as explicit read actions.
            UpdateKind::ManualProgress
        }
    }

    pub(super) fn restore(self, state: &mut ReaderState) {
        put_back(&mut state.library, self.library, |a, b| {
            a.series == b.series
        });
        put_back(&mut state.history, self.history, |a, b| {
            a.chapter == b.chapter
        });
        let categories: HashSet<&str> = state.categories.iter().map(|c| c.id.as_str()).collect();
        let marks: HashMap<SeriesId, (Marks, Marks)> = self
            .marks
            .into_iter()
            .map(|(series, before, after)| (series, (before, after)))
            .collect();
        for entry in &mut state.library {
            let Some((before, after)) = marks.get(&entry.series) else {
                continue;
            };
            if Marks::of(entry) != *after {
                continue;
            }
            entry.reading_status = before.status;
            entry.categories = before
                .categories
                .iter()
                .filter(|id| categories.contains(id.as_str()))
                .cloned()
                .collect();
        }
        if self.progress.is_empty() {
            return;
        }
        let mut progress: HashMap<ChapterId, (Option<ReadingProgress>, ReadingProgress)> = self
            .progress
            .into_iter()
            .map(|(before, after)| (after.chapter.clone(), (before, after)))
            .collect();
        state.progress.retain_mut(|current| {
            let Some((before, after)) = progress.remove(&current.chapter) else {
                return true;
            };
            if *current != after {
                return true;
            }
            match before {
                Some(before) => {
                    *current = before;
                    true
                }
                None => false,
            }
        });
    }
}

impl Controller {
    /// Apply `remove`, then offer its entries back under `message`.
    pub(super) fn remove_with_undo(
        self: &Arc<Self>,
        ui: &AppWindow,
        message: String,
        remove: impl FnOnce(&mut ReaderState) -> Change + Send + 'static,
    ) {
        self.change_with_undo(ui, UpdateKind::Local, message, remove, rendered);
    }

    /// One save and one undo offer for `edit`; an edit that changed nothing
    /// offers none. `done` runs once it is stored, or has failed.
    pub(super) fn change_with_undo(
        self: &Arc<Self>,
        ui: &AppWindow,
        kind: UpdateKind,
        message: String,
        edit: impl FnOnce(&mut ReaderState) -> Change + Send + 'static,
        done: impl FnOnce(&Arc<Self>, &AppWindow, Result<()>) + Send + 'static,
    ) {
        let taken = Arc::new(std::sync::Mutex::new(Change::default()));
        let out = taken.clone();
        // A queued page position must not land after a read-state edit.
        let checkpoint = kind == UpdateKind::ManualProgress;
        if checkpoint {
            self.checkpoint_progress();
        }
        self.write_domain_with(
            ui,
            checkpoint,
            kind,
            move |state| {
                *out.lock().unwrap_or_else(|e| e.into_inner()) = edit(state);
                Ok(())
            },
            move |app, ui, result| {
                let change = std::mem::take(&mut *taken.lock().unwrap_or_else(|e| e.into_inner()));
                if result.is_ok() && !change.is_empty() {
                    app.offer_undo(ui, message, change);
                }
                done(app, ui, result);
            },
        );
    }

    fn offer_undo(&self, ui: &AppWindow, message: String, change: Change) {
        let serial = ui.get_undo_serial().wrapping_add(1).max(1);
        let replaced = self.view().pending_undo.replace(PendingUndo {
            serial,
            profile: reader_domain::profile::active(),
            change,
        });
        ui.set_undo_message(message.into());
        ui.set_undo_serial(serial);
        ui.set_undo_visible(true);
        self.settle_undo(replaced);
    }

    fn take_undo(&self, ui: &AppWindow, serial: i32) -> Option<PendingUndo> {
        let mut view = self.view();
        if view.pending_undo.as_ref()?.serial != serial {
            return None;
        }
        ui.set_undo_visible(false);
        view.pending_undo.take()
    }

    /// The offer is gone, so the change stays: only now may the downloads of
    /// chapters it marked read be cleaned up.
    fn settle_undo(&self, pending: Option<PendingUndo>) {
        let Some(pending) = pending else { return };
        let newly_read = pending.change.newly_read();
        if newly_read.is_empty() || pending.profile != reader_domain::profile::active() {
            return;
        }
        let services = self.services.clone();
        crate::profiles::spawn(move || {
            crate::download_cleanup::after_read(&services.domain, &services.downloads, &newly_read)
        });
    }

    pub(super) fn undo_expired(&self, ui: &AppWindow, serial: i32) {
        let expired = self.take_undo(ui, serial);
        self.settle_undo(expired);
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
            pending.change.kind(),
            move |state| {
                pending.change.restore(state);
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
