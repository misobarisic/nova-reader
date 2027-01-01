//! What the window's callbacks do.
use super::*;

/// Connect one callback. It holds the controller and only a weak window.
macro_rules! wire {
    ($app:ident, $ui:ident, $method:ident, |$this:ident, $window:ident $(, $arg:ident)*| $body:expr) => {{
        let $this = $app.clone();
        let weak = $ui.as_weak();
        $ui.$method(move |$($arg),*| {
            if let Some($window) = weak.upgrade() {
                $body
            }
        });
    }};
}

pub(super) fn wire(app: &Arc<Controller>, ui: &AppWindow) {
    wire_artwork(app, ui);
    wire_chapter_list(app, ui);
    wire_navigation(app, ui);
    wire_source_browsing(app, ui);
    wire_catalogue(app, ui);
    wire_reading(app, ui);
    wire_imports(app, ui);
    wire_library(app, ui);
    wire_settings(app, ui);
}

/// Covers and the image storage settings.
fn wire_artwork(app: &Arc<Controller>, ui: &AppWindow) {
    wire!(app, ui, on_request_artwork, |app, ui, first, last| app
        .request_artwork(&ui, first, last));
    wire!(app, ui, on_image_cache_refresh, |app, ui| {
        let _ = ui;
        app.artwork.refresh_usage();
    });
    wire!(app, ui, on_image_cache_clear, |app, ui| {
        app.artwork.clear();
        let model = ui.get_items();
        for i in 0..model.row_count() {
            if let Some(mut row) = model.row_data(i) {
                row.poster = slint::Image::default();
                model.set_row_data(i, row);
            }
        }
        crate::artwork::set_series_poster(&ui, slint::Image::default());
    });
    {
        let owner = app.clone();
        let weak = ui.as_weak();
        ui.global::<crate::ImageStorageSettings>()
            .on_chapter_cache_refresh(move || {
                if let Some(ui) = weak.upgrade() {
                    owner.chapter_cache_maintenance(&ui, false);
                }
            });
        let owner = app.clone();
        let weak = ui.as_weak();
        ui.global::<crate::ImageStorageSettings>()
            .on_chapter_cache_clear(move || {
                if let Some(ui) = weak.upgrade() {
                    owner.chapter_cache_maintenance(&ui, true);
                }
            });
        let owner = app.clone();
        ui.global::<crate::ImageStorageSettings>()
            .on_policy_changed(move || {
                owner.artwork.apply_policy();
                owner.chapter_cache.wake();
            });
    }
}

/// Sorting, searching and selecting in the library and chapter lists.
fn wire_chapter_list(app: &Arc<Controller>, ui: &AppWindow) {
    wire!(app, ui, on_library_sort_changed, |app, ui| app.render(&ui));
    wire!(app, ui, on_detail_queue_action, |app, ui, action| app
        .detail_queue_action(&ui, &action));
    wire!(app, ui, on_chapter_selection, |app, ui, op, index| app
        .chapter_selection(&ui, &op, index));
    wire!(app, ui, on_chapter_search_changed, |app, ui| {
        let _ = app;
        let rows = ui.get_items().iter().collect::<Vec<_>>();
        publish_chapter_search(&ui, &rows);
    });
    wire!(app, ui, on_chapter_order_changed, |app, ui, descending| {
        let series = app.view().series.as_ref().map(|series| series.id.clone());
        if let Some(series) = series {
            let failed = {
                let app = app.clone();
                let series = series.clone();
                move |ui: &AppWindow, error: String| {
                    let shown = app.view().series.as_ref().map(|s| s.id.clone()) == Some(series);
                    if shown {
                        ui.set_chapters_descending(!descending);
                        app.render(ui);
                    }
                    ui.set_status(
                        format!("{}: {error}", text::tr("Could not save chapter order")).into(),
                    );
                }
            };
            crate::reading_preferences::save_chapter_order(&ui, &series, descending, failed);
            app.render(&ui);
        }
    });
}

/// Moving between sections and opening titles.
fn wire_navigation(app: &Arc<Controller>, ui: &AppWindow) {
    wire!(app, ui, on_navigate, |app, ui, section| app
        .navigate(&ui, section));
    ui.on_more_search_matches(|text, query| more_search_matches(&text, &query));
    wire!(app, ui, on_return_to_catalogue, |app, ui| app
        .return_to_catalogue(&ui));
    wire!(app, ui, on_open_item, |app, ui, index| {
        let row = { app.view().rows.get(index as usize).cloned() };
        match row {
            Some(Row::Series(series)) => app.open_series(&ui, series),
            Some(Row::Chapter(chapter)) => app.open_chapter(&ui, chapter.id),
            None => {}
        }
    });
    wire!(app, ui, on_open_series, |app, ui, index| {
        let series = {
            app.view()
                .artwork_rows
                .get(index as usize)
                .cloned()
                .flatten()
        };
        if let Some(series) = series {
            app.open_series(&ui, series);
        }
    });
    wire!(app, ui, on_item_action, |app, ui, index, action| app
        .item_action(&ui, index as usize, &action));
}

/// Choosing a source and its filters.
fn wire_source_browsing(app: &Arc<Controller>, ui: &AppWindow) {
    wire!(app, ui, on_source_selected, |app, ui, index| app
        .select_source(&ui, index, "popular"));
    wire!(app, ui, on_source_latest_selected, |app, ui, index| app
        .select_source(&ui, index, "latest"));
    wire!(app, ui, on_source_pin_picked, |app, ui, id| {
        let result = app.view().source_browser.toggle_pin(&ui, &id);
        if let Err(e) = result {
            ui.set_status(e.into());
        } else {
            app.render(&ui);
        }
    });
    wire!(app, ui, on_source_filters_requested, |app, ui| {
        if ui.get_source_filters_open() {
            ui.set_source_filters_open(false);
            return;
        }
        if app.view().source_filters_loaded {
            ui.set_source_filters(ModelRc::new(VecModel::from(
                app.view().source_filters.rows(),
            )));
            browse_page::publish_filters(&app.view(), &ui);
            ui.set_source_filters_open(true);
            return;
        }
        let choice = {
            let view = app.view();
            view.choices.get(view.selected).cloned()
        };
        if let Some(choice) = choice.filter(|c| c.filters && c.enabled) {
            load_source_filters(&app, &ui, choice);
        }
    });
    wire!(app, ui, on_source_filter_changed, |app, ui, key, value| {
        let _ = ui;
        let mut view = app.view();
        // Keep the native editor mounted while typing. Reopening the panel
        // publishes its validated draft from the provider-value model.
        view.source_filters.change(&key, &value);
        // Pills and switches redraw at once; text keeps its editor.
        if key.starts_with(' ') || value == "true" || value == "false" {
            browse_page::publish_filters(&view, &ui);
        }
    });
    wire!(app, ui, on_source_filter_selected, |app, ui, key, index| {
        let _ = ui;
        let mut view = app.view();
        view.source_filters.select(&key, index);
        browse_page::publish_filters(&view, &ui);
    });
    wire!(app, ui, on_source_filters_applied, |app, ui| {
        ui.set_source_filters_open(false);
        apply_source_filters(&mut app.view());
        browse_page::publish_filters(&app.view(), &ui);
        app.browse(&ui, "filtered", Some(String::new()), false);
    });
}

/// Searching, refreshing and the library toggle, with its undo.
fn wire_catalogue(app: &Arc<Controller>, ui: &AppWindow) {
    wire!(app, ui, on_search, |app, ui, query| {
        let section = app.view().section;
        if section == 0 {
            app.search_library(&ui, &query);
        } else if section == 2 {
            app.search_history(&ui, &query);
        } else {
            app.browse(&ui, "", Some(query.to_string()), false);
        }
    });
    wire!(app, ui, on_browse, |app, ui, kind| {
        let section = app.view().section;
        if kind == "refresh" {
            refresh_library(&app, &ui);
        } else if section == 5 {
            let series = { app.view().series.clone() };
            if let Some(series) = series {
                app.task(
                    &ui,
                    move |app, cancel| app.services.details(&series, cancel),
                    |app, ui, (series, chapters)| {
                        let mut view = app.view();
                        view.series = Some(series);
                        view.chapters = chapters;
                        drop(view);
                        app.render(ui);
                    },
                );
            }
        } else {
            app.browse(&ui, &kind, Some(String::new()), false);
        }
    });
    wire!(app, ui, on_load_more, |app, ui| app
        .browse(&ui, "", None, true));
    wire!(app, ui, on_toggle_library, |app, ui| {
        let series = { app.view().series.clone() };
        if let Some(series) = series {
            if ui.get_in_library() {
                let message = text::removed_from_library(&series.title);
                app.remove_with_undo(&ui, message, move |state| {
                    undo::Change::title(state, &series.id)
                });
                return;
            }
            app.write_domain(
                &ui,
                reader_domain::UpdateKind::Local,
                move |state| {
                    if !state.library.iter().any(|l| l.series == series.id) {
                        state.library.push(reader_domain::LibraryEntry {
                            reading_status: Default::default(),
                            series: series.id,
                            categories: BTreeSet::new(),
                            preferences: None,
                            bookmarked: false,
                            added_at: now(),
                        });
                    }
                    Ok(())
                },
                rendered,
            );
        }
    });
    wire!(app, ui, on_undo_pressed, |app, ui, serial| app
        .undo_pressed(&ui, serial));
    wire!(app, ui, on_undo_expired, |app, ui, serial| app
        .undo_expired(&ui, serial));
}

/// The open book: geometry, position and steps.
fn wire_reading(app: &Arc<Controller>, ui: &AppWindow) {
    wire!(app, ui, on_reader_reflow, |app, ui, width, height| app
        .reflow(&ui, width, height));
    wire!(app, ui, on_reader_press, |app, _ui| app.reader_pressed());
    wire!(
        app,
        ui,
        on_reader_position,
        |app, ui, offset, width, height| app.position(&ui, offset, width, height)
    );
    wire!(app, ui, on_page_step, |app, ui, step| app
        .step_page(&ui, step));
    wire!(app, ui, on_chapter_step, |app, ui, step| app
        .step_chapter(&ui, step));
    wire!(app, ui, on_mode_changed, |app, ui, index| {
        let failed = app.clone();
        app.choose_reader_mode(&ui, index, |series, choice| {
            let shown = series.clone();
            reader_modes::save_in_background(&ui, series, choice, move |ui, error, previous| {
                let current = failed
                    .view()
                    .reader
                    .as_ref()
                    .is_some_and(|reader| reader.chapter.series == shown);
                if current {
                    failed.choose_reader_mode(ui, previous.selection(), |_, _| Ok(()));
                }
                ui.set_status(
                    format!("{}: {error}", text::tr("Could not save reading mode")).into(),
                );
            })
        });
    });
    wire!(app, ui, on_download_chapter, |app, ui| {
        let chapter = app.view().reader.as_ref().map(|r| r.chapter.clone());
        if let Some(chapter) = chapter {
            app.download(&ui, chapter);
        }
    });
}

/// Addon files and local chapters.
fn wire_imports(app: &Arc<Controller>, ui: &AppWindow) {
    wire!(app, ui, on_install_path, |app, ui, path| app
        .install(&ui, PathBuf::from(path.as_str())));
    wire!(app, ui, on_install_addon, |app, ui| {
        #[cfg(not(target_os = "android"))]
        {
            let app = app.clone();
            crate::desktop_dialogs::pick_zip(&ui, move |ui, bytes| app.install_bytes(ui, bytes));
        }
        #[cfg(target_os = "android")]
        {
            let weak = ui.as_weak();
            let app = app.clone();
            crate::android_documents::pick_import(
                crate::android_documents::ImportKind::AddonZip,
                move |result| {
                    let _ = weak.on_ui(move |ui| match result {
                        Ok(path) => app.install(&ui, path),
                        Err(e) if text::is_user_cancel(&e) => {}
                        Err(e) => ui.set_status(text::error(&e).into()),
                    });
                },
            );
        }
    });
    wire!(app, ui, on_local_import, |app, ui, folder| {
        #[cfg(not(target_os = "android"))]
        {
            use crate::desktop_dialogs::PathRequest;
            let app = app.clone();
            // The native dialog blocks, so it runs on the dialog worker.
            let request = if folder {
                PathRequest::ChapterFolder
            } else {
                PathRequest::ChapterFile
            };
            crate::desktop_dialogs::pick_path(&ui, request, move |ui, path| {
                app.task(
                    ui,
                    move |app, _| app.services.import_local(&path, folder),
                    |app, ui, _| {
                        app.view().section = 0;
                        app.render(ui);
                    },
                );
            });
        }
        #[cfg(target_os = "android")]
        {
            let weak = ui.as_weak();
            let app = app.clone();
            let kind = if folder {
                crate::android_documents::ImportKind::ImageFolder
            } else {
                crate::android_documents::ImportKind::ComicArchive
            };
            crate::android_documents::pick_import(kind, move |result| {
                let _ = weak.on_ui(move |ui| match result {
                    Ok(path) => app.task(
                        &ui,
                        move |app, _| {
                            let result = app.services.import_local(&path, folder);
                            if folder {
                                let _ = std::fs::remove_dir_all(&path);
                            } else {
                                let _ = std::fs::remove_file(&path);
                            }
                            result
                        },
                        |app, ui, _| {
                            app.view().section = 0;
                            app.render(ui);
                        },
                    ),
                    Err(e) if text::is_user_cancel(&e) => {}
                    Err(e) => ui.set_status(text::error(&e).into()),
                });
            });
        }
    });
}

/// Library categories, positions and title menus.
fn wire_library(app: &Arc<Controller>, ui: &AppWindow) {
    wire!(app, ui, on_category_selected, |app, ui, index| app
        .select_library_category(&ui, index));
    wire!(
        app,
        ui,
        on_library_viewport_changed,
        |app, ui, key, fraction, y| app.remember_library_position(
            &ui,
            key.to_string(),
            fraction,
            y
        )
    );
    wire!(app, ui, on_library_checkpoint, |app, _ui| app
        .checkpoint_library());
    wire!(app, ui, on_entry_menu_requested, |_app, ui, key| {
        publish_presentation_choice(&ui, &key)
    });
    wire!(app, ui, on_title_menu_requested, |app, ui, key| {
        let Ok(series) = serde_json::from_str::<reader_domain::SeriesId>(&key) else {
            return;
        };
        if let Ok(snapshot) = app.services.domain.shared() {
            publish_title_menu(&app.view(), &snapshot, &series, &ui);
            // The Status, Categories and Layout pages' current choices.
            let entry = snapshot.library.iter().find(|entry| entry.series == series);
            ui.set_title_menu_status(entry.map_or(-1, |entry| entry.reading_status.action()));
            ui.set_entry_categories(ModelRc::new(VecModel::from(
                snapshot
                    .categories
                    .iter()
                    .map(|category| EntryCategoryRow {
                        id: category.id.clone().into(),
                        label: category.name.clone().into(),
                        checked: entry.is_some_and(|entry| entry.categories.contains(&category.id)),
                    })
                    .collect::<Vec<_>>(),
            )));
        }
        publish_presentation_choice(&ui, &key);
    });
    wire!(app, ui, on_entry_action, |app, ui, key, action| app
        .entry_action(&ui, &key, &action));
}

/// Source settings, categories and package actions.
fn wire_settings(app: &Arc<Controller>, ui: &AppWindow) {
    wire!(
        app,
        ui,
        on_catalog_enabled_changed,
        |app, ui, id, enabled| {
            let package = { app.view().settings_package.clone() };
            if let Some(package) = package {
                let result = crate::sync_addons::local_change(&app.services, || {
                    crate::source_catalogs::set_enabled(&package, &id, enabled)
                });
                let saved = result.is_ok();
                match result {
                    Ok(()) => {
                        if !enabled && !hide_choice(&mut app.view(), id.as_str()) {
                            // The catalogue being browsed was just hidden. Back from
                            // settings must land on Browse, not on another source.
                            ui.set_source_catalog_open(false);
                        }
                        ui.set_status(text::tr("Catalogue settings saved.").into());
                    }
                    Err(error) => ui.set_status(error.into()),
                }
                let rows = ui
                    .get_source_catalog_settings()
                    .iter()
                    .map(|mut row| {
                        if saved && row.key == id {
                            row.checked = enabled;
                        }
                        row
                    })
                    .collect::<Vec<_>>();
                ui.set_source_catalog_settings(ModelRc::new(VecModel::from(rows)));
            }
        }
    );
    wire!(app, ui, on_setting_changed, |app, ui, key, value| {
        let package = { app.view().settings_package.clone() };
        if let Some(package) = package {
            match crate::sync_addons::local_change(&app.services, || {
                save_setting(&app.services.sources, &package, &key, &value)
            }) {
                Ok(true) => {
                    ui.set_status(text::tr("Source settings saved.").into());
                    // Clears the typed secret and refreshes its set/not-set hint.
                    republish_settings(&app, &ui, &package);
                }
                // An empty secret submit changes nothing.
                Ok(false) => {}
                Err(e) => {
                    ui.set_status(error(e).into());
                    // A toggled switch keeps its new state in the UI even when
                    // the save failed; show what is actually stored.
                    republish_settings(&app, &ui, &package);
                }
            }
        }
    });
    wire!(app, ui, on_add_category, |app, ui, name| {
        if !name.trim().is_empty() {
            let duplicate = Arc::new(AtomicBool::new(false));
            let found = duplicate.clone();
            let name = name.to_string();
            app.write_domain(
                &ui,
                reader_domain::UpdateKind::Local,
                move |state| {
                    if category_exists(&state.categories, &name) {
                        found.store(true, Ordering::Release);
                        return Ok(());
                    }
                    state.categories.push(reader_domain::Category {
                        id: crate::categories::new_id().map_err(reader_domain::Error::Invalid)?,
                        name: name.trim().into(),
                    });
                    Ok(())
                },
                move |_, ui, result| {
                    if let Err(e) = result {
                        ui.set_status(e.into());
                    } else if duplicate.load(Ordering::Acquire) {
                        ui.set_status(text::tr("A category with that name already exists.").into());
                    } else {
                        ui.set_category_text("".into());
                        ui.set_status(text::tr("Category added.").into());
                    }
                },
            );
        }
    });
    wire!(app, ui, on_source_action, |app, ui, action| {
        let choice = {
            let view = app.view();
            view.choices.get(view.selected).cloned()
        };
        // Pin / Unpin from the catalogue's ⋯ menu.
        if action == "pin" {
            if let Some(choice) = choice {
                app.unpin(&ui, &choice.id);
            }
            return;
        }
        if let Some(choice) = choice {
            app.extension_action(&ui, &choice.package, &action);
        }
    });
    wire!(app, ui, on_extension_action, |app, ui, package, action| app
        .extension_action(&ui, &package, &action));
}

/// Ask every library title's source for new chapters, with progress in the
/// Updates header.
fn refresh_library(app: &Arc<Controller>, ui: &AppWindow) {
    // Its own worker and cancel token: opening a chapter to read while
    // titles refresh must not abort the refresh or strand its progress.
    let token = {
        let mut view = app.view();
        if view.timeline.refresh_cancel.is_some() {
            return;
        }
        let token = CancelToken::default();
        view.timeline.refresh_cancel = Some(token.clone());
        view.timeline.refresh = Some((0, 0));
        timeline_page::publish_refresh(&view.timeline, ui);
        token
    };
    let progress = ui.as_weak();
    let finished = ui.as_weak();
    let worker = app.clone();
    crate::profiles::spawn(move || {
        let app = &worker;
        let cancel = &token;
        let current = |view: &View| refresh_is_current(view, cancel);
        let result = (|| -> Result<usize> {
            let state = app.services.domain.snapshot().map_err(error)?;
            let disabled = app
                .services
                .sources
                .list()
                .map_err(error)?
                .into_iter()
                .filter(|package| !package.enabled)
                .map(|package| package.id)
                .collect::<Vec<_>>();
            let mut failed = 0;
            let series = refreshable_series(&state, &disabled);
            // "Checking N titles… done / N" in the Updates header.
            let report = |done: usize| {
                {
                    let mut view = app.view();
                    if !current(&view) {
                        return;
                    }
                    view.timeline.refresh = Some((done, series.len()));
                }
                let app = app.clone();
                let _ = progress.on_ui(move |ui| {
                    timeline_page::publish_refresh(&app.view().timeline, &ui);
                });
            };
            report(0);
            for (done, series) in series.iter().enumerate() {
                cancel.check().map_err(error)?;
                if app.services.details(series, cancel).is_err() {
                    failed += 1;
                }
                report(done + 1);
            }
            Ok(failed)
        })();
        if result.is_ok() {
            reader_domain::profile::kv::set_str("reader:last-update", &now().to_string());
        }
        let app = worker.clone();
        let token = token.clone();
        let _ = finished.on_ui(move |ui| {
            {
                let mut view = app.view();
                if !refresh_is_current(&view, &token) {
                    return;
                }
                // Cleared on every exit, so the header never stays "12 / 300".
                view.timeline.refresh_cancel = None;
                view.timeline.refresh = None;
                timeline_page::publish_refresh(&view.timeline, &ui);
            }
            app.render(&ui);
            match result {
                Ok(0) => {}
                Ok(failed) => {
                    ui.set_status(text::library_refresh_failed(failed).into());
                }
                Err(error) => ui.set_status(text::tr(&error).into()),
            }
        });
    });
}

/// Fetch a source's filters once, then open their panel.
fn load_source_filters(app: &Arc<Controller>, ui: &AppWindow, choice: Choice) {
    {
        let mut view = app.view();
        if view.source_filters_loading {
            return;
        }
        view.source_filters_loading = true;
    }
    // Deliberately not `app.task`: that invalidates the current generation
    // and would cancel the catalogue page still loading underneath,
    // leaving an empty result with no retry.
    let app = app.clone();
    let weak = ui.as_weak();
    crate::profiles::spawn(move || {
        let result = (|| {
            let source = app.services.source(&choice.id)?;
            let response = source
                .call_cancelled(
                    "filters",
                    &json!({"sourceId":choice.id}),
                    &CancelToken::default(),
                )
                .map_err(error)?;
            crate::source_filters::FilterSet::parse(response)
        })();
        let _ = weak.on_ui(move |ui| {
            let mut view = app.view();
            // The user may have chosen another source while this loaded.
            if view.choices.get(view.selected).map(|c| c.id.as_str()) != Some(choice.id.as_str()) {
                return;
            }
            view.source_filters_loading = false;
            match result {
                Ok(filters) => {
                    ui.set_source_filter_notice(filters.notice().into());
                    ui.set_source_filters(ModelRc::new(VecModel::from(filters.rows())));
                    view.source_filters = filters;
                    view.source_filters_loaded = true;
                    browse_page::publish_filters(&view, &ui);
                    drop(view);
                    ui.set_source_filters_open(true);
                }
                Err(message) => {
                    drop(view);
                    ui.set_status(text::tr(&message).into());
                }
            }
        });
    });
}
