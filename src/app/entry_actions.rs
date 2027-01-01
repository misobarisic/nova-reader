//! Actions on a title and its chapters: library, categories, read state and
//! downloads.
use super::*;

pub(super) fn update_entry_membership(
    state: &mut reader_domain::ReaderState,
    series: &reader_domain::SeriesId,
    action: &str,
) -> reader_domain::Result<()> {
    if let Some(status) = action.strip_prefix("status:") {
        let status = reader_domain::ReadingStatus::from_action(status.parse().unwrap_or(-1))
            .ok_or_else(|| reader_domain::Error::Invalid(text::tr("Unknown reading status")))?;
        let entry = state
            .library
            .iter_mut()
            .find(|entry| &entry.series == series)
            .ok_or_else(|| {
                reader_domain::Error::Invalid(text::tr("Title is no longer in your library."))
            })?;
        entry.reading_status = status;
    } else if let Some(category) = action.strip_prefix("category:") {
        if !state.categories.iter().any(|entry| entry.id == category) {
            return Err(reader_domain::Error::Invalid(text::tr(
                "Category is no longer available.",
            )));
        }
        let entry = state
            .library
            .iter_mut()
            .find(|entry| &entry.series == series)
            .ok_or_else(|| {
                reader_domain::Error::Invalid(text::tr("Title is no longer in your library."))
            })?;
        if !entry.categories.remove(category) {
            entry.categories.insert(category.to_owned());
        }
    } else if action == "remove" {
        state.library.retain(|entry| &entry.series != series);
    } else if action == "add" {
        if !state.library.iter().any(|entry| &entry.series == series) {
            state.library.push(reader_domain::LibraryEntry {
                reading_status: Default::default(),
                series: series.clone(),
                categories: BTreeSet::new(),
                preferences: None,
                bookmarked: false,
                added_at: now(),
            });
        }
    } else {
        return Err(reader_domain::Error::Invalid(text::tr(
            "Unknown title action.",
        )));
    }
    Ok(())
}

impl Controller {
    pub(super) fn download_list(self: &Arc<Self>, ui: &AppWindow) {
        ui.set_section(7);
        ui.set_heading(text::tr("Downloads").into());
        ui.set_download_busy(self.view().downloads.catalogue.is_none());
        self.publish_downloads(ui);
        self.refresh_download_states(ui);
    }
    pub(super) fn download(self: &Arc<Self>, ui: &AppWindow, chapter: ChapterId) {
        self.download_many(ui, vec![chapter]);
    }
    pub(super) fn download_many(self: &Arc<Self>, ui: &AppWindow, chapters: Vec<ChapterId>) {
        let chapters = {
            let mut view = self.view();
            chapters
                .into_iter()
                .filter(|chapter| {
                    if chapter.series.source_id == "local"
                        || view.downloads.pending.contains_key(chapter)
                    {
                        return false;
                    }
                    view.downloads.pending.insert(chapter.clone(), None);
                    view.downloads.prepare_errors.remove(chapter);
                    true
                })
                .collect::<Vec<_>>()
        };
        if chapters.is_empty() {
            return;
        }
        ui.set_status("".into());
        self.publish_downloads(ui);
        let app = self.clone();
        let weak = ui.as_weak();
        let lease = crate::download_background::begin(&self.services.downloads);
        crate::profiles::spawn(move || {
            let _lease = lease;
            // One worker per explicit batch; metadata and transfers remain
            // bounded even when Resume all contains hundreds of chapters.
            let _serial = app
                .download_serial
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            for chapter in chapters {
                let cancel = CancelToken::default();
                let prepared = app.services.prepare_download(&chapter, &cancel);
                {
                    let mut view = app.view();
                    if let Err(failure) = &prepared {
                        view.downloads
                            .prepare_errors
                            .insert(chapter.clone(), failure.clone());
                    }
                }
                let desired = app.view().downloads.pending.remove(&chapter).flatten();
                if prepared.is_ok() {
                    match desired {
                        Some(reader_downloads::JobStatus::Paused) => {
                            let _ = app.services.downloads.pause(&chapter);
                        }
                        Some(reader_downloads::JobStatus::Cancelled) => {
                            let _ = app.services.downloads.cancel(&chapter);
                        }
                        _ => {}
                    }
                }
                let owner = app.clone();
                let _ = weak.on_ui(move |ui| owner.refresh_download_states(&ui));
                loop {
                    let before = app
                        .services
                        .downloads
                        .snapshot()
                        .ok()
                        .and_then(|jobs| {
                            jobs.into_iter()
                                .find(|j| j.status == reader_downloads::JobStatus::Queued)
                        })
                        .map(|j| j.chapter);
                    match app.services.run_next_download(&cancel) {
                        Ok(Some(_)) => {}
                        Ok(None) => break,
                        Err(failure) => {
                            tracing::warn!("Nova Reader download: {failure}");
                            // Transient source failures are retried in place with
                            // backoff before the queue advances; a permanently
                            // failed job still moves on instead of blocking.
                            if let Some(chapter) = before.clone()
                                && transient_image_error(&failure)
                            {
                                // Walk the whole delay budget: each in-place
                                // attempt that fails transiently backs off again.
                                let mut last = failure.to_string();
                                let mut attempt = 0;
                                let mut recovered = false;
                                while let Some(delay) = download_retry_delay(&last, attempt) {
                                    attempt += 1;
                                    // The reader may cancel or pause during the
                                    // backoff; only a job still Failed is re-queued.
                                    if !sleep_cancellable(&cancel, delay)
                                        || !matches!(
                                            app.services
                                                .downloads
                                                .resume_if_failed(&chapter)
                                                .map_err(error),
                                            Ok(true)
                                        )
                                    {
                                        break;
                                    }
                                    match app.services.run_queued_download(&chapter, &cancel) {
                                        Ok(()) => {
                                            recovered = true;
                                            break;
                                        }
                                        Err(next) => last = next.to_string(),
                                    }
                                }
                                if recovered {
                                    continue;
                                }
                            }
                            // A transport failure is persisted as Failed and
                            // advances the queue. A failed metadata write must
                            // not retry the same queued identity indefinitely.
                            let after = app
                                .services
                                .downloads
                                .snapshot()
                                .ok()
                                .and_then(|jobs| {
                                    jobs.into_iter()
                                        .find(|j| j.status == reader_downloads::JobStatus::Queued)
                                })
                                .map(|j| j.chapter);
                            if before == after {
                                break;
                            }
                        }
                    }
                }
            }
            drop(_serial);
            let _ = weak.on_ui(move |ui| app.refresh_download_states(&ui));
        });
    }
    pub(super) fn entry_action(self: &Arc<Self>, ui: &AppWindow, key: &str, action: &str) {
        if action == "change-status" {
            return;
        }
        if action == "categories" {
            ui.set_entry_categories(ModelRc::new(VecModel::from(Vec::<EntryCategoryRow>::new())));
        }
        let result = (|| -> Result<()> {
            let id: reader_domain::SeriesId = serde_json::from_str(key).map_err(error)?;
            let snapshot = self.services.domain.shared().map_err(error)?;
            let series = snapshot
                .series
                .iter()
                .find(|series| series.id == id)
                .cloned()
                .ok_or_else(|| text::tr("Title is no longer available."))?;
            if let Some(user) = match action {
                "presentation-default" => {
                    Some(crate::content_presentation::UserPreference::Default)
                }
                "presentation-reader" => Some(crate::content_presentation::UserPreference::Reader),
                "presentation-gallery" => {
                    Some(crate::content_presentation::UserPreference::Gallery)
                }
                _ => None,
            } {
                let previous = crate::content_presentation::Settings::choose(&id, user)?;
                let show = |ui: &AppWindow, user| {
                    ui.set_entry_menu_presentation(match user {
                        crate::content_presentation::UserPreference::Default => 0,
                        crate::content_presentation::UserPreference::Reader => 1,
                        crate::content_presentation::UserPreference::Gallery => 2,
                    });
                };
                show(ui, user);
                let app = self.clone();
                crate::preference_saver::off_ui(
                    ui,
                    &DOMAIN_WRITER,
                    move || crate::content_presentation::Settings::store(&id, user, previous),
                    move |ui, saved| {
                        if let Err(message) = saved {
                            // Show the stored choice again, not one that
                            // could not be saved.
                            show(ui, previous);
                            app.render(ui);
                            ui.set_status(message.into());
                        }
                    },
                );
                self.render(ui);
                return Ok(());
            }
            // Title menu → Download: chosen in reading order, skipping chapters
            // already on disk or waiting.
            let pick = match action {
                "download-unread" => Some(chapter_batch::Pick::Unread),
                "download-all" => Some(chapter_batch::Pick::All),
                _ => action
                    .strip_prefix("download-next:")
                    .and_then(|n| n.parse::<usize>().ok())
                    .map(chapter_batch::Pick::NextUnread),
            };
            if let Some(pick) = pick {
                let targets = chapter_batch::to_download(
                    &snapshot,
                    &id,
                    None,
                    pick,
                    &self.view().download_states,
                );
                if targets.is_empty() {
                    ui.set_status(text::tr("Nothing left to download.").into());
                } else {
                    self.download_many(ui, targets);
                }
                return Ok(());
            }
            if action == "delete-read-downloads" {
                // Read, fully downloaded chapters; bookmarked ones keep theirs.
                let targets: Vec<ChapterId> = {
                    let view = self.view();
                    snapshot
                        .chapters
                        .iter()
                        .filter(|c| c.id.series == id)
                        .map(|c| c.id.clone())
                        .filter(|c| {
                            view.download_states.get(c)
                                == Some(&reader_downloads::JobStatus::Complete)
                        })
                        .filter(|c| {
                            snapshot
                                .progress
                                .iter()
                                .any(|p| &p.chapter == c && p.completed)
                        })
                        .filter(|c| !snapshot.bookmarks.iter().any(|b| &b.chapter == c))
                        .collect()
                };
                self.task(
                    ui,
                    move |app, _| {
                        for chapter in &targets {
                            app.remove_download(chapter)?;
                        }
                        Ok(targets)
                    },
                    |app, ui, targets| {
                        {
                            let mut view = app.view();
                            for chapter in &targets {
                                view.download_states.remove(chapter);
                            }
                        }
                        app.render(ui);
                        ui.set_status(text::tr("Read downloads deleted.").into());
                        app.refresh_download_states(ui);
                    },
                );
                return Ok(());
            }
            if matches!(
                action,
                "mark-all-read" | "mark-all-unread" | "clear-all-positions"
            ) {
                if action == "clear-all-positions" {
                    // Clear every saved page in one durable edit; read state,
                    // History and bookmarks stay untouched.
                    let series = id.clone();
                    self.write_domain_after_checkpoint(
                        ui,
                        reader_domain::UpdateKind::Local,
                        move |state| reset_series_positions(state, &series, now()).map(|_| ()),
                        |app, ui, result| {
                            let cleared = result.is_ok();
                            rendered(app, ui, result);
                            if cleared {
                                ui.set_status(text::tr("Chapter positions cleared.").into());
                            }
                        },
                    );
                    return Ok(());
                }
                if !snapshot
                    .chapters
                    .iter()
                    .any(|chapter| chapter.id.series == id)
                {
                    let target = key.to_owned();
                    let action = action.to_owned();
                    self.task(
                        ui,
                        move |app, cancel| app.services.details(&series, cancel),
                        move |app, ui, (_, chapters)| {
                            if chapters.is_empty() {
                                ui.set_status(
                                    text::tr("No chapters are available for this title.").into(),
                                );
                            } else {
                                app.entry_action(ui, &target, &action);
                            }
                        },
                    );
                    return Ok(());
                }
                let newly_read = Arc::new(std::sync::Mutex::new(Vec::new()));
                let found = newly_read.clone();
                let read = action == "mark-all-read";
                let series = id.clone();
                self.write_domain_after_checkpoint(
                    ui,
                    reader_domain::UpdateKind::ManualProgress,
                    move |state| {
                        *found.lock().unwrap_or_else(|e| e.into_inner()) =
                            set_series_read(state, &series, read, now())?;
                        Ok(())
                    },
                    move |app, ui, result| {
                        let newly_read = std::mem::take(
                            &mut *newly_read.lock().unwrap_or_else(|e| e.into_inner()),
                        );
                        if result.is_ok() && !newly_read.is_empty() {
                            let services = app.services.clone();
                            crate::profiles::spawn(move || {
                                crate::download_cleanup::after_read(
                                    &services.domain,
                                    &services.downloads,
                                    &newly_read,
                                )
                            });
                        }
                        rendered(app, ui, result);
                    },
                );
                return Ok(());
            }
            if action == "details" {
                self.gallery_details(ui, series);
                return Ok(());
            }
            if action == "download" {
                let chapter = self
                    .view()
                    .overview
                    .as_ref()
                    .filter(|o| o.collection && o.series.id == id && !o.inventory.is_empty())
                    .map(|o| o.chapter.clone());
                if let Some(chapter) = chapter {
                    self.download(ui, chapter);
                }
                return Ok(());
            }
            if action == "refresh" {
                let gallery = self
                    .view()
                    .overview
                    .as_ref()
                    .is_some_and(|o| o.collection && o.series.id == id);
                if gallery {
                    self.gallery_refresh(ui);
                    return Ok(());
                }
                self.task(
                    ui,
                    move |app, cancel| app.services.details(&series, cancel),
                    |app, ui, (series, chapters)| {
                        let mut view = app.view();
                        if view
                            .series
                            .as_ref()
                            .is_some_and(|current| current.id == series.id)
                        {
                            view.series = Some(series);
                            view.chapters = chapters;
                        }
                        drop(view);
                        app.render(ui);
                    },
                );
                return Ok(());
            }
            if action == "remove" {
                let message = text::removed_from_library(&series.title);
                self.remove_with_undo(ui, message, move |state| undo::Change::title(state, &id));
                return Ok(());
            }
            if action == "categories" {
                return self.publish_entry_categories(ui, &id);
            }
            // Saved by the domain writer; the menu's ticks and the page
            // follow once it is stored.
            let edit = action.to_owned();
            let title = id.clone();
            self.write_domain(
                ui,
                reader_domain::UpdateKind::Local,
                move |state| update_entry_membership(state, &title, &edit),
                {
                    let categories = action.starts_with("category:");
                    move |app, ui, result| {
                        let result = result.and_then(|()| {
                            app.refresh_library(ui);
                            if categories {
                                app.publish_entry_categories(ui, &id)?;
                            }
                            Ok(())
                        });
                        if let Err(error) = result {
                            ui.set_status(error.into());
                        }
                    }
                },
            );
            Ok(())
        })();
        if let Err(error) = result {
            ui.set_status(error.into());
        }
    }
    /// The categories of a title's menu, with the ones it is in ticked.
    fn publish_entry_categories(&self, ui: &AppWindow, id: &reader_domain::SeriesId) -> Result<()> {
        let snapshot = self.services.domain.shared().map_err(error)?;
        let entry = snapshot
            .library
            .iter()
            .find(|entry| &entry.series == id)
            .ok_or_else(|| text::tr("Title is no longer in your library."))?;
        ui.set_entry_categories(ModelRc::new(VecModel::from(
            snapshot
                .categories
                .iter()
                .map(|category| EntryCategoryRow {
                    id: category.id.clone().into(),
                    label: category.name.clone().into(),
                    checked: entry.categories.contains(&category.id),
                })
                .collect::<Vec<_>>(),
        )));
        Ok(())
    }
    pub(super) fn item_action(self: &Arc<Self>, ui: &AppWindow, index: usize, action: &str) {
        if action == "clear-history" {
            self.write_domain(
                ui,
                reader_domain::UpdateKind::Local,
                |state| {
                    state.history.clear();
                    Ok(())
                },
                rendered,
            );
            return;
        }
        let row = self.view().rows.get(index).cloned();
        if action == "remove-history" {
            if let Some(Row::Chapter(chapter)) = row {
                self.remove_with_undo(ui, text::tr("Removed from history"), move |state| {
                    undo::Change::reads(state, std::slice::from_ref(&chapter.id))
                });
            }
            return;
        }
        let chapter = match row {
            Some(Row::Chapter(c)) => c.id,
            _ => return,
        };
        if action == "download-next-5" {
            // This chapter and the next ones in reading order that are not on
            // disk or already waiting, five in all.
            let targets = self.services.domain.shared().map(|state| {
                chapter_batch::to_download(
                    &state,
                    &chapter.series,
                    Some(&chapter),
                    chapter_batch::Pick::From(5),
                    &self.view().download_states,
                )
            });
            match targets {
                Ok(targets) => self.download_many(ui, targets),
                Err(e) => ui.set_status(error(e).into()),
            }
            return;
        }
        if action == "read-previous" {
            let mut newly_read = Vec::new();
            let result = self
                .services
                .domain
                .update_manual_progress(|state| {
                    let earlier = chapter_batch::before(state, &chapter);
                    newly_read = chapter_batch::mark_read(state, &earlier, now());
                    Ok(())
                })
                .map_err(error);
            match result {
                Err(e) => ui.set_status(e.into()),
                Ok(()) => {
                    if !newly_read.is_empty() {
                        let services = self.services.clone();
                        crate::profiles::spawn(move || {
                            crate::download_cleanup::after_read(
                                &services.domain,
                                &services.downloads,
                                &newly_read,
                            )
                        });
                    }
                    self.render(ui);
                }
            }
            return;
        }
        if matches!(action, "pause" | "cancel") {
            self.downloads_action(
                ui,
                &serde_json::to_string(&chapter).unwrap_or_default(),
                action,
            );
            return;
        }
        let result = match action {
            "delete-download" => {
                // Capture the stable identity before asynchronous work; row
                // ordering can change while a chapter bundle is removed.
                self.task(
                    ui,
                    move |app, _| {
                        app.remove_download(&chapter)?;
                        Ok(chapter)
                    },
                    |app, ui, chapter| {
                        app.view().download_states.remove(&chapter);
                        if app.view().section == 7 {
                            app.download_list(ui);
                        } else {
                            app.render(ui);
                        }
                        ui.set_status(text::tr("Download deleted.").into());
                        app.refresh_download_states(ui);
                    },
                );
                return;
            }
            "download" | "resume" | "retry" => {
                self.download(ui, chapter);
                return;
            }
            "pause" => self.services.downloads.pause(&chapter).map_err(error),
            "cancel" => self.services.downloads.cancel(&chapter).map_err(error),
            "bookmark" => {
                self.write_domain(
                    ui,
                    reader_domain::UpdateKind::Local,
                    move |state| {
                        if state.bookmarks.iter().any(|b| b.chapter == chapter) {
                            state.bookmarks.retain(|b| b.chapter != chapter);
                        } else {
                            state.bookmarks.push(Bookmark {
                                chapter,
                                anchor: ResumeAnchor::new("0", 0, 0.0)?,
                                note: String::new(),
                            });
                        }
                        Ok(())
                    },
                    entry_written,
                );
                return;
            }
            "clear-progress" => {
                self.write_domain_after_checkpoint(
                    ui,
                    reader_domain::UpdateKind::Local,
                    move |state| {
                        if let Some(progress) =
                            state.progress.iter_mut().find(|p| p.chapter == chapter)
                        {
                            // No saved page: reopening starts at image one without
                            // read/unread or History changing.
                            progress.anchor = ResumeAnchor::cleared();
                            progress.last_read_at = now();
                        }
                        Ok(())
                    },
                    entry_written,
                );
                return;
            }
            "read" => {
                let newly_read = Arc::new(AtomicBool::new(false));
                let found = newly_read.clone();
                let target = chapter.clone();
                self.write_domain(
                    ui,
                    reader_domain::UpdateKind::ManualProgress,
                    move |state| {
                        found.store(
                            !state
                                .progress
                                .iter()
                                .any(|p| p.chapter == target && p.completed),
                            Ordering::Relaxed,
                        );
                        toggle_chapter_read(state, target, now())
                    },
                    move |app, ui, result| {
                        if result.is_ok() && newly_read.load(Ordering::Relaxed) {
                            let services = app.services.clone();
                            crate::profiles::spawn(move || {
                                crate::download_cleanup::after_read(
                                    &services.domain,
                                    &services.downloads,
                                    &[chapter],
                                )
                            });
                        }
                        entry_written(app, ui, result);
                    },
                );
                return;
            }
            _ => return,
        };
        if let Err(e) = result {
            ui.set_status(e.into());
        } else if self.view().section == 7 {
            self.download_list(ui);
        } else {
            self.render(ui);
        }
    }
    pub(super) fn refresh_download_states(self: &Arc<Self>, ui: &AppWindow) {
        let revision = {
            let mut view = self.view();
            if view.download_refreshing {
                view.download_refresh_again = true;
                return;
            }
            view.download_revision = view.download_revision.wrapping_add(1);
            view.download_refreshing = true;
            view.download_revision
        };
        let app = self.clone();
        let weak = ui.as_weak();
        // Only the Downloads page looks its rows up in the whole library.
        let listing = self.view().section == 7;
        crate::profiles::spawn(move || {
            let states = app
                .services
                .downloads
                .snapshot()
                .map_err(error)
                .and_then(|jobs| {
                    app.services
                        .domain
                        .shared()
                        .map(|state| (jobs, state))
                        .map_err(error)
                });
            // What the Downloads page shows comes from these two; hashed here
            // so an unchanged poll can skip its rebuild on the UI thread, and
            // one with only new progress can skip the finished chapters.
            let fingerprint = states.as_ref().ok().map(|(jobs, state)| {
                use std::hash::{Hash, Hasher};
                let hash = |jobs: Vec<&reader_downloads::ChapterDownload>| {
                    let mut hasher = std::collections::hash_map::DefaultHasher::new();
                    serde_json::to_string(&jobs)
                        .unwrap_or_default()
                        .hash(&mut hasher);
                    hasher.finish()
                };
                let (saved, queue): (Vec<_>, Vec<_>) = jobs
                    .iter()
                    .partition(|job| job.status == reader_downloads::JobStatus::Complete);
                ((hash(saved), Arc::as_ptr(state) as usize), hash(queue))
            });
            let index = states.as_ref().ok().filter(|_| listing).map(|(_, state)| {
                let current = app.view().downloads.index.clone();
                crate::app::downloads::Index::reuse(current, state)
            });
            let _ = weak.on_ui(move |ui| {
                let mut view = app.view();
                view.download_refreshing = false;
                let again = std::mem::take(&mut view.download_refresh_again);
                let current = revision == view.download_revision;
                let refresh = current && view.section == 5;
                if current {
                    match states {
                        Ok((jobs, catalogue)) => {
                            view.download_states = jobs
                                .iter()
                                .map(|job| (job.chapter.clone(), job.status.clone()))
                                .collect();
                            view.downloads.jobs = jobs;
                            view.downloads.catalogue = Some(catalogue);
                            if index.is_some() {
                                view.downloads.index = index;
                            }
                        }
                        Err(message) => ui.set_status(message.into()),
                    }
                }
                drop(view);
                if refresh {
                    app.patch_chapter_downloads(&ui);
                } else if app.view().section == 7 {
                    // The page's own edits (query, sort, selection) publish
                    // directly; this poll rebuilt every row each 600 ms.
                    type Fingerprint = ((u64, usize), u64);
                    static SHOWN: std::sync::Mutex<Option<Fingerprint>> =
                        std::sync::Mutex::new(None);
                    let mut shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
                    if fingerprint.is_none() || *shown != fingerprint {
                        let saved = fingerprint.is_none()
                            || shown.map(|shown| shown.0) != fingerprint.map(|new| new.0);
                        *shown = fingerprint;
                        drop(shown);
                        app.publish_download_lists(&ui, saved);
                    }
                }
                if again {
                    app.refresh_download_states(&ui);
                }
            });
        });
    }
    pub(super) fn remove_download(&self, chapter: &ChapterId) -> Result<()> {
        if chapter.series.source_id == "local" {
            return Err(text::tr(
                "Imported local chapters cannot be deleted as downloads.",
            ));
        }
        self.services
            .downloads
            .remove(chapter)
            .map_err(|message| match message {
                reader_downloads::Error::Invalid(reason) if reason == "chapter already running" => {
                    text::tr(
                        "Pause or cancel this download and wait for it to stop before deleting it.",
                    )
                }
                message => error(message),
            })
    }
}

/// Batch explicit series completion without fabricating visits or moving any
/// saved page. Full source-local identities isolate equally named titles.
pub(super) fn set_series_read(
    state: &mut reader_domain::ReaderState,
    series: &reader_domain::SeriesId,
    completed: bool,
    at: i64,
) -> reader_domain::Result<Vec<ChapterId>> {
    let chapters = state
        .chapters
        .iter()
        .filter(|chapter| &chapter.id.series == series)
        .map(|chapter| chapter.id.clone())
        .collect::<Vec<_>>();
    let mut newly_read = Vec::new();
    for chapter in chapters {
        let prior = state
            .progress
            .iter()
            .find(|progress| progress.chapter == chapter)
            .cloned();
        if completed && !prior.as_ref().is_some_and(|p| p.completed) {
            newly_read.push(chapter.clone());
        }
        let mut progress = prior.unwrap_or(ReadingProgress {
            chapter: chapter.clone(),
            anchor: ResumeAnchor::cleared(),
            mode: state.preferences.mode,
            last_read_at: at,
            completed,
        });
        // Mark-all is an explicit read-state edit, not a reading position:
        // completed and unread chapters both lose any saved page.
        progress.anchor = ResumeAnchor::cleared();
        progress.completed = completed;
        progress.last_read_at = at;
        state.progress.retain(|p| p.chapter != chapter);
        state.progress.push(progress);
    }
    Ok(newly_read)
}

/// Reset saved resume positions for one series while preserving read/unread
/// state, History and bookmarks. Chapters with no saved position need no entry.
pub(super) fn reset_series_positions(
    state: &mut reader_domain::ReaderState,
    series: &reader_domain::SeriesId,
    at: i64,
) -> reader_domain::Result<usize> {
    let mut cleared = 0;
    for progress in state
        .progress
        .iter_mut()
        .filter(|progress| &progress.chapter.series == series)
    {
        if progress.anchor.is_cleared() {
            continue;
        }
        progress.anchor = ResumeAnchor::cleared();
        progress.last_read_at = at;
        cleared += 1;
    }
    Ok(cleared)
}

/// Explicit completion is separate from reading activity. Only real reader
/// checkpoints call ReaderState::set_progress, which also records History.
pub(crate) fn toggle_chapter_read(
    state: &mut reader_domain::ReaderState,
    chapter: ChapterId,
    at: i64,
) -> reader_domain::Result<()> {
    let completed = !state
        .progress
        .iter()
        .find(|p| p.chapter == chapter)
        .is_some_and(|p| p.completed);
    // Read state is not a reading position: whichever direction this toggles,
    // the chapter has no saved page to resume from.
    let anchor = ResumeAnchor::cleared();
    state.progress.retain(|p| p.chapter != chapter);
    state.progress.push(ReadingProgress {
        chapter,
        anchor,
        mode: state.preferences.mode,
        last_read_at: at,
        completed,
    });
    Ok(())
}
