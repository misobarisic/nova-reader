//! Loading the visible pages: requests, retries and the image worker.
use super::*;

pub(super) struct ImageTask {
    pub(super) generation: u64,
    pub(super) index: usize,
}

pub(super) struct ImageCompletion(pub(super) mpsc::SyncSender<()>);

impl Drop for ImageCompletion {
    fn drop(&mut self) {
        let _ = self.0.try_send(());
    }
}

pub(super) fn wait_image_completion<T>(
    pending: &Arc<Mutex<Option<T>>>,
    ack: &mpsc::Receiver<()>,
    current: impl Fn() -> bool,
) -> bool {
    loop {
        match ack.recv_timeout(std::time::Duration::from_millis(50)) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => return true,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if !current() {
                    // A cancelled generation can release queued pixel buffers even
                    // while its UI callback is waiting behind another event.
                    pending.lock().unwrap_or_else(|e| e.into_inner()).take();
                    return false;
                }
            }
        }
    }
}

impl Controller {
    /// Re-queue one page after a transient failure. Only the page that actually
    /// failed is cleared; a page already scrolled out of the request window
    /// stays failed until the reader returns to it.
    pub(super) fn retry_failed_image(
        self: &Arc<Self>,
        ui: &AppWindow,
        index: usize,
        generation: u64,
    ) {
        if self.generation.load(Ordering::Acquire) != generation || ui.get_section() != 6 {
            return;
        }
        let anchor = {
            let mut view = self.view();
            let Some(reader) = view.reader.as_mut() else {
                return;
            };
            if !reader.failed.remove(&index) {
                return;
            }
            reader.image_retry_due.remove(&reader.row_page_id(index));
            reader.requested.remove(&index);
            reader.budget_blocked.remove(&index);
            reader.anchor.page_index
        };
        self.request_images(ui, anchor);
    }

    fn retry_image_identity(
        self: &Arc<Self>,
        ui: &AppWindow,
        identity: &str,
        due: std::time::Instant,
    ) {
        if ui.get_section() != 6 {
            // Pages overview retains this reader; return explicitly rebinds
            // any deadline that elapsed while the reader was suspended.
            return;
        }
        let index = self
            .view()
            .reader
            .as_ref()
            .and_then(|r| r.retry_index(identity, due));
        if let Some(index) = index {
            self.retry_failed_image(ui, index, self.generation.load(Ordering::Acquire));
        }
    }

    pub(super) fn schedule_image_retry(
        self: &Arc<Self>,
        ui: &AppWindow,
        identity: String,
        due: std::time::Instant,
    ) {
        let app = Arc::downgrade(self);
        let weak = ui.as_weak();
        crate::profiles::spawn(move || {
            std::thread::sleep(due.saturating_duration_since(std::time::Instant::now()));
            let _ = weak.on_ui(move |ui| {
                if let Some(app) = app.upgrade() {
                    app.retry_image_identity(&ui, &identity, due);
                }
            });
        });
    }

    pub(super) fn resume_image_retries(self: &Arc<Self>, ui: &AppWindow) {
        let pending = self
            .view()
            .reader
            .as_ref()
            .map(|r| r.image_retry_due.clone())
            .unwrap_or_default();
        for (identity, due) in pending {
            if due <= std::time::Instant::now() {
                self.retry_image_identity(ui, &identity, due);
            }
        }
    }
    pub(super) fn request_images(&self, ui: &AppWindow, index: usize) {
        let generation = self.generation.load(Ordering::Acquire);
        let mut view = self.view();
        if view.section != 6 {
            return;
        }
        let chapter_navigation = view
            .reader
            .as_ref()
            .filter(|reader| reader.desired_anchor != index)
            .map(|reader| {
                let position = view
                    .chapters
                    .iter()
                    .position(|chapter| chapter.id == reader.chapter);
                (
                    position.is_some_and(|i| i > 0),
                    position.is_some_and(|i| i + 1 < view.chapters.len()),
                )
            });
        let Some(reader) = &mut view.reader else {
            return;
        };
        if reader.source.is_some() {
            self.chapter_cache.activate(generation, &reader.chapter);
        }
        if reader.viewport_width <= 0. {
            reader.viewport_width = ui.get_reader_width();
        }
        if reader.viewport_height <= 0. {
            reader.viewport_height = ui.get_reader_viewport_height();
        }
        let index = index.min(reader.pages.len().saturating_sub(1));
        let target_width = Reader::decode_width(
            reader.viewport_width.max(ui.get_reader_width()),
            ui.window().scale_factor(),
        );
        let anchor_changed = reader.desired_anchor != index;
        let width_changed = reader.target_width != target_width;
        if anchor_changed || width_changed {
            reader.budget_blocked.clear();
            reader.desired_anchor = index;
            reader.target_width = target_width;
        }
        let end = reader.visible_end();
        let demand = reader.reverse_target();
        // One page behind, and read-ahead in the scroll direction (about two
        // viewport heights, within the model budget enforced at publication).
        let backwards = reader.continuity_backwards;
        let ahead = reader.read_ahead_pages(if backwards { index } else { end }, backwards);
        let first_desired = demand
            .map(|target| target.min(index))
            .unwrap_or_else(|| index.saturating_sub(if backwards { ahead } else { 1 }));
        let last_desired = if let Some(target) = demand {
            target.max(end)
        } else {
            (end + if backwards { 1 } else { ahead }).min(reader.pages.len() - 1)
        };
        // Scroll ticks within already covered strips do no model, navigation,
        // set-allocation or task work. Visible coverage still gets checked on
        // every tick, including the advance margin before a strip runs out.
        if !anchor_changed
            && !width_changed
            && reader.desired.first() == Some(&first_desired)
            && reader.desired.last() == Some(&last_desired)
            && reader.desired.iter().all(|target| {
                reader.defers_prefetch(*target)
                    || reader.requested.contains(target)
                    || reader.failed.contains(target)
                    || (reader.budget_blocked.contains(target) && !(index..=end).contains(target))
                    || (reader.retained.contains(target)
                        && reader.decoded_widths.get(target).copied().unwrap_or(0)
                            >= reader.quality_width(*target)
                        && !reader.needs_window(*target))
            })
        {
            return;
        }
        // A blocked prefetch becomes eligible as soon as it is visible. Failed
        // network/codec pages remain governed by the explicit Retry action.
        reader
            .budget_blocked
            .retain(|target| !(index..=end).contains(target));
        let mut keep = if let Some(target) = demand {
            (index..=end)
                .chain(std::iter::once(target))
                .chain(reader.navigation_pixel_targets())
                .collect::<BTreeSet<_>>()
        } else {
            (first_desired..=last_desired).collect::<BTreeSet<_>>()
        };
        keep.extend(reader.navigation_pixel_targets());
        reader.desired = keep.clone();
        if let Some((active, cancel)) = self
            .active_image
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            && !keep.contains(active)
        {
            cancel.cancel();
        }
        let model = ui.get_pages();
        for old in 0..model.row_count() {
            if old != index
                && let Some(mut row) = model.row_data(old)
                && row.preview
            {
                reader_progressive::clear_preview(&mut row);
                model.set_row_data(old, row);
            }
        }
        // Pages that left the read-ahead window stay retained, farthest first to
        // go when a completion needs the model budget. Pages decoded for a
        // different width or display recipe are useless and dropped at once, as
        // is everything outside a reverse handoff, whose budgets assume it.
        for old in reader
            .retained
            .difference(&keep)
            .copied()
            .filter(|old| {
                demand.is_some()
                    || reader.decoded_widths.get(old).copied().unwrap_or(0)
                        < reader.quality_width(*old)
            })
            .collect::<Vec<_>>()
        {
            if let Some(mut row) = model.row_data(old) {
                row.image = slint::Image::default();
                row.tiles = ModelRc::default();
                row.loaded = false;
                model.set_row_data(old, row);
            }
            reader.decoded_bytes.remove(&old);
            reader.decoded_widths.remove(&old);
            reader.decoded_windows.remove(&old);
            reader.decoded_responses.remove(&old);
            reader.retained.remove(&old);
        }
        // Visible images precede the one-page prefetch window.
        for target in (index..=end).chain(keep.iter().copied().filter(|i| *i < index || *i > end)) {
            if reader.defers_prefetch(target) {
                continue;
            }
            if !reader.requested.contains(&target)
                && (!reader.retained.contains(&target)
                    || reader.decoded_widths.get(&target).copied().unwrap_or(0)
                        < reader.quality_width(target)
                    || reader.needs_window(target))
                && !reader.failed.contains(&target)
                && !reader.budget_blocked.contains(&target)
            {
                reader.requested.insert(target);
                // Visible work wins over an idle fetch that would delay it.
                if let Some((slot, cancel)) = self
                    .active_image
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_ref()
                    && *slot == reader_band_read_ahead::FETCH_AHEAD_SLOT
                {
                    cancel.cancel();
                }
                let _ = self.images.send(ImageTask {
                    generation,
                    index: target,
                });
            }
        }
        if anchor_changed && let Some((previous, next)) = chapter_navigation {
            ui.set_can_previous(previous);
            ui.set_can_next(next);
        }
    }
    pub(super) fn image_worker(
        app: Weak<Self>,
        receiver: mpsc::Receiver<ImageTask>,
        ui: slint::Weak<AppWindow>,
    ) {
        let mut encoded = EncodedPages::default();
        let mut decoded = reader_engine::DisplayDecoder::default();
        let mut decode_permit = None;
        let mut epoch = u64::MAX;
        let mut limits_epoch = reader_engine::limits_revision();
        // The page the decoder last rendered a window of: the one whose bands
        // are read ahead while idle.
        let mut ahead_page: Option<usize> = None;
        loop {
            if limits_epoch != reader_engine::limits_revision() {
                decoded.clear();
                decode_permit.take();
                encoded = EncodedPages::default();
                limits_epoch = reader_engine::limits_revision();
            }
            // Queued work always goes first. With none, the viewer is idle and
            // the worker spends the time decoding bands the next window shift
            // will need, one band at a time so a new task is never kept waiting.
            let queued = match receiver.try_recv() {
                Ok(task) => Some(task),
                Err(mpsc::TryRecvError::Disconnected) => break,
                Err(mpsc::TryRecvError::Empty) => None,
            };
            let task = match queued.map_or_else(
                || {
                    if Self::read_ahead_step(
                        &app,
                        epoch,
                        &mut ahead_page,
                        &mut encoded,
                        &mut decoded,
                        &mut decode_permit,
                    ) {
                        return Err(None);
                    }
                    #[cfg(test)]
                    reader_handoff_tests::WORKER_IDLE.fetch_add(1, Ordering::AcqRel);
                    receiver
                        .recv_timeout(std::time::Duration::from_millis(250))
                        .map_err(Some)
                },
                Ok,
            ) {
                Ok(task) => task,
                Err(None) => continue,
                Err(Some(mpsc::RecvTimeoutError::Disconnected)) => break,
                Err(Some(mpsc::RecvTimeoutError::Timeout)) => {
                    let Some(owner) = app.upgrade() else {
                        break;
                    };
                    let generation = owner.generation.load(Ordering::Acquire);
                    if !owner.image_worker_live.load(Ordering::Acquire) {
                        break;
                    }
                    let reading = {
                        let view = owner.view();
                        view.section == 6
                            && view.reader.as_ref().is_some_and(|reader| {
                                reader
                                    .source
                                    .as_ref()
                                    .is_none_or(|source| source.availability().is_available())
                            })
                    };
                    if generation != epoch || !reading {
                        decoded.clear();
                        decode_permit.take();
                        encoded = EncodedPages::default();
                        epoch = generation;
                    }
                    continue;
                }
            };
            if task.generation != epoch {
                decoded.clear();
                decode_permit.take();
                encoded = EncodedPages::default();
                epoch = task.generation;
            }
            let Some(app) = app.upgrade() else {
                break;
            };
            if !app.image_worker_live.load(Ordering::Acquire) {
                break;
            }
            if app.generation.load(Ordering::Acquire) != task.generation {
                continue;
            }
            let input = {
                let mut view = app.view();
                if app.generation.load(Ordering::Acquire) != task.generation {
                    continue;
                }
                view.reader.as_mut().and_then(|r| {
                    // A task may have been queued before the visible page's
                    // actual dimensions/window were published. Recheck here,
                    // before fetching or replacing the worker's original.
                    if !r.start_image(task.index) {
                        return None;
                    }
                    r.pages.get(task.index).cloned().map(|p| {
                        (
                            p,
                            r.source_for(task.index),
                            r.owner(task.index).clone(),
                            r.page_id(task.index),
                        )
                    })
                })
            };
            let Some((input, source, chapter, input_id)) = input else {
                continue;
            };
            let cancel = CancelToken::default();
            *app.active_image.lock().unwrap_or_else(|e| e.into_inner()) =
                Some((task.index, cancel.clone()));
            if app.generation.load(Ordering::Acquire) != task.generation {
                cancel.cancel();
            }
            let mut progressive = None;
            let mut limits_revision = reader_engine::limits_revision();
            #[cfg(test)]
            let bands_before = decoded.band_stats();
            let result: Result<_> = reader_engine::with_current_limits(|| {
                limits_revision = reader_engine::current_limits_revision();
                let mut pending_write = None;
                let mut cache_request = None;
                let before_scope = reader_capture_sources::scope(&input, source.as_ref())?;
                let mut fresh_original = false;
                let page = match &input {
                    PageInput::Verified(_) => encoded.read(task.generation, task.index, || {
                        decoded.clear();
                        decode_permit.take();
                        fresh_original = true;
                        input.read(source.as_ref(), &cancel)
                    })?,
                    #[cfg(test)]
                    PageInput::Local { .. } => encoded.read(task.generation, task.index, || {
                        decoded.clear();
                        decode_permit.take();
                        fresh_original = true;
                        input.read(source.as_ref(), &cancel)
                    })?,
                    PageInput::Remote(page) => {
                        let source = source
                            .as_ref()
                            .ok_or_else(|| text::tr("Source unavailable"))?;
                        let weak = Arc::downgrade(&app);
                        let request = app.chapter_cache.prepare(
                            &chapter,
                            page,
                            source,
                            cancel.clone(),
                            Arc::new(move || {
                                weak.upgrade().is_some_and(|owner| {
                                    owner.generation.load(Ordering::Acquire) == task.generation
                                })
                            }),
                        )?;
                        progressive = reader_progressive::Stream::new(
                            &app,
                            ui.clone(),
                            &task,
                            cancel.clone(),
                            request.clone(),
                        );
                        let mut fetched = false;
                        let mut reused = false;
                        let mut load = || {
                            decoded.clear();
                            decode_permit.take();
                            fetched = true;
                            let read =
                                app.chapter_cache.read_with_chunks(&request, &mut |chunk| {
                                    if let Some(stream) = progressive.as_mut() {
                                        stream.feed(chunk, || {
                                            decoded.clear();
                                            decode_permit.take();
                                        });
                                    }
                                })?;
                            // Validate streaming EOF before EncodedPages can
                            // retain a complete-looking but truncated response.
                            if let Some(stream) = progressive.as_mut() {
                                stream.finish()?;
                            }
                            reused = read.from_cache;
                            pending_write = read.pending;
                            Ok(read.page)
                        };
                        let mut page = if let Some(key) = request.memory_key() {
                            encoded.read_scoped(task.generation, task.index, &key, &mut load)?
                        } else {
                            load()?
                        };
                        // Idle fetch-ahead may have fetched this page already; it
                        // is then handled as if this task had fetched it.
                        if !fetched
                            && let Some(ahead) = encoded.take_ahead(task.generation, task.index)
                        {
                            fetched = true;
                            reused = ahead.reused;
                            pending_write = ahead.pending;
                        }
                        if !fetched {
                            reused = true;
                        }
                        if !fetched && request.validate_scope().is_err() {
                            decoded.clear();
                            decode_permit.take();
                            if let Some(stream) = progressive.as_mut() {
                                stream.finish()?;
                            }
                            progressive = reader_progressive::Stream::new(
                                &app,
                                ui.clone(),
                                &task,
                                cancel.clone(),
                                request.clone(),
                            );
                            let read =
                                app.chapter_cache.read_with_chunks(&request, &mut |chunk| {
                                    if let Some(stream) = progressive.as_mut() {
                                        stream.feed(chunk, || {
                                            decoded.clear();
                                            decode_permit.take();
                                        });
                                    }
                                })?;
                            reused = read.from_cache;
                            pending_write = read.pending;
                            page = read.page;
                        }
                        request.validate_active()?;
                        fresh_original = fetched && !reused;
                        app.chapter_cache.touch(&request);
                        cache_request = Some((request, reused));
                        page
                    }
                };
                if let Some(stream) = progressive.as_mut() {
                    stream.finish()?;
                }
                cancel.check().map_err(error)?;
                let after_scope = reader_capture_sources::scope(&input, source.as_ref())?;
                app.capture_originals
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .record(
                        task.generation,
                        task.index,
                        &page,
                        if before_scope == after_scope {
                            before_scope
                        } else {
                            None
                        },
                        fresh_original,
                    );
                let source_dimensions = page
                    .dimensions(reader_engine::current_limits())
                    .map_err(error)?;
                let options = {
                    let view = app.view();
                    view.reader
                        .as_ref()
                        .ok_or_else(|| text::tr("Source unavailable"))?
                        .display_options
                };
                if decode_permit.is_none() {
                    decode_permit = crate::decode_admission::SHARED.acquire(
                        crate::decode_admission::Priority::Viewer,
                        || {
                            !cancel.is_cancelled()
                                && app.generation.load(Ordering::Acquire) == task.generation
                        },
                    );
                    if decode_permit.is_none() {
                        return Err(text::tr("Operation cancelled"));
                    }
                }
                let presentation = decoded
                    .presentation(&page, reader_engine::current_limits(), options)
                    .map_err(error)?;
                let dimensions = presentation.effective;
                {
                    let mut view = app.view();
                    if app.generation.load(Ordering::Acquire) != task.generation
                        || cancel.is_cancelled()
                    {
                        return Err(text::tr("Operation cancelled"));
                    }
                    if let Some(reader) = view.reader.as_mut() {
                        record_task_presentation(
                            reader,
                            app.generation.load(Ordering::Acquire),
                            &task,
                            (&chapter, &input_id),
                            options,
                            presentation,
                        )?;
                    }
                }
                let (display_width, (start, end), budget) = {
                    let view = app.view();
                    if app.generation.load(Ordering::Acquire) != task.generation
                        || cancel.is_cancelled()
                    {
                        return Err(text::tr("Operation cancelled"));
                    }
                    let reader = view
                        .reader
                        .as_ref()
                        .ok_or_else(|| text::tr("Source unavailable"))?;
                    task_window_request(
                        reader,
                        app.generation.load(Ordering::Acquire),
                        &task,
                        dimensions,
                    )?
                };
                let native_bytes =
                    u64::from(source_dimensions.width) * u64::from(source_dimensions.height) * 4;
                let copy_budget = (reader_engine::current_limits()
                    .max_decoded_bytes
                    .saturating_sub(native_bytes)
                    / 2) as usize;
                let response = page.downgrade();
                let reuse = {
                    let view = app.view();
                    view.reader.as_ref().and_then(|reader| {
                        same_response(reader.decoded_responses.get(&task.index), &response)
                            .then(|| reader.decoded_windows.get(&task.index).copied())
                            .flatten()
                    })
                };
                #[cfg(test)]
                reader_handoff_tests::DECODE_LOG
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push((Arc::as_ptr(&app) as usize, task.index));
                // Surviving strips keep their images, so render only the strips
                // entering the window, straight into their upload buffers.
                let (plan, prepared) = decoded
                    .render_window_tiles(
                        &page,
                        reader_engine::current_limits(),
                        display_width,
                        start,
                        end,
                        budget.min(copy_budget),
                        options,
                        |renderer| {
                            prepare_display_tiles(renderer.plan(), reuse, |rect, out| {
                                renderer.render_rect(
                                    rect.top,
                                    rect.height,
                                    rect.left,
                                    rect.width,
                                    out,
                                )
                            })
                        },
                    )
                    .map_err(error)?;
                cancel.check().map_err(error)?;
                let write = pending_write.map(|pending| (pending, page));
                Ok((
                    dimensions,
                    plan,
                    prepared,
                    display_width,
                    write,
                    cache_request,
                    reuse,
                    response,
                    options,
                    presentation,
                ))
            });
            #[cfg(test)]
            reader_handoff_tests::log_bands(&app, task.index, bands_before, &decoded);
            let preview_cleanup = progressive
                .as_ref()
                .map(reader_progressive::Stream::cleanup);
            drop(progressive);
            ahead_page = result.is_ok().then_some(task.index);
            if result.is_err() {
                encoded.discard(task.generation, task.index);
                decoded.clear();
                decode_permit.take();
            }
            let pending = Arc::new(Mutex::new(Some(result)));
            let handed = pending.clone();
            let (finished, ack) = mpsc::sync_channel(1);
            let completion = ImageCompletion(finished);
            let waiting = Arc::downgrade(&app);
            let availability = source.as_ref().map(Source::availability);
            let _ = ui.on_ui(move |ui| {
                let _completion = completion;
                let Some(result) = handed.lock().unwrap_or_else(|e| e.into_inner()).take() else {
                    return;
                };

                if app.generation.load(Ordering::Acquire) != task.generation
                    || reader_engine::limits_revision() != limits_revision
                {
                    return;
                }
                let model = ui.get_pages();
                let Some(mut row) = model.row_data(task.index) else {
                    return;
                };
                let mut view = app.view();
                let Some(reader) = &mut view.reader else {
                    return;
                };
                if reader.pages.get(task.index).is_none()
                    || reader.owner(task.index) != &chapter
                    || reader.page_id(task.index) != input_id
                {
                    return;
                }
                reader.requested.remove(&task.index);
                if !reader.desired.contains(&task.index) {
                    return;
                }
                let mut loaded = false;
                let mut geometry_updated = false;
                let mut image_retries = Vec::new();
                match result {
                    Ok((
                        dimensions,
                        plan,
                        prepared,
                        display_width,
                        write,
                        cache_request,
                        reuse,
                        response,
                        options,
                        presentation,
                    )) => {
                        if reader.display_options != options {
                            let current = reader.anchor.page_index;
                            drop(view);
                            app.request_images(&ui, current);
                            return;
                        }
                        if cache_request.as_ref().is_some_and(|(request, reused)| {
                            request.validate_for_publication(*reused).is_err()
                        }) {
                            let current = reader.anchor.page_index;
                            drop(view);
                            app.request_images(&ui, current);
                            return;
                        }
                        if !reader.accepts_window(task.index, dimensions, plan) {
                            let current = reader.anchor.page_index;
                            drop(view);
                            app.request_images(&ui, current);
                            return;
                        }
                        // A scroll/source transition may have evicted the old
                        // strips while this completion was being prepared.
                        // Retry from current state without blanking visible art.
                        if reuse.is_some_and(|previous| {
                            reader.decoded_windows.get(&task.index) != Some(&previous)
                                || !same_response(
                                    reader.decoded_responses.get(&task.index),
                                    &response,
                                )
                        }) {
                            reader.decoded_responses.remove(&task.index);
                            let current = reader.anchor.page_index;
                            drop(view);
                            app.request_images(&ui, current);
                            return;
                        }
                        let mut used = reader.retained_bytes_without(task.index);
                        let visible = reader.anchor.page_index..=reader.visible_end();
                        {
                            // Visible work may reclaim any non-visible page.
                            // Read-ahead only reclaims pages outside the
                            // read-ahead window, never nearer prefetch.
                            let urgent = visible.contains(&task.index);
                            let mut victims = reader
                                .retained
                                .iter()
                                .copied()
                                .filter(|i| {
                                    *i != task.index
                                        && !visible.contains(i)
                                        && (urgent || !reader.desired.contains(i))
                                })
                                .collect::<Vec<_>>();
                            victims.sort_by_key(|i| {
                                (
                                    reader.desired.contains(i),
                                    std::cmp::Reverse(i.abs_diff(task.index)),
                                )
                            });
                            for victim in victims {
                                if used.saturating_add(plan.byte_len()) <= READER_MODEL_BYTES {
                                    break;
                                }
                                used = used.saturating_sub(
                                    reader.decoded_bytes.remove(&victim).unwrap_or(0),
                                );
                                reader.retained.remove(&victim);
                                reader.decoded_widths.remove(&victim);
                                reader.decoded_windows.remove(&victim);
                                reader.decoded_responses.remove(&victim);
                                if reader.desired.contains(&victim) {
                                    reader.budget_blocked.insert(victim);
                                }
                                if let Some(mut old) = model.row_data(victim) {
                                    old.tiles = ModelRc::default();
                                    old.image = slint::Image::default();
                                    old.loaded = false;
                                    model.set_row_data(victim, old);
                                }
                            }
                        }
                        if used.saturating_add(plan.byte_len()) > READER_MODEL_BYTES {
                            if reader.reverse_target() != Some(task.index) {
                                reader.budget_blocked.insert(task.index);
                            } else {
                                let current = reader.anchor.page_index;
                                drop(view);
                                app.request_images(&ui, current);
                            }
                            return;
                        }
                        let previous = reader.decoded_windows.get(&task.index).copied();
                        let Some(tiles) = reconcile_display_tiles(&row.tiles, previous, prepared)
                        else {
                            reader.decoded_responses.remove(&task.index);
                            let current = reader.anchor.page_index;
                            drop(view);
                            app.request_images(&ui, current);
                            return;
                        };
                        loaded = true;
                        let geometry_changed =
                            reader.native_dimensions.get(&task.index) != Some(&dimensions);
                        let parent_changed =
                            !row.loaded || !row.error.is_empty() || row.tiles != tiles;
                        reader.decoded_bytes.insert(task.index, plan.byte_len());
                        reader.decoded_widths.insert(task.index, display_width);
                        reader.decoded_windows.insert(task.index, plan);
                        reader.decoded_responses.insert(task.index, response);
                        reader.native_dimensions.insert(task.index, dimensions);
                        reader.presentations.insert(task.index, presentation);
                        reader.budget_blocked.remove(&task.index);
                        if geometry_changed {
                            reader.budget_blocked.clear();
                        }
                        row.tiles = tiles;
                        row.loaded = true;
                        row.preview = false;
                        reader.image_retries.remove(&task.index);
                        reader
                            .image_retry_due
                            .remove(&reader.row_page_id(task.index));
                        if reader
                            .progressive_job
                            .is_some_and(|(index, _)| index == task.index)
                        {
                            reader.progressive_job = None;
                        }
                        row.error = "".into();
                        reader.retained.insert(task.index);
                        if parent_changed {
                            model.set_row_data(task.index, row);
                        }
                        if geometry_changed {
                            reader.ratios[task.index] =
                                dimensions.height as f32 / dimensions.width as f32;
                            let positions = reader.page_positions();
                            for (i, ratio) in reader.ratios.iter().enumerate() {
                                let position = positions[i];
                                if let Some(mut row) = model.row_data(i)
                                    && (row.position != position || row.ratio != *ratio)
                                {
                                    row.position = position;
                                    row.ratio = *ratio;
                                    model.set_row_data(i, row);
                                }
                            }
                            ui.set_total_ratio(reader.total_extent());
                            geometry_updated = true;
                        }
                        if let Some((pending, page)) = write {
                            app.chapter_cache.enqueue(pending, page);
                        }
                    }
                    Err(error) => {
                        reader_progressive::clear_preview(&mut row);
                        model.set_row_data(task.index, row.clone());
                        if cancel.is_cancelled() || error == text::tr("Operation cancelled") {
                            let current = reader.anchor.page_index;
                            drop(view);
                            app.request_images(&ui, current);
                            return;
                        }
                        reader.failed.insert(task.index);
                        row.error = error.into();
                        // Transient source failures retry themselves with
                        // backoff instead of requiring the chapter to reopen.
                        let attempt = usize::from(
                            reader.image_retries.get(&task.index).copied().unwrap_or(0),
                        );
                        if let Some(delay) = image_retry_delay(row.error.as_str(), attempt) {
                            *reader.image_retries.entry(task.index).or_insert(0) += 1;
                            let identity = reader.row_page_id(task.index);
                            let due = std::time::Instant::now() + delay;
                            reader.image_retry_due.insert(identity.clone(), due);
                            image_retries.push((identity, due));
                        }
                        model.set_row_data(task.index, row);
                    }
                }
                drop(view);
                for (identity, due) in image_retries {
                    app.schedule_image_retry(&ui, identity, due);
                }
                if geometry_updated {
                    app.restore_position(&ui);
                }
                let navigating = app
                    .view()
                    .reader
                    .as_ref()
                    .is_some_and(|r| r.chapter_navigation.is_some());
                app.apply_chapter_navigation(&ui);
                let navigation_finished = navigating
                    && app
                        .view()
                        .reader
                        .as_ref()
                        .is_some_and(|r| r.chapter_navigation.is_none());
                if loaded && !navigation_finished {
                    let mode = { app.view().reader.as_ref().map(|r| r.mode) };
                    if mode == Some(ReadingMode::Webtoon) {
                        app.position_internal(
                            &ui,
                            -ui.get_scroll_y(),
                            ui.get_reader_width(),
                            ui.get_reader_viewport_height(),
                            PositionOrigin::Restoration,
                        );
                    } else {
                        let mut view = app.view();
                        if let Some(reader) = &mut view.reader
                            && reader.chapter_navigation.is_none()
                            && reader.completion_eligible
                        {
                            if !reader.collection {
                                reader.completed |= reader.paged_chapter_finished();
                            }
                            let progress = reader.progress_record();
                            view.pending = Some(progress);
                        }
                    }
                }
                // Both new geometry and a terminal visible error can release
                // a waiting reverse handoff. Neither requires another gesture.
                let index = { app.view().reader.as_ref().map(|r| r.anchor.page_index) };
                if let Some(index) = index {
                    app.publish_reader_controls(&ui);
                    app.request_images(&ui, index);
                }
            });
            if !wait_image_completion(&pending, &ack, || {
                waiting.upgrade().is_some_and(|owner| {
                    owner.image_worker_live.load(Ordering::Acquire)
                        && owner.generation.load(Ordering::Acquire) == task.generation
                }) && availability
                    .as_ref()
                    .is_none_or(|guard| guard.is_available())
            }) {
                decoded.clear();
                decode_permit.take();
                encoded = EncodedPages::default();
            }
            if let Some(cleanup) = preview_cleanup {
                cleanup.clear();
            }
        }
    }
}
