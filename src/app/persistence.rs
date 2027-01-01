//! Saving reading progress and queueing library writes.
use super::*;

impl Controller {
    /// Save and wait: window close and profile switches, which must not go
    /// on before the positions are stored.
    pub(super) fn flush(&self) {
        self.checkpoint_library();
        self.checkpoint_progress();
        self.save_queued();
        ADDON_WRITER.wait();
    }
    /// Write what the checkpoints queued and wait for it (any thread), and
    /// for the library edits already handed to the domain writer.
    pub(super) fn save_queued(&self) {
        DOMAIN_WRITER.wait();
        if let Err(error) = library_navigation::flush() {
            tracing::warn!("could not save Library location: {error}");
        }
        if let Err(error) = self.progress_checkpoint.flush(None) {
            tracing::warn!("could not save reading position: {error}");
        }
    }
    /// Queue the positions and save them on a worker.
    pub(super) fn flush_detached(self: &Arc<Self>) {
        self.checkpoint_library();
        self.checkpoint_progress();
        let app = self.clone();
        crate::profiles::spawn(move || app.save_queued());
    }
    #[cfg(target_os = "android")]
    /// Save on a worker and wait for it at most `limit`; a slower save goes
    /// on in the background.
    pub(super) fn flush_bounded(self: &Arc<Self>, limit: std::time::Duration) {
        self.checkpoint_library();
        self.checkpoint_progress();
        let app = self.clone();
        let (done, saved) = std::sync::mpsc::channel();
        crate::profiles::spawn(move || {
            app.save_queued();
            let _ = done.send(());
        });
        if saved.recv_timeout(limit).is_err() {
            tracing::warn!("reading position still saving after {limit:?}");
        }
    }
    /// `flush` for leaving a screen: the next one is drawn at once, over the
    /// positions still being saved (`with_unsaved_progress`), and drawn again
    /// if the saved state differs. A save rewrites the library's records, so
    /// waiting for it held Back for a second or more on phones. Lifecycle
    /// pauses, window close and profile switches still wait in `flush`.
    pub(super) fn flush_in_background(self: &Arc<Self>, ui: &AppWindow) {
        self.checkpoint_library();
        self.checkpoint_progress();
        let left = self.view().left_progress.clone();
        let app = self.clone();
        let weak = ui.as_weak();
        crate::profiles::spawn(move || {
            if let Err(error) = library_navigation::flush() {
                tracing::warn!("could not save Library location: {error}");
            }
            let result = app.progress_checkpoint.flush(None);
            // The screen was already drawn with these positions. Once they
            // are stored the state is usually the very same: compared here,
            // so the event loop does not draw the whole page a second time.
            let shown = app.view().rendered.clone();
            let saved = app.services.domain.shared().ok();
            let same = shown
                .as_ref()
                .zip(saved.as_ref())
                .is_some_and(|(shown, saved)| Arc::ptr_eq(shown, saved) || shown == saved);
            let _ = weak.on_ui(move |ui| {
                match result {
                    Ok(()) => {
                        let mut view = app.view();
                        if view.left_progress == left {
                            view.left_progress = None;
                        }
                    }
                    Err(error) => {
                        tracing::warn!("could not save reading position: {error}")
                    }
                }
                let stale = {
                    let mut view = app.view();
                    let now = app.services.domain.shared().ok();
                    let holds = |a: &Option<Arc<_>>, b: &Option<Arc<_>>| {
                        a.as_ref()
                            .zip(b.as_ref())
                            .is_some_and(|(a, b)| Arc::ptr_eq(a, b))
                    };
                    if same && holds(&view.rendered, &shown) && holds(&now, &saved) {
                        view.rendered = saved;
                        false
                    } else {
                        matches!(view.section, 0 | 1 | 2 | 5)
                            && view.rendered.is_some()
                            && now.is_some()
                            && !holds(&view.rendered, &now)
                    }
                };
                if stale {
                    app.refresh_library(&ui);
                }
            });
        });
    }
    /// `state` with the reading positions that are not stored yet.
    pub(super) fn with_unsaved_progress(
        &self,
        state: Arc<reader_domain::ReaderState>,
    ) -> Arc<reader_domain::ReaderState> {
        type Overlay = (
            std::sync::Weak<reader_domain::ReaderState>,
            Vec<ReadingProgress>,
            Arc<reader_domain::ReaderState>,
        );
        thread_local! {
            static OVERLAY: std::cell::RefCell<Option<Overlay>> = const { std::cell::RefCell::new(None) };
        }
        let unsaved: Vec<_> = self
            .progress_checkpoint
            .pending()
            .into_iter()
            .chain(self.view().left_progress.clone())
            .filter(|new| {
                state.chapters.iter().any(|c| c.id == new.chapter)
                    && !state.progress.iter().any(|old| {
                        old.chapter == new.chapter && old.last_read_at >= new.last_read_at
                    })
            })
            .collect();
        if unsaved.is_empty() {
            OVERLAY.with(|memo| memo.borrow_mut().take());
            return state;
        }
        // The overlay deep-copies the whole state. Leaving a book renders
        // while its position saves and again when the save lands; the same
        // saved state with the same unsaved positions reuses one copy.
        let reused = OVERLAY.with(|memo| {
            memo.borrow()
                .as_ref()
                .filter(|(base, positions, _)| {
                    base.upgrade()
                        .is_some_and(|base| Arc::ptr_eq(&base, &state))
                        && *positions == unsaved
                })
                .map(|(_, _, merged)| merged.clone())
        });
        if let Some(merged) = reused {
            return merged;
        }
        let base = Arc::downgrade(&state);
        let mut merged = (*state).clone();
        for progress in unsaved.iter().cloned() {
            merged.set_progress(progress);
        }
        let merged = Arc::new(merged);
        OVERLAY.with(|memo| *memo.borrow_mut() = Some((base, unsaved, merged.clone())));
        merged
    }
    pub(super) fn checkpoint_progress(&self) {
        // Keep the take/enqueue handoff ordered with scroll updates and Android
        // lifecycle flushes. Enqueue only changes memory; the blocking barrier
        // in flush() runs after this view guard has been released.
        let mut view = self.view();
        // Selection provenance belongs to the reader, not pending progress or
        // the overview lifetime: both can disappear before a later exit flush.
        if view.section == 6
            && let Some(reader) = view.reader.as_mut()
            && !reader.completed
            && reader.chapter_finished()
        {
            reader.completed = true;
            view.pending = Some(reader.progress_record());
        }
        if let Some(progress) = view.pending.take() {
            view.left_progress = Some(progress.clone());
            if let Err(error) = self.progress_checkpoint.enqueue(progress) {
                tracing::warn!("could not queue reading position: {error}");
            }
        }
    }
    /// Apply a library edit on the domain writer, then `done` on the UI
    /// thread. Each edit clones the whole state, serializes it and commits it
    /// (with the sync hook) and could wait for a commit already running;
    /// taps (bookmark, add to library, mark read, remove from history) did
    /// that on the UI thread. One ordered writer keeps edits in tap order.
    pub(super) fn write_domain(
        self: &Arc<Self>,
        ui: &AppWindow,
        kind: reader_domain::UpdateKind,
        edit: impl FnOnce(&mut reader_domain::ReaderState) -> reader_domain::Result<()> + Send + 'static,
        done: impl FnOnce(&Arc<Self>, &AppWindow, Result<()>) + Send + 'static,
    ) {
        self.write_domain_with(ui, false, kind, edit, done);
    }
    /// [`Self::write_domain`] for edits to reading positions: the pending
    /// checkpoint is stored first, or it would land after the edit and put
    /// the old page back. Waiting for it was another UI-thread stall.
    pub(super) fn write_domain_after_checkpoint(
        self: &Arc<Self>,
        ui: &AppWindow,
        kind: reader_domain::UpdateKind,
        edit: impl FnOnce(&mut reader_domain::ReaderState) -> reader_domain::Result<()> + Send + 'static,
        done: impl FnOnce(&Arc<Self>, &AppWindow, Result<()>) + Send + 'static,
    ) {
        self.checkpoint_progress();
        self.write_domain_with(ui, true, kind, edit, done);
    }
    pub(super) fn write_domain_with(
        self: &Arc<Self>,
        ui: &AppWindow,
        checkpoint: bool,
        kind: reader_domain::UpdateKind,
        edit: impl FnOnce(&mut reader_domain::ReaderState) -> reader_domain::Result<()> + Send + 'static,
        done: impl FnOnce(&Arc<Self>, &AppWindow, Result<()>) + Send + 'static,
    ) {
        // Tests drive the controller without an event loop: edit in place.
        #[cfg(test)]
        {
            let result = if checkpoint {
                self.progress_checkpoint.flush(None)
            } else {
                Ok(())
            }
            .and_then(|()| {
                self.services
                    .domain
                    .update_with_kind(kind, edit)
                    .map_err(error)
            });
            done(self, ui, result);
        }
        #[cfg(not(test))]
        {
            let app = self.clone();
            let weak = ui.as_weak();
            let profile = reader_domain::profile::active();
            DOMAIN_WRITER.send(Box::new(move || {
                let result = if checkpoint {
                    app.progress_checkpoint.flush(None)
                } else {
                    Ok(())
                }
                .and_then(|()| {
                    reader_domain::profile::pinned(&profile, || {
                        app.services.domain.update_with_kind(kind, edit)
                    })
                    .map_err(error)
                });
                let _ = weak.on_ui(move |ui| done(&app, &ui, result));
            }));
        }
    }
}
