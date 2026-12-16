//! Selecting several chapters on the detail screen. The selection is kept in
//! the view by stable chapter identity, so it survives row refreshes and
//! reordering; rows only mirror it. Batch actions reuse the per-chapter paths
//! and refresh the screen once at the end.
use super::*;

impl Controller {
    pub(super) fn chapter_selection(self: &Arc<Self>, ui: &AppWindow, op: &str, index: i32) {
        let row_chapter = |view: &View| {
            usize::try_from(index)
                .ok()
                .and_then(|i| view.rows.get(i))
                .and_then(|row| match row {
                    Row::Chapter(c) => Some(c.id.clone()),
                    _ => None,
                })
        };
        let selected: Vec<ChapterId> = {
            let mut view = self.view();
            match op {
                "enter" => {
                    let mut set = view.chapter_selection.take().unwrap_or_default();
                    if let Some(chapter) = row_chapter(&view) {
                        set.insert(chapter);
                    }
                    view.chapter_selection = Some(set);
                }
                "toggle" => {
                    let chapter = row_chapter(&view);
                    if let (Some(set), Some(chapter)) = (view.chapter_selection.as_mut(), chapter)
                        && !set.remove(&chapter)
                    {
                        set.insert(chapter);
                    }
                    // Unselecting the last row leaves selection mode.
                    if view
                        .chapter_selection
                        .as_ref()
                        .is_some_and(|set| set.is_empty())
                    {
                        view.chapter_selection = None;
                    }
                }
                "clear" => view.chapter_selection = None,
                "all" => {
                    // Everything the current filter shows.
                    let filter = ui.get_chapter_filter();
                    let model = ui.get_items();
                    let shown: BTreeSet<ChapterId> = view
                        .rows
                        .iter()
                        .enumerate()
                        .filter_map(|(i, row)| match row {
                            Row::Chapter(c) => model
                                .row_data(i)
                                .filter(|item| match filter {
                                    1 => !item.read,
                                    2 => item.downloaded,
                                    3 => item.bookmarked,
                                    _ => true,
                                })
                                .map(|_| c.id.clone()),
                            _ => None,
                        })
                        .collect();
                    if !shown.is_empty() {
                        view.chapter_selection = Some(shown);
                    }
                }
                _ => {}
            }
            if matches!(
                op,
                "mark-read"
                    | "mark-unread"
                    | "download"
                    | "bookmark"
                    | "delete-downloads"
                    | "read-previous"
                    | "clear-progress"
                    | "download-next-5"
            ) {
                view.chapter_selection
                    .take()
                    .map(|set| set.into_iter().collect())
                    .unwrap_or_default()
            } else {
                Vec::new()
            }
        };
        match op {
            // Saved on the domain writer; the page redraws when it lands.
            "mark-read" if !selected.is_empty() => {
                let newly_read = Arc::new(std::sync::Mutex::new(Vec::new()));
                let read = newly_read.clone();
                let services = self.services.clone();
                self.write_domain(
                    ui,
                    reader_domain::UpdateKind::ManualProgress,
                    move |state| {
                        *read.lock().unwrap_or_else(|e| e.into_inner()) =
                            chapter_batch::mark_read(state, &selected, now());
                        Ok(())
                    },
                    move |app, ui, result| {
                        let newly_read = std::mem::take(
                            &mut *newly_read.lock().unwrap_or_else(|e| e.into_inner()),
                        );
                        if result.is_ok() && !newly_read.is_empty() {
                            crate::profiles::spawn(move || {
                                crate::download_cleanup::after_read(
                                    &services.domain,
                                    &services.downloads,
                                    &newly_read,
                                )
                            });
                        }
                        finish_edit(app, ui, result);
                    },
                );
                return;
            }
            "mark-unread" if !selected.is_empty() => {
                self.write_domain(
                    ui,
                    reader_domain::UpdateKind::ManualProgress,
                    move |state| {
                        chapter_batch::mark_unread(state, &selected, now());
                        Ok(())
                    },
                    finish_edit,
                );
                return;
            }
            "bookmark" if !selected.is_empty() => {
                self.write_domain(
                    ui,
                    reader_domain::UpdateKind::Local,
                    move |state| chapter_batch::toggle_bookmarks(state, &selected),
                    finish_edit,
                );
                return;
            }
            // Single-chapter actions: the row's own path, found by identity.
            "read-previous" | "clear-progress" | "download-next-5" if selected.len() == 1 => {
                let index = self
                    .view()
                    .rows
                    .iter()
                    .position(|row| matches!(row, Row::Chapter(c) if c.id == selected[0]));
                self.render(ui);
                if let Some(index) = index {
                    self.item_action(ui, index, op);
                }
                return;
            }
            "download" if !selected.is_empty() => self.download_many(ui, selected),
            "delete-downloads" if !selected.is_empty() => {
                let targets: Vec<ChapterId> = {
                    let view = self.view();
                    selected
                        .into_iter()
                        .filter(|chapter| view.download_states.contains_key(chapter))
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
                        ui.set_status(text::tr("Downloads deleted.").into());
                        app.refresh_download_states(ui);
                    },
                );
                return;
            }
            _ => {}
        }
        self.render(ui);
    }
}

/// Mirror the view's selection onto the screen.
pub(super) fn publish(view: &View, ui: &AppWindow) {
    ui.set_chapter_selecting(view.chapter_selection.is_some());
    ui.set_chapter_selected_count(
        view.chapter_selection
            .as_ref()
            .map_or(0, |set| set.len() as i32),
    );
    ui.set_chapter_selected_downloads(view.chapter_selection.as_ref().is_some_and(|set| {
        set.iter()
            .any(|chapter| view.download_states.contains_key(chapter))
    }));
}

/// Report a failed edit and redraw the page with what is stored.
fn finish_edit(app: &Arc<Controller>, ui: &AppWindow, result: Result<()>) {
    if let Err(message) = result {
        ui.set_status(message.into());
    }
    app.render(ui);
}
