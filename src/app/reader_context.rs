//! Callbacks of the reader's own menu: bookmarks, export and page actions.
use super::*;

pub(super) fn wire_reader_context(app: &Arc<Controller>, ui: &AppWindow) {
    use std::{cell::RefCell, rc::Rc};
    let screencap = Rc::new(RefCell::new(None));
    let editor = reader_capture_editor::wire(app, ui);
    let save_sheet = reader_save_image::SheetState::default();
    // The sheet's confirmed choice, handed to the action that runs it.
    let sheet_plan = Rc::new(RefCell::new(None::<(String, reader_save_image::Plan)>));
    let exporting = Arc::new(AtomicBool::new(false));
    type PendingConflict = Option<(crate::reader_export::ExportCurrent, ReplyOnDrop)>;
    let conflict = Arc::new(Mutex::new(PendingConflict::None));
    let timer = Rc::new(slint::Timer::default());
    struct ReplyOnDrop(Option<crate::reader_export::ConflictReply>);
    impl Drop for ReplyOnDrop {
        fn drop(&mut self) {
            if let Some(reply) = self.0.take() {
                reply(crate::reader_export::ConflictChoice::Cancel);
            }
        }
    }
    let resolver: crate::reader_export::ConflictResolver = {
        let weak = ui.as_weak();
        let conflict = Arc::downgrade(&conflict);
        let owner = Arc::downgrade(app);
        Arc::new(move |name, current, reply| {
            let conflict = conflict.clone();
            let owner = owner.clone();
            let pending_reply = ReplyOnDrop(Some(reply));
            let _ = weak.on_ui(move |ui| {
                let Some(conflict) = conflict.upgrade() else {
                    return;
                };
                if owner
                    .upgrade()
                    .is_none_or(|app| !app.image_worker_live.load(Ordering::Acquire))
                {
                    return;
                };
                if ui.get_section() != 6 || !current() {
                    return;
                }
                let old = conflict
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .replace((current, pending_reply));
                drop(old);
                ui.set_export_conflict_name(name.into());
                ui.set_export_conflict_open(true);
            });
        })
    };
    ui.on_export_conflict_choice({
        let weak = ui.as_weak();
        let conflict = conflict.clone();
        move |choice| {
            if let Some(ui) = weak.upgrade() {
                ui.set_export_conflict_open(false);
            }
            let pending = conflict.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some((current, mut reply)) = pending {
                let choice = if current() { choice } else { 2 };
                reply.0.take().expect("one export conflict reply")(match choice {
                    0 => crate::reader_export::ConflictChoice::Overwrite,
                    1 => crate::reader_export::ConflictChoice::AddNumber,
                    _ => crate::reader_export::ConflictChoice::Cancel,
                });
            }
        }
    });
    timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_millis(100),
        {
            let weak = ui.as_weak();
            let owner = Arc::downgrade(app);
            let conflict = conflict.clone();
            let editor = editor.clone();
            let save_sheet = save_sheet.clone();
            move || {
                let Some(ui) = weak.upgrade() else {
                    return;
                };
                if let Some(app) = owner.upgrade() {
                    reader_capture_editor::stale(&editor, &app, &ui);
                }
                reader_save_image::stale(&save_sheet, &ui);
                let mut pending = conflict.lock().unwrap_or_else(|e| e.into_inner());
                let stale = pending.as_ref().is_some_and(|(current, _)| {
                    !current()
                        || owner
                            .upgrade()
                            .is_none_or(|app| !app.image_worker_live.load(Ordering::Acquire))
                        || ui.get_section() != 6
                });
                if stale {
                    let reply = pending.take();
                    drop(pending);
                    ui.set_export_conflict_open(false);
                    drop(reply);
                }
            }
        },
    );
    ui.on_reader_context_opening({
        let app = app.clone();
        let weak = ui.as_weak();
        let screencap = screencap.clone();
        let editor = editor.clone();
        move |index| {
            if let Some(ui) = weak.upgrade() {
                reader_capture_editor::freeze(&editor, &app, &ui, index);
                let capture = if crate::capture_settings::preferences(&ui).resolution
                    == crate::capture_settings::CaptureResolution::Chapter
                {
                    capture_chapter_request(&app, &ui, index, false)
                        .map(|capture| FrozenScreencap::Chapter(Box::new(capture)))
                } else {
                    Ok(FrozenScreencap::Deferred(ScreencapStamp::of(&ui)))
                };
                let naming = export_name_position(&app, &ui, index, true);
                *screencap.borrow_mut() =
                    Some((app.generation.load(Ordering::Acquire), capture, naming));
                reader_save_image::resolve_simple_detail(&app, &ui, index);
            }
        }
    });
    ui.on_reader_context_closed({
        let screencap = screencap.clone();
        let editor = editor.clone();
        move || {
            reader_capture_editor::clear_frozen(&editor);
            screencap.borrow_mut().take();
        }
    });
    ui.on_reader_context_action({
        let app = app.clone();
        let weak = ui.as_weak();
        let save_sheet = save_sheet.clone();
        let sheet_plan = sheet_plan.clone();
        move |index, action| {
            let _timer = &timer;
            let Some(ui) = weak.upgrade() else { return };
            let (screen, clipboard) = match action.as_str() {
                "save-image" | "save-image-simple" | "save-image-plan" => (false, false),
                "save-screencap" | "save-screencap-simple" | "save-screencap-selection" => {
                    (true, false)
                }
                "copy-image" => (false, true),
                "copy-screencap" | "copy-screencap-simple" | "copy-screencap-selection" => {
                    (true, true)
                }
                _ => return,
            };
            if exporting.load(Ordering::Acquire) {
                ui.set_reader_context_status(text::tr("Another image action is active").into());
                return;
            }
            if action == "save-image" {
                reader_save_image::open_sheet(&app, &ui, &save_sheet, index);
                return;
            }
            // Save image (simple) follows the settings; the sheet's Save runs
            // exactly the source and output chosen there. Copy image keeps the
            // page as the reader has it.
            let plan = match action.as_str() {
                "save-image-simple" => Some(reader_save_image::Plan::simple(
                    crate::capture_settings::preferences(&ui),
                )),
                "save-image-plan" => {
                    let Some((page_id, plan)) = sheet_plan.borrow_mut().take() else {
                        return;
                    };
                    let same_page = app.view().reader.as_ref().is_some_and(|reader| {
                        usize::try_from(index)
                            .ok()
                            .filter(|i| *i < reader.pages.len())
                            .is_some_and(|i| reader.page_id(i) == page_id)
                    });
                    if !same_page {
                        ui.set_reader_context_status(text::tr("Image action cancelled").into());
                        return;
                    }
                    Some(plan)
                }
                _ => None,
            };
            let target = match plan {
                Some(_) => match reader_save_image::Target::of(&app, index) {
                    Some(target) => Some(target),
                    None => {
                        ui.set_reader_context_status(
                            text::tr("Chapter image is unavailable").into(),
                        );
                        return;
                    }
                },
                None => None,
            };
            if action == "save-screencap" || action == "copy-screencap" {
                reader_capture_editor::open(&editor, &app, &ui, clipboard);
                return;
            }
            let selection = if action.ends_with("-selection") {
                let selected = reader_capture_editor::export(&editor, &ui);
                if selected.is_none() {
                    return;
                }
                selected
            } else {
                None
            };
            let selection_ticket = selection.as_ref().map(|(_, _, ticket)| ticket.clone());
            if exporting.swap(true, Ordering::AcqRel) {
                ui.set_reader_context_status(text::tr("Another image action is active").into());
                return;
            }
            // The menu is hidden by now and no busy feedback exists yet, so a
            // deferred Device capture sees the same scene the eager one did.
            let snapshot = screencap
                .borrow_mut()
                .take()
                .map(|(generation, capture, naming)| {
                    let capture = match capture {
                        Ok(FrozenScreencap::Deferred(stamp)) if screen && selection.is_none() => {
                            resolve_deferred_screencap(&ui, &stamp)
                        }
                        other => other,
                    };
                    (generation, capture, naming)
                });
            if selection.is_some() {
                ui.set_capture_editor_busy(true);
            }
            ui.set_reader_context_busy(true);
            ui.set_reader_context_status(text::tr("Preparing image…").into());
            let mut preferences = crate::capture_settings::preferences(&ui);
            if action == "save-screencap-selection" {
                // The editor's Output panel chose this save's format.
                preferences = preferences.with_output(
                    crate::capture_settings::CaptureFormat::try_from(
                        ui.get_capture_editor_format(),
                    )
                    .unwrap_or_default(),
                    ui.get_capture_editor_quality(),
                );
            }
            let naming = if screen {
                None
            } else {
                Some(export_name_position(&app, &ui, index, false))
            };
            let domain = app.services.domain.clone();
            let resolver = resolver.clone();
            let owner = Arc::downgrade(&app);
            let generation = app.generation.load(Ordering::Acquire);
            let cancel = app.cancel.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let input = {
                let view = app.view();
                view.reader.as_ref().and_then(|reader| {
                    usize::try_from(index)
                        .ok()
                        .and_then(|i| reader.pages.get(i))
                        .cloned()
                        .map(|page| (page, reader.source_for(index as usize)))
                })
            };
            // Said after a successful delivery, e.g. a format fallback.
            let notice = Arc::new(Mutex::new(None::<String>));
            let done = {
                let weak = weak.clone();
                let exporting = exporting.clone();
                let app = app.clone();
                let selection_ticket = selection_ticket.clone();
                let notice = notice.clone();
                move |result: Result<()>| {
                    exporting.store(false, Ordering::Release);
                    let _ = weak.on_ui(move |ui| {
                        ui.set_reader_context_busy(false);
                        if selection_ticket
                            .as_ref()
                            .is_some_and(|ticket| !ticket.current())
                        {
                            return;
                        }
                        if selection_ticket.is_some() {
                            ui.set_capture_editor_busy(false);
                            match &result {
                                Ok(()) => {
                                    ui.set_capture_editor_visible(false);
                                    ui.set_capture_editor_image(slint::Image::default());
                                }
                                Err(message) => {
                                    ui.set_capture_editor_error(text::tr(message).into())
                                }
                            }
                        }
                        if app.generation.load(Ordering::Acquire) == generation
                            && ui.get_section() == 6
                        {
                            ui.set_reader_context_status(
                                match result {
                                    Ok(()) => {
                                        let done = text::tr(if clipboard {
                                            "Image copied to clipboard."
                                        } else {
                                            "Image saved."
                                        });
                                        match notice
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner())
                                            .take()
                                        {
                                            Some(notice) => format!("{done} {notice}"),
                                            None => done,
                                        }
                                    }
                                    Err(message) => text::tr(&message),
                                }
                                .into(),
                            );
                        }
                    });
                }
            };
            crate::profiles::spawn(move || {
                let mut final_naming = naming;
                let image = (|| {
                    cancel.check().map_err(error)?;
                    if screen {
                        let (captured_generation, capture, naming) =
                            if let Some((generation, capture, _)) = selection {
                                (
                                    generation,
                                    Ok(FrozenScreencap::Chapter(Box::new(capture))),
                                    Err(text::tr("Capture naming unavailable")),
                                )
                            } else {
                                snapshot
                                    .ok_or_else(|| text::tr("Reader screencap is unavailable"))?
                            };
                        final_naming = Some(naming);
                        if captured_generation != generation {
                            return Err(text::tr("Image action cancelled"));
                        }
                        let capture = match capture? {
                            FrozenScreencap::Device(capture) => capture,
                            FrozenScreencap::Deferred(_) => {
                                return Err(text::tr("Reader screencap is unavailable"));
                            }
                            FrozenScreencap::Chapter(capture) => {
                                let (rendered, naming) = reader_capture_editor::render_capture(
                                    &capture,
                                    &cancel,
                                    selection_ticket.as_ref(),
                                )?;
                                final_naming = Some(Ok(naming));
                                rendered
                            }
                        };
                        crate::reader_export::ExportImage::from_rgba_for_delivery(
                            capture.width,
                            capture.height,
                            capture.pixels,
                            &preferences,
                            clipboard,
                        )
                    } else if let (Some(plan), Some(target)) = (plan, &target) {
                        target.export(&plan, &format!("nova-reader-page-{}", index + 1), &cancel)
                    } else {
                        let (page, source) =
                            input.ok_or_else(|| text::tr("Chapter image is unavailable"))?;
                        let page = page.read(source.as_ref(), &cancel)?;
                        crate::reader_export::ExportImage::from_page(
                            &page,
                            &format!("nova-reader-page-{}", index + 1),
                            &preferences,
                            clipboard,
                        )
                    }
                })();
                match image {
                    Ok(image) if !cancel.is_cancelled() => {
                        *notice.lock().unwrap_or_else(|e| e.into_inner()) = image.notice.clone();
                        let current: crate::reader_export::ExportCurrent = Arc::new(move || {
                            !cancel.is_cancelled()
                                && selection_ticket
                                    .as_ref()
                                    .is_none_or(|ticket| ticket.current())
                                && owner.upgrade().is_some_and(|app| {
                                    app.image_worker_live.load(Ordering::Acquire)
                                        && app.generation.load(Ordering::Acquire) == generation
                                })
                        });
                        let named = (|| {
                            if clipboard {
                                return Ok(crate::reader_export::SaveContext::new(
                                    image.name.clone(),
                                    "",
                                    &preferences,
                                    resolver,
                                    current,
                                ));
                            }
                            let name = final_naming
                                .ok_or_else(|| text::tr("Chapter image is unavailable"))??;
                            let state = domain.snapshot().map_err(error)?;
                            let title = state
                                .series
                                .iter()
                                .find(|series| series.id == name.chapter.series)
                                .map(|series| series.title.as_str())
                                .unwrap_or("Series");
                            let chapter = state
                                .chapters
                                .iter()
                                .find(|chapter| chapter.id == name.chapter);
                            let label = chapter
                                .and_then(|chapter| chapter.number.as_deref())
                                .or_else(|| chapter.map(|chapter| chapter.label.as_str()))
                                .unwrap_or("Unknown");
                            let extension = std::path::Path::new(&image.name)
                                .extension()
                                .and_then(|ext| ext.to_str())
                                .ok_or_else(|| text::tr("Unsupported image export format"))?;
                            let filename = crate::export_names::filename(
                                title,
                                label,
                                name.page,
                                name.source_y,
                                extension,
                            );
                            Ok(crate::reader_export::SaveContext::new(
                                filename,
                                title,
                                &preferences,
                                resolver,
                                current,
                            ))
                        })();
                        match named {
                            Ok(context) => crate::reader_export::deliver_with_context(
                                image, clipboard, context, done,
                            ),
                            Err(message) => done(Err(message)),
                        }
                    }
                    Ok(_) => done(Err(text::tr("Image action cancelled"))),
                    Err(message) => done(Err(message)),
                }
            });
        }
    });
    ui.on_save_image_cancelled({
        let save_sheet = save_sheet.clone();
        move || reader_save_image::cancelled(&save_sheet)
    });
    ui.on_save_image_confirmed({
        let weak = ui.as_weak();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let Some((index, page_id, plan)) = reader_save_image::confirmed(&ui, &save_sheet)
            else {
                ui.set_reader_context_status(text::tr("Image action cancelled").into());
                return;
            };
            *sheet_plan.borrow_mut() = Some((page_id, plan));
            ui.invoke_reader_context_action(index, "save-image-plan".into());
        }
    });
}
