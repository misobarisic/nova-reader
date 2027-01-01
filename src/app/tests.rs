use super::*;
#[test]
fn manual_read_flags_preserve_actual_history_and_resume_without_creating_visits() {
    let series = reader_domain::SeriesId::new("fixture", "series");
    let unopened = ChapterId::new(series.clone(), "unopened");
    let visited = ChapterId::new(series, "visited");
    let mut state = reader_domain::ReaderState::default();
    toggle_chapter_read(&mut state, unopened.clone(), 100).unwrap();
    assert!(state.history.is_empty());
    assert!(state.progress[0].completed);
    toggle_chapter_read(&mut state, unopened, 101).unwrap();
    assert!(state.history.is_empty());
    assert!(!state.progress[0].completed);
    let anchor = ResumeAnchor::new("source-page-3", 2, 0.4).unwrap();
    state.set_progress(ReadingProgress {
        chapter: visited.clone(),
        anchor,
        mode: ReadingMode::Webtoon,
        last_read_at: 42,
        completed: false,
    });
    let actual_history = state.history.clone();
    for at in [102, 103] {
        toggle_chapter_read(&mut state, visited.clone(), at).unwrap();
        assert_eq!(
            state.history, actual_history,
            "manual flags cannot reorder actual visits"
        );
        assert!(
            state
                .progress
                .iter()
                .find(|p| p.chapter == visited)
                .unwrap()
                .anchor
                .is_cleared(),
            "read state is not a reading position"
        );
    }
}
#[test]
fn series_read_flags_preserve_other_sources_history_and_resume() {
    let series = reader_domain::SeriesId::new("a", "same");
    let other = reader_domain::SeriesId::new("b", "same");
    let chapter = |series: reader_domain::SeriesId, id: &str| Chapter {
        id: ChapterId::new(series, id),
        title: id.into(),
        label: String::new(),
        number: None,
        volume: None,
        source_order: 0,
        language: None,
        scanlator: None,
        uploaded_at: None,
    };
    let mut state = reader_domain::ReaderState {
        chapters: vec![
            chapter(series.clone(), "one"),
            chapter(series.clone(), "two"),
            chapter(other.clone(), "one"),
        ],
        ..Default::default()
    };
    let anchor = ResumeAnchor::new("actual-page", 3, 0.4).unwrap();
    for source in [&series, &other] {
        state.set_progress(ReadingProgress {
            chapter: ChapterId::new(source.clone(), "one"),
            anchor: anchor.clone(),
            mode: ReadingMode::RightToLeft,
            last_read_at: 10,
            completed: false,
        });
    }
    let history = state.history.clone();
    assert_eq!(
        set_series_read(&mut state, &series, true, 20)
            .unwrap()
            .len(),
        2
    );
    for completed in [true, false] {
        set_series_read(&mut state, &series, completed, 21).unwrap();
        assert_eq!(state.history, history);
        for progress in &state.progress {
            assert_eq!(
                progress.completed,
                progress.chapter.series == series && completed
            );
            if progress.chapter.local_id == "one" {
                if progress.chapter.series == series {
                    assert!(
                        progress.anchor.is_cleared(),
                        "mark-all drops the saved page"
                    );
                } else {
                    assert_eq!(progress.anchor, anchor, "other sources keep their page");
                }
                assert_eq!(progress.mode, ReadingMode::RightToLeft);
            }
        }
    }
}

#[test]
fn clearing_series_positions_preserves_read_state_history_and_other_sources() {
    let series = reader_domain::SeriesId::new("a", "same");
    let other = reader_domain::SeriesId::new("b", "same");
    let mut state = reader_domain::ReaderState::default();
    for (source, chapter, page, completed) in [
        (&series, "one", 4, true),
        (&series, "two", 2, false),
        (&other, "one", 7, false),
    ] {
        state.set_progress(ReadingProgress {
            chapter: ChapterId::new(source.clone(), chapter),
            anchor: ResumeAnchor::new("page", page, 0.25).unwrap(),
            mode: ReadingMode::Webtoon,
            last_read_at: 10,
            completed,
        });
    }
    let history = state.history.clone();
    assert_eq!(reset_series_positions(&mut state, &series, 20).unwrap(), 2);
    for progress in &state.progress {
        if progress.chapter.series == series {
            assert!(progress.anchor.is_cleared());
            assert_eq!(progress.mode, ReadingMode::Webtoon);
        } else {
            assert_eq!(
                progress.anchor.page_index, 7,
                "equally named titles from another source stay untouched"
            );
        }
    }
    assert_eq!(
        state
            .progress
            .iter()
            .map(|p| (p.chapter.local_id.as_str(), p.completed))
            .collect::<Vec<_>>(),
        vec![("one", true), ("two", false), ("one", false)]
    );
    assert_eq!(state.history, history);
    // Already-cleared anchors are a no-op rather than a redundant write.
    assert_eq!(reset_series_positions(&mut state, &series, 21).unwrap(), 0);
}

#[test]
fn installed_adult_source_is_visible_without_toggling() {
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "app::tests::installed_adult_source_child",
        ])
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn transient_image_failures_back_off_and_permanent_ones_do_not() {
    use std::time::Duration;
    for transient in [
        "network request failed: HTTP 500",
        "network request failed: HTTP 503",
        "network request failed: HTTP 408",
        "source rate limited the request",
        "network request failed: error sending request: operation timed out",
        "network request failed: connection reset by peer",
    ] {
        assert!(transient_image_error(transient), "{transient}");
    }
    for permanent in [
        "source resource not found",
        "authentication required",
        "interactive challenge required",
        "source is disabled or unavailable",
        "image exceeds byte limit",
        "decoded image exceeds memory limits",
        "could not decode image",
        "operation cancelled",
        "unsupported image format",
    ] {
        assert!(!transient_image_error(permanent), "{permanent}");
        assert_eq!(image_retry_delay(permanent, 0), None, "{permanent}");
    }
    // Exponential-ish backoff, then the page stays failed for a manual
    // seek/retry rather than hammering the source forever.
    assert_eq!(
        image_retry_delay("network request failed: HTTP 502", 0),
        Some(Duration::from_millis(800))
    );
    assert_eq!(
        image_retry_delay("network request failed: HTTP 502", 3),
        Some(Duration::from_millis(15_000))
    );
    assert_eq!(
        image_retry_delay("network request failed: HTTP 502", 4),
        None
    );
    // Throttling waits much longer than a one-off 5xx.
    assert_eq!(
        image_retry_delay("source rate limited the request", 0),
        Some(Duration::from_millis(4_000))
    );
    // The download queue shares the classifier but has its own budget.
    assert_eq!(
        download_retry_delay("network request failed: HTTP 500", 0),
        Some(Duration::from_millis(2_000))
    );
    assert_eq!(
        download_retry_delay("network request failed: HTTP 500", 2),
        Some(Duration::from_millis(15_000))
    );
    assert_eq!(
        download_retry_delay("network request failed: HTTP 500", 3),
        None
    );
    assert_eq!(download_retry_delay("source resource not found", 0), None);
}

#[test]
fn completed_and_cleared_chapters_have_no_page_marker_or_resume() {
    let chapter = ChapterId::new(reader_domain::SeriesId::new("s", "x"), "c");
    let mut progress = ReadingProgress {
        chapter,
        anchor: ResumeAnchor::new("page-7", 6, 0.5).unwrap(),
        mode: ReadingMode::Webtoon,
        last_read_at: 1,
        completed: false,
    };
    assert_eq!(
        chapter_progress_label(&progress, false).as_deref(),
        Some("Page: 7")
    );
    progress.completed = true;
    assert_eq!(chapter_progress_label(&progress, false), None);
    progress.completed = false;
    progress.anchor = ResumeAnchor::cleared();
    assert_eq!(chapter_progress_label(&progress, false), None);
    assert_eq!(chapter_progress_label(&progress, true), None);

    let mut reader = tall_reader();
    reader.completed = true;
    let saved = reader.progress_record();
    assert!(saved.completed);
    assert!(saved.anchor.is_cleared());
    reader.completed = false;
    assert!(!reader.progress_record().anchor.is_cleared());
}

#[test]
fn retry_requeues_only_the_failed_page_in_the_same_generation() {
    // nova-storage allows one application directory per process; isolate
    // this Controller fixture like the other storage-backed unit tests.
    const CHILD: &str = "READER_IMAGE_RETRY_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "app::tests::retry_requeues_only_the_failed_page_in_the_same_generation",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    let mut reader = tall_reader();
    reader.failed = BTreeSet::from([0]);
    reader.requested = BTreeSet::from([0, 1]);
    reader.budget_blocked = BTreeSet::from([0]);
    ui.set_section(6);
    let (images, _receiver) = mpsc::channel();
    let dir = tempfile::tempdir().unwrap();
    let services = Services::open(&dir.path().join("data")).unwrap();
    let app = Arc::new(Controller {
        progress_checkpoint: crate::progress_checkpoint::ProgressWriter::new(
            services.domain.clone(),
        )
        .unwrap(),
        artwork: crate::artwork::ArtworkLoader::new(
            services.clone(),
            ui.as_weak(),
            dir.path().join("posters"),
        ),
        services,
        chapter_cache: Arc::new(crate::chapter_cache::ChapterCache::new(
            dir.path().join("cache"),
        )),
        capture_originals: Mutex::default(),
        thumbnail_service: OnceLock::new(),
        image_worker_live: AtomicBool::new(false),
        view: Mutex::new(View {
            section: 6,
            reader: Some(reader),
            ..View::default()
        }),
        generation: AtomicU64::new(7),
        cancel: Mutex::default(),
        images,
        download_serial: Mutex::default(),
        active_image: Mutex::default(),
        continuation_work: Default::default(),
        metadata_refresh: Arc::default(),
    });
    // A stale generation never retries the old failure.
    app.retry_failed_image(&ui, 0, 6);
    assert!(app.view().reader.as_ref().unwrap().failed.contains(&0));
    app.retry_failed_image(&ui, 0, 7);
    let reader = app.view();
    let reader = reader.reader.as_ref().unwrap();
    assert!(!reader.failed.contains(&0), "retry clears the hard failure");
    assert!(
        reader.requested.contains(&0),
        "the cleared page is queued again for this generation"
    );
}

#[test]
#[ignore = "isolated process for Nova's single application directory"]
fn installed_adult_source_child() {
    use std::io::{Cursor, Write};
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let services = Services::open(&dir.path().join("data")).unwrap();
    let (images, _receiver) = mpsc::channel();
    let app = Controller {
        progress_checkpoint: crate::progress_checkpoint::ProgressWriter::new(
            services.domain.clone(),
        )
        .unwrap(),
        artwork: crate::artwork::ArtworkLoader::new(
            services.clone(),
            ui.as_weak(),
            dir.path().join("posters"),
        ),
        services,
        chapter_cache: Arc::new(crate::chapter_cache::ChapterCache::new(
            dir.path().join("chapters"),
        )),
        capture_originals: Mutex::default(),
        thumbnail_service: OnceLock::new(),
        image_worker_live: AtomicBool::new(true),
        view: Mutex::new(View {
            section: 3,
            ..View::default()
        }),
        generation: AtomicU64::new(0),
        cancel: Mutex::new(CancelToken::default()),
        images,
        download_serial: Mutex::new(()),
        active_image: Mutex::new(None),
        continuation_work: Default::default(),
        metadata_refresh: Arc::default(),
    };
    let mut manifest: serde_json::Value = serde_json::from_str(include_str!(
        "../../examples/addons/neutral-fixture/manifest.json"
    ))
    .unwrap();
    manifest["nsfw"] = json!(true);
    manifest["assets"] = json!(["icon.png"]);
    manifest["icon"] = json!("icon.png");
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in [
        ("manifest.json", serde_json::to_vec(&manifest).unwrap()),
        (
            "main.js",
            include_bytes!("../../examples/addons/neutral-fixture/main.js").to_vec(),
        ),
        (
            "icon.png",
            include_bytes!("../../crates/reader-sources/tests/fixtures/neutral-icon.png").to_vec(),
        ),
    ] {
        archive
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        archive.write_all(&bytes).unwrap();
    }
    let path = dir.path().join("addon.zip");
    std::fs::write(&path, archive.finish().unwrap().into_inner()).unwrap();
    ui.set_show_adult(true);
    let (descriptor, sources) = app
        .install_sources(path.clone(), ui.get_show_adult())
        .unwrap();
    assert!(descriptor.nsfw && descriptor.enabled);
    app.publish_sources(&ui, sources);
    assert_eq!(ui.get_source_rows().row_count(), 1);
    assert_eq!(
        ui.get_source_rows().row_data(0).unwrap().id,
        "neutral-fixture"
    );
    assert_eq!(ui.get_extensions().row_count(), 1);
    assert_eq!(
        ui.get_extensions().row_data(0).unwrap().icon.size().width,
        64
    );
    assert_eq!(
        ui.get_source_rows().row_data(0).unwrap().icon.size().width,
        64
    );

    crate::source_catalogs::set_enabled("neutral-fixture", "neutral-fixture", false).unwrap();
    assert!(app.sources(true).unwrap().is_empty());
    let settings = catalogue_rows(app.catalogue_choices("neutral-fixture").unwrap());
    assert_eq!(settings.len(), 1);
    assert!(!settings[0].checked);
    assert_eq!(app.services.sources.list().unwrap().len(), 1);
    assert!(app.services.sources.source("neutral-fixture").is_ok());
    assert!(
        crate::source_catalogs::set_enabled("other-package", "neutral-fixture", false).is_err()
    );
    crate::source_catalogs::set_enabled("neutral-fixture", "neutral-fixture", true).unwrap();
    assert_eq!(app.sources(true).unwrap().len(), 1);
    assert!(catalogue_rows(app.catalogue_choices("neutral-fixture").unwrap())[0].checked);

    // Reinstalling with visibility off still updates Extensions, without
    // exposing an adult source in the filtered list.
    ui.set_show_adult(false);
    let (_, sources) = app.install_sources(path, ui.get_show_adult()).unwrap();
    app.publish_sources(&ui, sources);
    assert_eq!(ui.get_source_rows().row_count(), 0);
    assert_eq!(ui.get_extensions().row_count(), 1);
    assert_eq!(
        ui.get_extensions().row_data(0).unwrap().icon.size().width,
        64
    );
}

#[test]
fn export_capture_source_rows_stay_native_across_density_zoom_and_capture_resolution() {
    for density in [1., 1.25, 1.5, 2.75, 3.] {
        for zoom in [0.75, 1., 1.4, 2.] {
            let scale = 392. / 720. * density * zoom;
            let page_height = (25000. * scale) as f32;
            let viewport_y = 24. * density;
            let page_y = (viewport_y - 12480. * scale) as f32;
            assert_eq!(
                export_source_row(f64::from(page_y), f64::from(page_height), viewport_y, 25000),
                12480
            );
        }
    }
    assert_eq!(export_source_row(20., 100., 0., 25000), 0);
    assert_eq!(export_source_row(-200., 100., 0., 25000), 24999);
}
#[test]
fn image_handoff_cancellation_releases_pending_pixels_without_waiting_for_ui() {
    struct Pixels(Arc<AtomicU64>);
    impl Drop for Pixels {
        fn drop(&mut self) {
            self.0.store(0, Ordering::Release);
        }
    }
    let bytes = Arc::new(AtomicU64::new(32 * 1024 * 1024));
    let pending = Arc::new(Mutex::new(Some(Pixels(bytes.clone()))));
    let (sent, ack) = mpsc::sync_channel(1);
    let late_ui = ImageCompletion(sent);
    assert!(!wait_image_completion(&pending, &ack, || false));
    assert_eq!(bytes.load(Ordering::Acquire), 0);
    assert!(pending.lock().unwrap().is_none());
    drop(late_ui); // An abandoned UI callback still acknowledges on Drop.
    assert!(
        ack.recv_timeout(std::time::Duration::from_millis(50))
            .is_ok()
    );
}
#[test]
fn encoded_ram_hits_are_partitioned_by_live_source_context() {
    let mut cache = EncodedPages::default();
    let mut calls = 0;
    let first = cache
        .read_scoped(1, 0, "scope-a", || {
            calls += 1;
            Ok(PageImage::from_encoded(vec![1]))
        })
        .unwrap();
    let again = cache
        .read_scoped(1, 0, "scope-a", || {
            panic!("same authorized context should reuse")
        })
        .unwrap();
    assert!(first.ptr_eq(&again));
    let changed = cache
        .read_scoped(1, 0, "scope-b", || {
            calls += 1;
            Ok(PageImage::from_encoded(vec![2]))
        })
        .unwrap();
    assert_eq!(calls, 2);
    assert_eq!(changed.stored_bytes(), [2]);
    assert!(!first.ptr_eq(&changed));
}
pub(super) fn tall_reader() -> Reader {
    Reader {
        chapter: ChapterId::new(reader_domain::SeriesId::new("fixture", "sharp"), "chapter"),
        source: None,
        pages: (0..2)
            .map(|i| PageInput::Local {
                path: PathBuf::new(),
                id: format!("page-{i}"),
            })
            .collect(),
        ratios: vec![20000. / 720.; 2],
        requested: BTreeSet::new(),
        retained: BTreeSet::new(),
        desired: BTreeSet::new(),
        failed: BTreeSet::new(),
        image_retries: BTreeMap::new(),
        image_retry_due: BTreeMap::new(),
        budget_blocked: BTreeSet::new(),
        desired_anchor: usize::MAX,
        reverse_demand: None,
        window_demand: None,
        chapter_navigation: None,
        decoded_bytes: BTreeMap::new(),
        decoded_widths: BTreeMap::new(),
        decoded_windows: BTreeMap::new(),
        decoded_responses: BTreeMap::new(),
        native_dimensions: BTreeMap::new(),
        progressive_job: None,
        presentations: BTreeMap::new(),
        display_options: reader_engine::DisplayOptions::default(),
        gap_pixels: 0.,
        chapter_boundaries: true,
        preload_epoch: 0,
        segments: Vec::new(),
        preloading: None,
        preload_nonce: 0,
        continuity_backwards: false,
        continuity_failures: BTreeMap::new(),
        continuity_error: None,
        bookmarked_chapters: BTreeSet::new(),
        target_width: 1280,
        viewport_width: 390.,
        viewport_height: 844.,
        anchor: ResumeAnchor::new("page-0", 0, 0.).unwrap(),
        mode: ReadingMode::Webtoon,
        mode_choice: ModeChoice::Automatic,
        automatic_mode: ReadingMode::Webtoon,
        mode_switching: false,
        collection: false,
        completed: false,
        completion_eligible: true,
        anchor_gap: None,
    }
}
#[test]
fn webtoon_scroll_fills_the_screen_with_a_page_still_loading() {
    let mut reader = tall_reader();
    reader.pages.push(PageInput::Local {
        path: PathBuf::new(),
        id: "page-2".into(),
    });
    reader.ratios = vec![2., 5., 1.5];
    let offset = |reader: &Reader, ready: usize| {
        reader.loaded_scroll_offset(9000., 400., 600., |i| i < ready)
    };
    assert_eq!(offset(&reader, 1), reader.page_position(1) * 400.);
    // Its guessed height can be so short that the last page would show.
    reader.ratios[1] = 1.;
    let edge = reader.page_position(2) * 400. - 600. + 48.;
    assert_eq!(offset(&reader, 1), edge.min(reader.page_position(1) * 400.));
    assert_eq!(offset(&reader, 2), edge);
}

#[test]
fn webtoon_scroll_stops_before_unknown_geometry_and_releases_after_loading() {
    let mut reader = tall_reader();
    reader.ratios = vec![2., 1.5];
    assert_eq!(
        reader.loaded_scroll_offset(9000., 400., 600., |_| false),
        0.
    );
    assert_eq!(
        reader.loaded_scroll_offset(9000., 400., 600., |i| i == 0),
        248.
    );
    reader.ratios[1] = 50.;
    assert_eq!(
        reader.loaded_scroll_offset(9000., 400., 600., |i| i == 0),
        248.,
        "a tall incoming page cannot move the admitted anchor"
    );
    assert_eq!(
        reader.loaded_scroll_offset(9000., 400., 600., |_| true),
        9000.
    );
    // Fast reverse scrolling must not enter an unloaded previous page at a
    // guessed fractional offset either; start at its bottom once it loads.
    reader.anchor = ResumeAnchor::new("page-1", 1, 0.).unwrap();
    assert_eq!(
        reader.loaded_scroll_offset(0., 400., 600., |i| i == 1),
        800.
    );
    assert_eq!(reader.loaded_scroll_offset(0., 400., 600., |_| true), 0.);
    // An explicit saved position inside a loading image stays put.
    reader.anchor = ResumeAnchor::new("page-1", 1, 0.5).unwrap();
    let restored = (reader.page_position(1) + reader.ratios[1] * 0.5) * 400.;
    assert_eq!(
        reader.loaded_scroll_offset(90000., 400., 600., |_| false),
        restored
    );
}

#[test]
fn paged_completion_uses_the_final_source_image_and_chapter_local_end() {
    let mut reader = tall_reader();
    reader.completion_eligible = true;
    reader.mode = ReadingMode::LeftToRight;
    reader.anchor = ResumeAnchor::new("page-1", 1, 0.).unwrap();
    let presentation = reader_engine::page_presentation(
        &image::RgbaImage::new(2, 1),
        reader_engine::DisplayOptions {
            split_wide: true,
            ..Default::default()
        },
    )
    .unwrap();
    reader.presentations.insert(1, presentation);
    reader.retained.insert(1);
    reader.decoded_windows.insert(
        1,
        reader_engine::DisplayWindowPlan {
            width: 1,
            full_height: 2,
            first_row: 0,
            rows: 2,
        },
    );
    assert!(
        reader.paged_chapter_finished(),
        "Mihon marks the final source image read on its first split half"
    );
    reader.anchor = ResumeAnchor::new("page-1", 1, 0.5).unwrap();
    assert!(reader.paged_chapter_finished());
    reader.anchor = ResumeAnchor::new("page-0", 0, 0.).unwrap();
    reader.retained.insert(0);
    reader.decoded_windows.insert(
        0,
        reader_engine::DisplayWindowPlan {
            width: 1,
            full_height: 1,
            first_row: 0,
            rows: 1,
        },
    );
    let next = ChapterId::new(reader.chapter.series.clone(), "next");
    reader.segments = vec![
        reader_continuity::ChapterSegment {
            chapter: reader.chapter.clone(),
            title: "First".into(),
            start: 0,
            end: 1,
            source: None,
            completed: false,
        },
        reader_continuity::ChapterSegment {
            chapter: next,
            title: "Next".into(),
            start: 1,
            end: 2,
            source: None,
            completed: false,
        },
    ];
    assert!(
        reader.paged_chapter_finished(),
        "a prefetched chapter cannot postpone completion"
    );
    reader.retained.remove(&0);
    assert!(
        reader.paged_chapter_finished(),
        "Mihon allows a selected loading image to complete a chapter"
    );
}
#[test]
fn webtoon_completion_follows_mihon_visible_image_selection() {
    let mut reader = tall_reader();
    reader.completion_eligible = true;
    reader.viewport_width = 100.;
    reader.viewport_height = 200.;
    reader.ratios = vec![1., 10.];
    reader.anchor = ResumeAnchor::new("page-1", 1, 0.).unwrap();
    assert!(
        !reader.chapter_finished(),
        "a tall image entering at its top is not yet selected by scrolling"
    );
    reader.anchor = ResumeAnchor::new("page-1", 1, 0.01).unwrap();
    assert!(
        reader.chapter_finished(),
        "Mihon selects a tall image once its top passes the viewport top"
    );
    assert!(
        reader.decoded_windows.is_empty(),
        "selection allows loading images, like Mihon"
    );

    let next = ChapterId::new(reader.chapter.series.clone(), "next");
    reader.segments = vec![
        reader_continuity::ChapterSegment {
            chapter: reader.chapter.clone(),
            title: "Current".into(),
            start: 0,
            end: 2,
            source: None,
            completed: false,
        },
        reader_continuity::ChapterSegment {
            chapter: next,
            title: "Next".into(),
            start: 2,
            end: 3,
            source: None,
            completed: false,
        },
    ];
    reader.pages.push(PageInput::Local {
        path: PathBuf::new(),
        id: "next-page".into(),
    });
    reader.ratios.push(10.);
    reader.failed.insert(2);
    assert!(
        reader.chapter_finished(),
        "a retained next chapter cannot postpone completion"
    );
    reader.failed.insert(1);
    assert!(
        !reader.chapter_finished(),
        "an explicitly failed final image cannot finish a chapter"
    );
    reader.failed.remove(&1);
    reader.anchor = ResumeAnchor::new("page-0", 0, 0.).unwrap();
    assert!(
        !reader.chapter_finished(),
        "merely prefetching the final image does not select it"
    );
    reader.ratios[1] = 0.5;
    assert!(
        reader.chapter_finished(),
        "a short final image below the top anchor is selected when its bottom is visible"
    );
    reader.ratios[0] = 10.;
    assert!(
        !reader.chapter_finished(),
        "an offscreen final image does not count"
    );
}

#[test]
fn reader_exit_reconciles_live_completion_before_flushing_pending_progress() {
    // nova-storage has one application directory per process.
    const CHILD: &str = "READER_EXIT_COMPLETION_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "app::tests::reader_exit_reconciles_live_completion_before_flushing_pending_progress",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .output()
                .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let services = Services::open(&dir.path().join("data")).unwrap();
    let chapter = tall_reader().chapter;
    let next = ChapterId::new(chapter.series.clone(), "next");
    services
        .domain
        .update(|state| {
            state.series.push(Series {
                id: chapter.series.clone(),
                title: "Completion fixture".into(),
                publication_status: Default::default(),
                description: String::new(),
                authors: vec![],
                genres: vec![],
                cover_url: None,
                canonical_url: None,
            });
            for id in [chapter.clone(), next.clone()] {
                state.chapters.push(Chapter {
                    id,
                    title: "Chapter".into(),
                    label: "1".into(),
                    number: None,
                    volume: None,
                    source_order: 0,
                    language: None,
                    scanlator: None,
                    uploaded_at: None,
                });
            }
            Ok(())
        })
        .unwrap();
    let (images, _receiver) = mpsc::channel();
    let app = Arc::new(Controller {
        progress_checkpoint: crate::progress_checkpoint::ProgressWriter::new(
            services.domain.clone(),
        )
        .unwrap(),
        artwork: crate::artwork::ArtworkLoader::new(
            services.clone(),
            ui.as_weak(),
            dir.path().join("posters"),
        ),
        services,
        chapter_cache: Arc::new(crate::chapter_cache::ChapterCache::new(
            dir.path().join("cache"),
        )),
        capture_originals: Mutex::default(),
        thumbnail_service: OnceLock::new(),
        image_worker_live: AtomicBool::new(false),
        view: Mutex::default(),
        generation: AtomicU64::new(0),
        cancel: Mutex::default(),
        images,
        download_serial: Mutex::default(),
        active_image: Mutex::default(),
        continuation_work: Default::default(),
        metadata_refresh: Arc::default(),
    });
    for case in 0..25 {
        // Clearing History creates a sync tombstone that intentionally
        // rejects same-second checkpoints for that identity. Each case
        // represents a fresh chapter, not reading after a History clear.
        let chapter = ChapterId::new(chapter.series.clone(), format!("chapter-{case}"));
        let next = ChapterId::new(chapter.series.clone(), format!("next-{case}"));
        app.services
            .domain
            .update(|state| {
                state.progress.clear();
                state.history.clear();
                for id in [chapter.clone(), next.clone()] {
                    let mut metadata = state.chapters[0].clone();
                    metadata.id = id;
                    state.chapters.push(metadata);
                }
                Ok(())
            })
            .unwrap();
        let mut reader = tall_reader();
        reader.chapter = chapter.clone();
        reader.completion_eligible = case != 14;
        reader.mode = match case {
            1 | 12 | 13 | 16 => ReadingMode::RightToLeft,
            2 | 17 => ReadingMode::Vertical,
            7 | 8 | 11 | 18..=20 | 23 | 24 => ReadingMode::Webtoon,
            _ => ReadingMode::LeftToRight,
        };
        reader.viewport_width = 100.;
        reader.viewport_height = 200.;
        reader.ratios = vec![1., 10.];
        reader.retained.insert(1);
        reader.decoded_windows.insert(
            1,
            reader_engine::DisplayWindowPlan {
                width: 1,
                full_height: 100,
                first_row: 0,
                rows: 100,
            },
        );
        let previous = reader.progress_record();
        reader.anchor = ResumeAnchor::new("page-1", 1, 0.).unwrap();
        match case {
            4 | 22 => reader.collection = true,
            5 | 21 => {
                reader.failed.insert(1);
            }
            6 | 15 | 23 => {
                reader.retained.clear();
            }
            8 => {
                reader.anchor = ResumeAnchor::new("page-1", 1, 0.8).unwrap();
                reader.segments = vec![
                    reader_continuity::ChapterSegment {
                        chapter: chapter.clone(),
                        title: "Current".into(),
                        start: 0,
                        end: 2,
                        source: None,
                        completed: false,
                    },
                    reader_continuity::ChapterSegment {
                        chapter: next.clone(),
                        title: "Next".into(),
                        start: 2,
                        end: 3,
                        source: None,
                        completed: false,
                    },
                ];
                reader.pages.push(PageInput::Local {
                    path: PathBuf::new(),
                    id: "next-page".into(),
                });
                reader.ratios.push(10.);
                reader.failed.insert(2);
            }
            10 => {
                reader.completed = true;
            }
            11 => {
                reader.anchor = ResumeAnchor::new("page-1", 1, 0.8).unwrap();
                reader.decoded_windows.get_mut(&1).unwrap().rows = 50;
            }
            12 | 13 | 16 => {
                let presentation = reader_engine::page_presentation(
                    &image::RgbaImage::new(2, 1),
                    reader_engine::DisplayOptions {
                        split_wide: true,
                        ..Default::default()
                    },
                )
                .unwrap();
                reader.presentations.insert(1, presentation);
                if case == 13 {
                    reader.anchor = ResumeAnchor::new("page-1", 1, 0.5).unwrap();
                }
            }
            19 => {
                reader.ratios = vec![1., 0.5];
                reader.anchor = ResumeAnchor::new("page-0", 0, 0.).unwrap();
            }
            20 => {
                reader.ratios = vec![10., 1.];
                reader.anchor = ResumeAnchor::new("page-0", 0, 0.).unwrap();
            }
            _ => {}
        }
        let pending = match case {
            3 | 9 => None,
            // Neutral settlement may move the viewport without permission
            // to replace the last actual reading position.
            14 => Some(previous),
            _ => Some(reader.progress_record()),
        };
        let section = if case == 9 { 23 } else { 6 };
        ui.set_section(section);
        {
            let mut view = app.view();
            view.section = section;
            view.reader = Some(reader);
            view.pending = pending;
        }
        if case >= 15 {
            app.mount_pages(&ui);
            if matches!(case, 18..=20) {
                let rows = ui.get_pages();
                for index in 0..rows.row_count() {
                    let mut row = rows.row_data(index).unwrap();
                    row.loaded = true;
                    rows.set_row_data(index, row);
                }
                // Actual scroll callback: tall image early, short final
                // below the top anchor, or a merely prefetched final image.
                app.position(&ui, if case == 18 { 110. } else { 0. }, 100., 200.);
            } else if case == 24 {
                // Opening/resuming explicitly selects the requested image.
                app.step_page(&ui, 0);
            } else {
                app.reader_seek(&ui, if case == 16 { 0.1 } else { 1. });
            }
            let view = app.view();
            let expected = matches!(case, 15..=19 | 23 | 24);
            assert_eq!(
                view.reader.as_ref().unwrap().completed,
                expected,
                "case {case}: update on selection, before exit"
            );
            assert_eq!(
                view.pending.as_ref().unwrap().completed,
                expected,
                "case {case}: current pending progress"
            );
        }
        // Back saves on a worker; the lifecycle flush waits for it.
        app.navigate(&ui, 4);
        app.flush();
        assert!(app.view().reader.is_none());
        let state = app.services.domain.snapshot().unwrap();
        if case == 9 {
            assert!(state.progress.is_empty(), "Pages must not infer completion");
            assert!(state.history.is_empty(), "Pages must not create history");
            continue;
        }
        assert_eq!(state.progress.len(), 1, "case {case}");
        let saved = &state.progress[0];
        let completed = matches!(case, 0..=3 | 6 | 8 | 10..=13 | 15..=19 | 23 | 24);
        assert_eq!(saved.chapter, chapter, "case {case}: canonical owner");
        assert_eq!(saved.completed, completed, "case {case}");
        assert_eq!(saved.anchor.is_cleared(), completed, "case {case}");
        assert_eq!(state.history.len(), 1, "case {case}");
    }
}

#[test]
fn native_width_windows_follow_each_mode_density_and_zoom() {
    let dimensions = reader_engine::PageDimensions {
        width: 720,
        height: 20000,
    };
    let mut reader = tall_reader();
    for mode in [
        ReadingMode::Webtoon,
        ReadingMode::LeftToRight,
        ReadingMode::RightToLeft,
        ReadingMode::Vertical,
    ] {
        reader.mode = mode;
        for dpr in [1., 1.25, 1.5, 2.75, 3.] {
            for zoom in [0.75, 1., 1.5, 3.] {
                reader.viewport_width = if mode == ReadingMode::Webtoon {
                    (390_f32 * zoom).min(1100.)
                } else {
                    390_f32 * zoom
                };
                reader.target_width = Reader::decode_width(reader.viewport_width, dpr);
                let before = reader.anchor.clone();
                let (width, (start, end), budget) = reader.window_request(0, dimensions).unwrap();
                let plan =
                    reader_engine::plan_display_window(dimensions, width, start, end, budget)
                        .unwrap();
                assert_eq!(plan.width, width.min(720));
                if mode == ReadingMode::Webtoon && reader.viewport_width * dpr >= 720. {
                    assert_eq!(plan.width, 720);
                }
                if mode != ReadingMode::Webtoon {
                    assert!(width <= reader.target_width.min(dimensions.width));
                    let desired = reader.target_width.min(dimensions.width);
                    if reader_engine::plan_display_window(dimensions, desired, start, end, budget)
                        .is_ok()
                    {
                        assert_eq!(width, desired);
                    }
                }
                assert!(plan.covers(start, end));
                assert!(plan.byte_len() <= reader.window_budget());
                assert!(
                    READER_MODEL_BYTES + plan.byte_len() <= 64 * 1024 * 1024,
                    "replacement headroom must include old+new buffers"
                );
                assert_eq!(reader.anchor, before);
            }
        }
    }
    // Unknown source dimensions must not request a whole tall page on the
    // first load: actual probed ratio determines the visible row span.
    reader = tall_reader();
    reader.ratios = vec![1.5; 2];
    let (width, (start, end), budget) = reader.window_request(0, dimensions).unwrap();
    assert!(end < 0.1);
    assert_eq!(width, 1280);
    assert_eq!(
        reader_engine::plan_display_window(dimensions, width, start, end, budget)
            .unwrap()
            .width,
        720
    );
}
#[test]
fn paged_initial_detail_keeps_webtoon_columns_when_height_limited_and_caps_memory() {
    let mut reader = tall_reader();
    for mode in [
        ReadingMode::LeftToRight,
        ReadingMode::RightToLeft,
        ReadingMode::Vertical,
    ] {
        reader.mode = mode;
        for (logical_width, height, density, dimensions) in [
            (
                390.,
                844.,
                2.75,
                reader_engine::PageDimensions {
                    width: 1920,
                    height: 5760,
                },
            ),
            (
                1100.,
                780.,
                1.,
                reader_engine::PageDimensions {
                    width: 1920,
                    height: 2880,
                },
            ),
        ] {
            reader.viewport_width = logical_width;
            reader.viewport_height = height;
            reader.target_width = Reader::decode_width(logical_width, density);
            reader.ratios[0] = dimensions.height as f32 / dimensions.width as f32;
            let (width, (start, end), budget) = reader.window_request(0, dimensions).unwrap();
            assert_eq!(width, reader.target_width.min(dimensions.width));
            // Chapter metadata can queue its first image before the
            // conditional Flickable publishes a nonzero height. That
            // startup ordering must not install a final 128px texture.
            reader.viewport_height = 0.;
            assert_eq!(reader.window_request(0, dimensions).unwrap().0, width);
            reader.viewport_height = height;
            let fitted_width = height / (dimensions.height as f32 / dimensions.width as f32);
            assert!(
                fitted_width < logical_width,
                "fixture must exercise the previously reduced paged target"
            );
            assert!(width > Reader::decode_width(fitted_width, density));
            let plan =
                reader_engine::plan_display_window(dimensions, width, start, end, budget).unwrap();
            assert!(plan.byte_len() <= READER_MODEL_BYTES);
            reader.native_dimensions.insert(0, dimensions);
            assert_eq!(
                reader.quality_width(0),
                width,
                "retained detail must not retry the same bounded target"
            );
        }
        let dimensions = reader_engine::PageDimensions {
            width: 1920,
            height: 5760,
        };
        reader.target_width = 4096;
        let (width, (start, end), budget) = reader.window_request(0, dimensions).unwrap();
        assert!(width < 1920);
        assert!(reader_engine::plan_display_window(dimensions, width, start, end, budget).is_ok());
        assert!(
            reader_engine::plan_display_window(dimensions, width + 1, start, end, budget).is_err()
        );
    }
}

#[test]
fn paged_neighbor_previews_cover_every_row_within_the_existing_model_budget() {
    let dimensions = reader_engine::PageDimensions {
        width: 720,
        height: 20000,
    };
    let mut reader = tall_reader();
    for mode in [
        ReadingMode::LeftToRight,
        ReadingMode::RightToLeft,
        ReadingMode::Vertical,
    ] {
        reader.mode = mode;
        let (width, (start, end), budget) = reader.window_request(1, dimensions).unwrap();
        assert_eq!((start, end), (0., 1.));
        let plan =
            reader_engine::plan_display_window(dimensions, width, start, end, budget).unwrap();
        assert_eq!(plan.first_row, 0);
        assert_eq!(
            plan.rows, plan.full_height,
            "a loaded neighbor cannot hide an uncaptured lower strip"
        );
        assert!(plan.byte_len() <= READER_MODEL_BYTES);
        reader.native_dimensions.insert(1, dimensions);
        assert_eq!(reader.quality_width(1), width);
        reader.decoded_windows.insert(1, plan);
        assert!(!reader.needs_window(1));
    }
}

#[test]
fn windows_refresh_before_exhaustion_and_partial_pages_cannot_complete() {
    let dimensions = reader_engine::PageDimensions {
        width: 720,
        height: 20000,
    };
    let mut reader = tall_reader();
    let (width, (start, end), budget) = reader.window_request(0, dimensions).unwrap();
    let first = reader_engine::plan_display_window(dimensions, width, start, end, budget).unwrap();
    reader.retained.insert(0);
    reader.decoded_windows.insert(0, first);
    reader.decoded_bytes.insert(0, first.byte_len());
    assert!(reader.has_visible_pixels(0));
    assert!(!reader.needs_window(0));
    let visible_rows = (end * 20000.).ceil() as u32;
    reader.anchor = ResumeAnchor::new(
        "page-0",
        0,
        f64::from(first.first_row + first.rows - visible_rows - 256) / 20000.,
    )
    .unwrap();
    assert!(reader.has_visible_pixels(0));
    assert!(
        reader.needs_window(0),
        "request ahead while old pixels still cover viewport"
    );
    for offset in [0.8, 0.1, 0.95, 0.0] {
        reader.anchor = ResumeAnchor::new("page-0", 0, offset).unwrap();
        let (width, (start, end), budget) = reader.window_request(0, dimensions).unwrap();
        let next =
            reader_engine::plan_display_window(dimensions, width, start, end, budget).unwrap();
        reader.decoded_windows.insert(0, next);
        reader.decoded_bytes.insert(0, next.byte_len());
        assert!(reader.has_visible_pixels(0));
        assert!(!reader.needs_window(0));
    }
    reader.retained.insert(1);
    reader.decoded_windows.insert(1, first);
    reader.anchor = ResumeAnchor::new("page-1", 1, 0.99).unwrap();
    assert!(
        !reader.has_visible_pixels(1),
        "old top window is not a read bottom window"
    );
    let (width, (start, end), budget) = reader.window_request(1, dimensions).unwrap();
    let bottom = reader_engine::plan_display_window(dimensions, width, start, end, budget).unwrap();
    reader.decoded_windows.insert(1, bottom);
    assert!(reader.has_visible_pixels(1));
    reader.anchor = ResumeAnchor::new("page-0", 0, 0.98).unwrap();
    assert_eq!(reader.visible_end(), 1);
    let mut total = 0;
    for index in 0..2 {
        let (w, (a, b), budget) = reader.window_request(index, dimensions).unwrap();
        total += reader_engine::plan_display_window(dimensions, w, a, b, budget)
            .unwrap()
            .byte_len();
    }
    assert!(
        total <= READER_MODEL_BYTES,
        "both visible pages must fit together"
    );
}
#[test]
fn long_visible_window_defers_already_queued_prefetch_until_final_window() {
    let mut reader = tall_reader();
    reader.ratios[0] = 25000. / 720.;
    reader.desired.extend([0, 1]);
    reader.requested.extend([0, 1]);
    // Both tasks are initially queued before dimensions are known.
    assert!(!reader.defers_prefetch(1));
    let dimensions = reader_engine::PageDimensions {
        width: 720,
        height: 25000,
    };
    let (width, (start, end), budget) = reader.window_request(0, dimensions).unwrap();
    let plan = reader_engine::plan_display_window(dimensions, width, start, end, budget).unwrap();
    assert!(plan.first_row + plan.rows < plan.full_height);
    reader.decoded_windows.insert(0, plan);
    reader.retained.insert(0);
    reader.requested.remove(&0);
    assert!(reader.defers_prefetch(1));
    assert!(!reader.defers_prefetch(0), "visible work is never delayed");
    assert!(
        !reader.start_image(1),
        "the queued worker task must recheck after publication"
    );
    assert!(
        !reader.requested.contains(&1),
        "a suppressed task must not leave a stuck request marker"
    );
    assert!(
        reader.defers_prefetch(1),
        "ordinary scroll ticks intentionally skip this target"
    );
    // Its last admitted window enables normal prefetch before the next page
    // becomes visible, without replacing the long page's display strips.
    reader.anchor = ResumeAnchor::new("page-0", 0, 0.9).unwrap();
    let (width, (start, end), budget) = reader.window_request(0, dimensions).unwrap();
    let last = reader_engine::plan_display_window(dimensions, width, start, end, budget).unwrap();
    assert_eq!(reader.visible_end(), 0);
    assert_eq!(last.first_row + last.rows, last.full_height);
    reader.decoded_windows.insert(0, last);
    assert!(!reader.defers_prefetch(1));
    reader.requested.insert(1);
    assert!(reader.start_image(1));
    // The reported 719×3500 page fits its admitted window, so its usual
    // next-page prefetch stays active from the start.
    reader.anchor = ResumeAnchor::new("page-0", 0, 0.).unwrap();
    reader.ratios[0] = 3500. / 719.;
    let short = reader_engine::PageDimensions {
        width: 719,
        height: 3500,
    };
    let (width, (start, end), budget) = reader.window_request(0, short).unwrap();
    let plan = reader_engine::plan_display_window(short, width, start, end, budget).unwrap();
    assert_eq!(plan.rows, plan.full_height);
    reader.decoded_windows.insert(0, plan);
    assert!(!reader.defers_prefetch(1));
    assert!(reader.start_image(1));
}

#[test]
fn stale_generation_and_shorter_reader_cannot_plan_old_page() {
    let mut reader = tall_reader();
    reader.pages.truncate(1);
    reader.ratios.truncate(1);
    let dimensions = reader_engine::PageDimensions {
        width: 720,
        height: 20000,
    };
    assert!(
        task_window_request(
            &reader,
            2,
            &ImageTask {
                generation: 1,
                index: 0
            },
            dimensions
        )
        .is_err()
    );
    assert!(
        task_window_request(
            &reader,
            2,
            &ImageTask {
                generation: 2,
                index: 19
            },
            dimensions
        )
        .is_err()
    );
    assert!(
        task_window_request(
            &reader,
            2,
            &ImageTask {
                generation: 2,
                index: 0
            },
            dimensions
        )
        .is_ok()
    );
}
#[test]
fn moving_windows_reuse_encoded_source_bytes_and_generation_invalidates_cache() {
    let mut cache = EncodedPages::default();
    let mut requests = 0;
    for _ in [0.0, 0.4, 0.8, 0.1, 0.0] {
        let bytes = cache
            .read(1, 0, || {
                requests += 1;
                Ok(PageImage::from_encoded(vec![7; 1000]))
            })
            .unwrap();
        assert_eq!(bytes.stored_bytes()[0], 7);
    }
    assert_eq!(requests, 1, "window movement must not refetch source bytes");
    cache
        .read(1, 1, || {
            requests += 1;
            Ok(PageImage::from_encoded(vec![9; 1000]))
        })
        .unwrap();
    cache
        .read(1, 0, || {
            requests += 1;
            Ok(PageImage::from_encoded(vec![7; 1000]))
        })
        .unwrap();
    assert_eq!(requests, 2);
    cache
        .read(2, 0, || {
            requests += 1;
            Ok(PageImage::from_encoded(vec![8; 1000]))
        })
        .unwrap();
    assert_eq!(requests, 3);
    assert!(cache.bytes <= 32 * 1024 * 1024);
}
#[test]
fn slow_scrolling_720_by_25000_retains_overlapping_tiles_and_model_delegates() {
    use i_slint_core::model::{ModelChangeListener, ModelChangeListenerContainer};
    use std::{cell::Cell, pin::Pin};
    #[derive(Default)]
    struct Changes {
        changed: Cell<usize>,
        added: Cell<usize>,
        removed: Cell<usize>,
        reset: Cell<usize>,
        current_count: Cell<usize>,
        high_water: Cell<usize>,
    }
    impl ModelChangeListener for Changes {
        fn row_changed(self: Pin<&Self>, _: usize) {
            self.changed.set(self.changed.get() + 1);
        }
        fn row_added(self: Pin<&Self>, _: usize, count: usize) {
            self.added.set(self.added.get() + count);
            self.current_count.set(self.current_count.get() + count);
            self.high_water
                .set(self.high_water.get().max(self.current_count.get()));
        }
        fn row_removed(self: Pin<&Self>, _: usize, count: usize) {
            self.removed.set(self.removed.get() + count);
            self.current_count.set(self.current_count.get() - count);
        }
        fn reset(self: Pin<&Self>) {
            self.reset.set(self.reset.get() + 1);
        }
    }
    let changes = Box::pin(ModelChangeListenerContainer::<Changes>::default());
    let model = ModelRc::new(VecModel::<TileRow>::default());
    model
        .model_tracker()
        .attach_peer(changes.as_ref().model_peer());
    let dimensions = reader_engine::PageDimensions {
        width: 720,
        height: 25000,
    };
    let budget = READER_MODEL_BYTES.min(
        (reader_engine::DecodeLimits::default().max_decoded_bytes as usize - 720 * 25000 * 4) / 2,
    );
    let mut previous: Option<reader_engine::DisplayWindowPlan> = None;
    let mut refreshed = 0;
    let tight_budget = 1602 * 720 * 4;
    let cases = (0usize..23400)
        .step_by(64)
        .map(|first| (first, budget, true))
        .chain(
            (0usize..23400)
                .step_by(64)
                .rev()
                .map(|first| (first, budget, true)),
        )
        .chain([20000, 1000, 23000, 3000].map(|first| (first, budget, false)))
        .chain([3010, 3074, 3138, 4010, 4074, 3010].map(|first| (first, tight_budget, false)));
    for (first, current_budget, incremental) in cases {
        let start = first as f64 / 25000.;
        let end = (first + 1600) as f64 / 25000.;
        if previous.is_some_and(|plan| {
            plan.covers_with_margin(start, end) && plan.byte_len() <= current_budget
        }) {
            continue;
        }
        let plan = reader_engine::plan_display_window(dimensions, 1280, start, end, current_budget)
            .unwrap();
        assert_eq!(plan.width, 720);
        assert!(plan.covers(start, end));
        assert!(plan.byte_len() <= current_budget);
        if current_budget == tight_budget {
            assert!(
                plan.first_row % reader_engine::DISPLAY_TILE_ROWS != 0
                    || plan.rows < reader_engine::DISPLAY_TILE_ROWS,
                "exercise budget-limited partial strip edges"
            );
        }
        let mut pixels = vec![255; plan.byte_len()];
        for row in 0..plan.rows {
            let index = row as usize * 720 * 4;
            pixels[index] = ((plan.first_row + row) % 251) as u8;
        }
        let old = previous
            .map(tile_rects)
            .unwrap_or_default()
            .into_iter()
            .zip(model.iter().map(|row| row.image))
            .collect::<BTreeMap<_, _>>();
        let prepared = prepare_display_tiles_from_pixels(
            &pixels,
            720,
            plan.rows,
            plan.first_row,
            plan.full_height,
            previous,
        );
        let entering = prepared.iter().filter(|tile| tile.pixels.is_some()).count();
        if incremental && previous.is_some() {
            assert!(
                entering
                    <= (reader_engine::DISPLAY_TILE_ROWS / reader_engine::DISPLAY_UPLOAD_ROWS)
                        as usize,
                "slow scroll must upload only its entering strip"
            );
        }
        let keys = tile_rects(plan);
        let leaving = old.keys().filter(|key| !keys.contains(key)).count();
        let added_before = changes.added.get();
        let removed_before = changes.removed.get();
        let row_limit = model.row_count().max(keys.len());
        changes.high_water.set(model.row_count());
        let updated = reconcile_display_tiles(&model, previous, prepared).unwrap();
        assert!(
            changes.high_water.get() <= row_limit,
            "drop outgoing strips before adding new ones, including reverse scroll and jumps"
        );
        assert_eq!(changes.current_count.get(), keys.len());
        assert_eq!(updated, model, "keep the repeated model identity");
        assert_eq!(changes.added.get() - added_before, entering);
        assert_eq!(changes.removed.get() - removed_before, leaving);
        assert_eq!(
            changes.changed.get(),
            0,
            "overlap delegates must not be rebound"
        );
        assert_eq!(
            changes.reset.get(),
            0,
            "never reset the repeated tile model"
        );
        for (key, row) in keys.iter().zip(model.iter()) {
            let buffer = row.image.to_rgba8().unwrap();
            assert_eq!(buffer.as_bytes()[0], (key.top % 251) as u8);
            if let Some(old) = old.get(key) {
                assert_eq!(row.image, *old);
                assert_eq!(
                    buffer.as_bytes().as_ptr(),
                    old.to_rgba8().unwrap().as_bytes().as_ptr(),
                    "keep the exact pixel allocation for overlap"
                );
            }
        }
        assert_eq!(
            model
                .iter()
                .map(|row| row.image.size().width as usize * row.image.size().height as usize * 4)
                .sum::<usize>(),
            plan.byte_len()
        );
        previous = Some(plan);
        refreshed += 1;
    }
    assert!(
        refreshed >= 8,
        "exercise repeated slow-scroll window transitions"
    );
    let source = PageImage::from_encoded(vec![1]);
    let identity = source.downgrade();
    assert!(same_response(Some(&identity), &identity));
    let replacement = PageImage::from_encoded(vec![1]);
    assert!(
        !same_response(Some(&identity), &replacement.downgrade()),
        "same bytes in a new response must not reuse old tiles"
    );
    let plan = previous.unwrap();
    let prepared = prepare_display_tiles_from_pixels(
        &vec![255; plan.byte_len()],
        plan.width,
        plan.rows,
        plan.first_row,
        plan.full_height,
        previous,
    );
    assert!(
        reconcile_display_tiles(&ModelRc::default(), previous, prepared).is_none(),
        "reject evicted backing tiles before changing the model"
    );
    assert!(
        model.row_count() > 0,
        "a rejected completion must leave existing art intact"
    );
}

#[test]
fn upload_rects_partition_windows_on_a_grid_shared_by_overlapping_windows() {
    let plan = |first_row, rows| reader_engine::DisplayWindowPlan {
        width: 1080,
        full_height: 40_000,
        first_row,
        rows,
    };
    let upload = reader_engine::DISPLAY_UPLOAD_ROWS;
    let mut seen = BTreeMap::<u32, TileRect>::new();
    // Aligned strips, an unaligned tight-budget window and the page tail.
    for (first, rows) in [
        (0, 6144),
        (2048, 6144),
        (4096, 6144),
        (1000, 1602),
        (37_952, 2048),
        (39_999, 1),
    ] {
        let window = plan(first, rows);
        let rects = tile_rects(window);
        let mut next = first;
        for rect in &rects {
            assert_eq!(rect.top, next, "rects must be contiguous");
            assert!(rect.height >= 1 && rect.height <= upload);
            assert_eq!((rect.left, rect.width), (0, 1080));
            // Only the first/last rect of an unaligned window may be partial.
            if rect.top % upload == 0 && rect.top + upload <= first + rows {
                assert_eq!(rect.height, upload);
            }
            assert!(
                (rect.top / upload + 1) * upload >= rect.top + rect.height,
                "no rect crosses the upload grid"
            );
            if (first % reader_engine::DISPLAY_TILE_ROWS == 0)
                && (rows % reader_engine::DISPLAY_TILE_ROWS == 0)
            {
                // Aligned windows share byte-identical rects where they overlap.
                if let Some(old) = seen.insert(rect.top, *rect) {
                    assert_eq!(old, *rect);
                }
            }
            next += rect.height;
        }
        assert_eq!(next, first + rows, "rects must cover the window exactly");
        // The largest single upload shrank from a 2,048-row strip.
        assert!(
            rects
                .iter()
                .all(|rect| rect.width * rect.height * 4 <= 1080 * upload * 4)
        );
    }
    // An aligned one-strip shift enters exactly one strip's worth of rects.
    let (before, after) = (tile_rects(plan(0, 6144)), tile_rects(plan(2048, 6144)));
    let entering = after.iter().filter(|rect| !before.contains(rect)).count();
    assert_eq!(entering as u32, reader_engine::DISPLAY_TILE_ROWS / upload);
}

#[test]
fn horizontal_tiles_preserve_source_pixels_and_partial_row_coordinates() {
    let image = image::RgbaImage::from_fn(5000, 8, |x, y| {
        image::Rgba([(x % 251) as u8, (x / 251) as u8, y as u8, 255])
    });
    let tiles = display_window_tiles(image.as_raw(), 5000, 8, 5000, 20000);
    assert_eq!(tiles.len(), 3);
    for (index, tile) in tiles.iter().enumerate() {
        assert!(
            tile.image.size().width <= 2048
                && tile.image.size().height <= reader_engine::DISPLAY_UPLOAD_ROWS
        );
        assert_eq!(tile.offset, 0.25);
        assert_eq!(tile.bottom, 5008. / 20000.);
        let pixels = tile.image.to_rgba8().unwrap();
        for y in 0..8 {
            for x in [0, pixels.width() - 1] {
                let pixel = pixels.as_slice()[(y * pixels.width() + x) as usize];
                let expected = image.get_pixel(index as u32 * 2048 + x, y);
                assert_eq!([pixel.r, pixel.g, pixel.b, pixel.a], expected.0);
            }
        }
    }
    assert_eq!(tiles[0].left, 0.);
    assert_eq!(tiles.last().unwrap().right, 1.);
    for pair in tiles.windows(2) {
        assert_eq!(pair[0].right, pair[1].left);
    }
}

#[test]
fn entry_category_membership_persists_without_changing_other_sources_or_progress() {
    const MODE: &str = "READER_ENTRY_MEMBERSHIP_MODE";
    const DIRECTORY: &str = "READER_ENTRY_MEMBERSHIP_DIRECTORY";
    if let Ok(mode) = std::env::var(MODE) {
        let store = reader_domain::DomainStore::open(std::path::Path::new(
            &std::env::var(DIRECTORY).unwrap(),
        ))
        .unwrap();
        let first = reader_domain::SeriesId::new("source-a", "same");
        let second = reader_domain::SeriesId::new("source-b", "same");
        if mode == "write" {
            store
                .update(|state| {
                    state.categories = vec![
                        reader_domain::Category {
                            id: "favorite-id".into(),
                            name: "Favorites".into(),
                        },
                        reader_domain::Category {
                            id: "other-id".into(),
                            name: "Other".into(),
                        },
                    ];
                    for id in [&first, &second] {
                        state.series.push(Series {
                            publication_status: Default::default(),
                            id: id.clone(),
                            title: "Shared title".into(),
                            description: String::new(),
                            authors: vec![],
                            genres: vec![],
                            cover_url: None,
                            canonical_url: None,
                        });
                        update_entry_membership(state, id, "add")?;
                    }
                    state.library[1].categories.insert("other-id".into());
                    state.library[1].bookmarked = true;
                    state.library[1].preferences = Some(reader_domain::ReaderPreferences {
                        gap_pixels: 17,
                        ..Default::default()
                    });
                    state.chapters.push(Chapter {
                        id: ChapterId::new(first.clone(), "chapter"),
                        title: "Chapter".into(),
                        label: "1".into(),
                        number: Some("1".into()),
                        volume: None,
                        source_order: 0,
                        language: None,
                        scanlator: None,
                        uploaded_at: None,
                    });
                    state.progress.push(ReadingProgress {
                        chapter: ChapterId::new(first.clone(), "chapter"),
                        anchor: ResumeAnchor::new("page", 0, 0.25)?,
                        mode: ReadingMode::Webtoon,
                        last_read_at: 7,
                        completed: true,
                    });
                    Ok(())
                })
                .unwrap();
            for action in [
                "category:favorite-id",
                "category:favorite-id",
                "remove",
                "add",
                "category:favorite-id",
            ] {
                store
                    .update(|state| update_entry_membership(state, &first, action))
                    .unwrap();
            }
            let original = store.snapshot().unwrap();
            for code in [6, 5, 7, 2, 1, 0, 7] {
                store
                    .update(|state| {
                        update_entry_membership(state, &first, &format!("status:{code}"))
                    })
                    .unwrap();
            }
            let after = store.snapshot().unwrap();
            assert_eq!(after.progress, original.progress);
            assert_eq!(after.history, original.history);
            assert_eq!(
                after.library.iter().find(|entry| entry.series == second),
                original.library.iter().find(|entry| entry.series == second)
            );
            let before = store.snapshot().unwrap();
            assert!(
                store
                    .update(|state| update_entry_membership(state, &first, "category:missing-id"))
                    .is_err()
            );
            assert_eq!(store.snapshot().unwrap(), before);
        }
        assert_eq!(
            store
                .snapshot()
                .unwrap()
                .library
                .iter()
                .find(|entry| entry.series == first)
                .unwrap()
                .reading_status,
            reader_domain::ReadingStatus::Completed
        );
        assert_eq!(
            store
                .snapshot()
                .unwrap()
                .library
                .iter()
                .find(|entry| entry.series == second)
                .unwrap()
                .reading_status,
            reader_domain::ReadingStatus::Auto
        );
        let snapshot = store.snapshot().unwrap();
        let first = snapshot
            .library
            .iter()
            .find(|entry| entry.series == first)
            .unwrap();
        let second = snapshot
            .library
            .iter()
            .find(|entry| entry.series == second)
            .unwrap();
        assert_eq!(first.categories, BTreeSet::from(["favorite-id".into()]));
        assert_eq!(second.categories, BTreeSet::from(["other-id".into()]));
        assert!(second.bookmarked);
        assert_eq!(second.preferences.as_ref().unwrap().gap_pixels, 17);
        assert_eq!(snapshot.progress.len(), 1);
        assert!(snapshot.progress[0].completed);
        assert_eq!(snapshot.progress[0].last_read_at, 7);
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    for mode in ["write", "reload"] {
        let output=std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact","app::tests::entry_category_membership_persists_without_changing_other_sources_or_progress","--nocapture"])
                .env(MODE,mode).env(DIRECTORY,directory.path()).output().unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn continue_label_and_action_share_the_actual_resume_target() {
    let series = reader_domain::SeriesId::new("fixture", "series");
    let chapters = (0..3)
        .map(|i| Chapter {
            id: ChapterId::new(series.clone(), format!("chapter-{i}")),
            title: format!("Story chapter {i}"),
            label: String::new(),
            number: Some(if i == 2 {
                "106.1".into()
            } else {
                i.to_string()
            }),
            volume: None,
            source_order: i,
            language: None,
            scanlator: None,
            uploaded_at: None,
        })
        .collect::<Vec<_>>();
    let mut progress = vec![];
    assert_eq!(
        resume_action_label(&chapters, &progress, false),
        "Start chapter 0"
    );
    assert_eq!(resume_action_label(&[], &progress, false), "Start reading");
    assert_eq!(
        resume_chapter(&chapters, &progress).unwrap().id,
        chapters[0].id
    );
    for (i, completed, last_read_at) in [(0, true, 20), (1, false, 10), (2, false, 30)] {
        progress.push(ReadingProgress {
            chapter: chapters[i].id.clone(),
            // A real saved page zero is still a valid Continue position.
            anchor: ResumeAnchor::new(format!("page-{i}"), 0, 0.).unwrap(),
            mode: ReadingMode::Webtoon,
            last_read_at,
            completed,
        });
    }
    let target = resume_chapter(&chapters, &progress).unwrap();
    assert_eq!(target.id, chapters[2].id);
    assert_eq!(resume_label(target), "106.1");
    assert_eq!(
        resume_action_label(&chapters, &progress, false),
        "Continue chapter 106.1"
    );
    // Manual unread/reset can be newer than real reading without creating
    // a saved position or stealing the Continue action.
    progress[1].anchor = ResumeAnchor::cleared();
    progress[1].last_read_at = 999;
    assert_eq!(
        resume_chapter(&chapters, &progress).unwrap().id,
        chapters[2].id
    );
    assert_eq!(
        resume_action_label(&chapters, &progress, false),
        "Continue chapter 106.1"
    );
    progress[2].completed = true;
    progress[2].anchor = ResumeAnchor::cleared();
    assert_eq!(
        resume_chapter(&chapters, &progress).unwrap().id,
        chapters[1].id
    );
    assert_eq!(
        resume_action_label(&chapters, &progress, false),
        "Continue chapter 1"
    );
    progress[1].completed = true;
    assert_eq!(
        resume_chapter(&chapters, &progress).unwrap().id,
        chapters[0].id
    );
    assert_eq!(
        resume_action_label(&chapters, &progress, false),
        "Read again"
    );
    for record in &mut progress {
        record.completed = false;
        record.anchor = ResumeAnchor::cleared();
    }
    assert_eq!(
        resume_action_label(&chapters, &progress, false),
        "Start chapter 0"
    );
    progress[0].anchor = ResumeAnchor::default();
    assert_eq!(
        resume_action_label(&chapters, &progress, false),
        "Start chapter 0"
    );
    assert_eq!(
        resume_action_label(&chapters[..1], &progress, true),
        "Continue"
    );
    assert_eq!(
        resume_action_label(&chapters, &progress, true),
        "Continue chapter 0"
    );
}

#[test]
fn start_reading_opens_chapter_one_on_newest_first_sources() {
    let series = reader_domain::SeriesId::new("fixture", "series");
    // Newest-first source: chapter 3 is listed first.
    let chapters = [("3", 0), ("2", 1), ("1", 2)].map(|(number, source_order)| Chapter {
        id: ChapterId::new(series.clone(), format!("chapter-{number}")),
        title: format!("Chapter {number}"),
        label: String::new(),
        number: Some(number.into()),
        volume: None,
        source_order,
        language: None,
        scanlator: None,
        uploaded_at: None,
    });
    let target = resume_chapter(&chapters, &[]).unwrap();
    assert_eq!(target.number.as_deref(), Some("1"));
}

fn plain_series(source: &str, id: &str) -> Series {
    Series {
        publication_status: Default::default(),
        id: reader_domain::SeriesId::new(source, id),
        title: id.into(),
        description: String::new(),
        authors: vec![],
        genres: vec![],
        cover_url: None,
        canonical_url: None,
    }
}
fn library_entry(series: &Series) -> reader_domain::LibraryEntry {
    reader_domain::LibraryEntry {
        reading_status: Default::default(),
        series: series.id.clone(),
        categories: BTreeSet::new(),
        preferences: None,
        bookmarked: false,
        added_at: 1,
    }
}
#[test]
fn refresh_skips_local_imports_and_disabled_addons() {
    let local = plain_series("local", "imported");
    let remote = plain_series("fixture.en", "remote");
    let off = plain_series("off.en", "hidden");
    let state = reader_domain::ReaderState {
        library: [&local, &remote, &off].map(library_entry).to_vec(),
        series: vec![local.clone(), remote.clone(), off.clone()],
        ..Default::default()
    };
    // A library holding only an imported entry has nothing to refresh, so
    // no failure can be reported for it.
    let only_local = reader_domain::ReaderState {
        library: vec![library_entry(&local)],
        series: vec![local],
        ..Default::default()
    };
    assert!(refreshable_series(&only_local, &[]).is_empty());
    let refreshed = refreshable_series(&state, &["off".into()]);
    assert_eq!(refreshed.len(), 1);
    assert_eq!(refreshed[0].id, remote.id);
}
#[test]
fn chapter_counts_are_computed_per_series_in_one_pass() {
    let a = reader_domain::SeriesId::new("s", "a");
    let b = reader_domain::SeriesId::new("s", "b");
    let chapter = |series: &reader_domain::SeriesId, id: &str| Chapter {
        id: ChapterId::new(series.clone(), id),
        title: id.into(),
        label: String::new(),
        number: None,
        volume: None,
        source_order: 0,
        language: None,
        scanlator: None,
        uploaded_at: None,
    };
    let chapters = [chapter(&a, "1"), chapter(&a, "2"), chapter(&b, "1")];
    let progress = [
        ReadingProgress {
            chapter: chapters[0].id.clone(),
            anchor: ResumeAnchor::cleared(),
            mode: ReadingMode::Webtoon,
            last_read_at: 1,
            completed: true,
        },
        ReadingProgress {
            chapter: chapters[2].id.clone(),
            anchor: ResumeAnchor::cleared(),
            mode: ReadingMode::Webtoon,
            last_read_at: 1,
            completed: false,
        },
    ];
    let counts = series_chapter_counts(&chapters, &progress);
    assert_eq!(counts[&a], (2, 1));
    assert_eq!(counts[&b], (1, 1));
    assert!(!counts.contains_key(&reader_domain::SeriesId::new("s", "none")));
}
#[test]
fn pagination_uses_applied_filters_not_the_unapplied_draft() {
    let mut view = View {
        source_filters: crate::source_filters::FilterSet::parse(json!({"filters":[{
            "id":"genre", "type":"select", "options":[
                {"label":"All", "value":""}, {"label":"Adventure", "value":"adventure"},
                {"label":"Drama", "value":"drama"}
            ]
        }]}))
        .unwrap(),
        filters_active: true,
        ..Default::default()
    };
    let key = view.source_filters.rows()[0].key.to_string();
    assert!(view.source_filters.select(&key, 1));
    apply_source_filters(&mut view);
    // Editing the open panel afterwards must not change the next page.
    assert!(view.source_filters.select(&key, 2));
    assert_eq!(
        applied_browse_filters(&view),
        json!({"genre":"adventure"}),
        "next page keeps the applied filters"
    );
    view.filters_active = false;
    assert_eq!(applied_browse_filters(&view), json!({}));
}
fn choice(id: &str, package: &str) -> Choice {
    Choice {
        package: package.into(),
        id: id.into(),
        name: id.into(),
        enabled: true,
        filters: false,
        language: "en".into(),
        latest: false,
        ..Default::default()
    }
}
#[test]
fn hiding_a_catalogue_keeps_the_browsed_source_selected() {
    let mut view = View {
        choices: vec![choice("a.one", "a"), choice("a.two", "a"), choice("b", "b")],
        selected: 2,
        ..Default::default()
    };
    assert!(hide_choice(&mut view, "a.one"));
    assert_eq!(view.choices[view.selected].id, "b");
    // Hiding the browsed catalogue itself reports that it is gone.
    assert!(!hide_choice(&mut view, "b"));
    assert_eq!(view.selected, 0);
    assert!(view.saved_catalogue.is_none());
}
#[test]
fn one_malformed_package_does_not_hide_the_other_sources() {
    let good = package_choices(
        "good",
        "Good",
        "en",
        true,
        &[json!({"id":"good.en","language":"en","operations":["browse"]})],
    )
    .unwrap();
    assert_eq!(good[0].id, "good.en");
    assert!(good[0].latest);
    assert!(
        package_choices("evil", "Evil", "en", true, &[json!({"id":"good.en"})]).is_err(),
        "an addon cannot claim another addon's identity"
    );
    let disabled = package_choices("off", "Off", "en", false, &[]).unwrap();
    assert_eq!(disabled[0].name, "Off (disabled)");
}
#[test]
fn empty_secret_submit_keeps_the_stored_secret() {
    let directory = tempfile::tempdir().unwrap();
    let sources = reader_sources::SourceRegistry::open(directory.path()).unwrap();
    let manifest = json!({"formatVersion":2,"contract":"nova-reader1","api":"^1.0","id":"fixture","name":"Fixture","version":"1.0.0","language":"en","entry":"main.js","permissions":{"domains":[]},"configuration":[{"key":"token","name":"Token","kind":"secret","default":""},{"key":"label","name":"Label","kind":"text","default":"x"}],"capabilities":["browse"]});
    let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in [
        ("manifest.json", serde_json::to_vec(&manifest).unwrap()),
        ("main.js", b"globalThis.source = {};".to_vec()),
    ] {
        archive
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut archive, &bytes).unwrap();
    }
    sources
        .install_zip(&archive.finish().unwrap().into_inner())
        .unwrap();
    assert!(save_setting(&sources, "fixture", "token", "secret-value").unwrap());
    assert_eq!(sources.settings_secrets("fixture").unwrap()["token"], true);
    // Pressing Enter in the untouched, empty secret field changes nothing.
    assert!(!save_setting(&sources, "fixture", "token", "").unwrap());
    assert_eq!(sources.settings_secrets("fixture").unwrap()["token"], true);
    // Public text fields may still be cleared.
    assert!(save_setting(&sources, "fixture", "label", "").unwrap());
}

#[test]
fn clamped_page_steps_do_not_count_as_movement() {
    // Previous on page 0 and Next on the last page clamp in place.
    assert!(!step_moves(0, false, 0, 0.));
    assert!(!step_moves(9, false, 9, 0.));
    assert!(!step_moves(9, true, 9, 0.5));
    assert!(step_moves(0, false, 1, 0.));
    // Moving between the halves of one split page is movement.
    assert!(step_moves(3, false, 3, 0.5));
    assert!(step_moves(3, true, 3, 0.));
}

#[test]
fn batched_page_positions_are_bit_identical_to_page_position() {
    let mut reader = tall_reader();
    let count = 300;
    reader.pages = (0..count)
        .map(|i| PageInput::Local {
            path: PathBuf::new(),
            id: format!("page-{i}"),
        })
        .collect();
    reader.ratios = (0..count)
        .map(|i| 0.37 + (i * 7919 % 113) as f32 / 17.)
        .collect();
    reader.segments = (0..3)
        .map(|n| reader_continuity::ChapterSegment {
            chapter: ChapterId::new(
                reader_domain::SeriesId::new("fixture", "sharp"),
                format!("chapter-{n}"),
            ),
            title: format!("Chapter {n}"),
            start: n * 100,
            end: (n + 1) * 100,
            source: None,
            completed: false,
        })
        .collect();
    for (mode, gap, boundaries, width) in [
        (ReadingMode::Webtoon, 0., true, 512.),
        (ReadingMode::Webtoon, 16., true, 387.5),
        (ReadingMode::Webtoon, 16., false, 0.),
        (ReadingMode::Webtoon, 3.3, true, 1.),
        (ReadingMode::LeftToRight, 16., true, 512.),
    ] {
        reader.mode = mode;
        reader.gap_pixels = gap;
        reader.chapter_boundaries = boundaries;
        reader.viewport_width = width;
        let batched = reader.page_positions();
        assert_eq!(batched.len(), count);
        for (i, position) in batched.iter().enumerate() {
            assert_eq!(position.to_bits(), reader.page_position(i).to_bits());
        }
    }
    reader.ratios.clear();
    assert!(reader.page_positions().is_empty());
    // The O(n) pass is what keeps a dimensions update cheap in long chapters.
    reader.ratios = vec![1.5; count];
    reader.mode = ReadingMode::Webtoon;
    reader.gap_pixels = 16.;
    reader.chapter_boundaries = true;
    reader.viewport_width = 512.;
    let started = std::time::Instant::now();
    for _ in 0..200 {
        std::hint::black_box(reader.page_positions_unchecked());
    }
    let batched = started.elapsed().as_secs_f64() * 1e6 / 200.;
    let started = std::time::Instant::now();
    for _ in 0..200 {
        std::hint::black_box(
            (0..count)
                .map(|i| reader.page_position(i))
                .collect::<Vec<_>>(),
        );
    }
    let each = started.elapsed().as_secs_f64() * 1e6 / 200.;
    tracing::warn!("page_positions_us batched={batched:.1} per_page={each:.1}");
}

#[test]
fn direct_tile_rendering_matches_copying_a_full_window_and_skips_mounted_strips() {
    let source = image::RgbaImage::from_fn(300, 9000, |x, y| {
        image::Rgba([(x * 7 + y) as u8, (x + y * 3) as u8, (y / 5) as u8, 255])
    });
    let mut png = std::io::Cursor::new(Vec::new());
    source.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let bytes = Arc::new(png.into_inner());
    let limits = reader_engine::DecodeLimits::default();
    let options = reader_engine::DisplayOptions::default();
    let mut decoder = reader_engine::DisplayDecoder::default();
    let mut previous = None;
    for (width, start) in [(300, 0.1), (212, 0.1), (212, 0.3), (212, 0.5)] {
        let window = decoder
            .decode_window_with_options(
                &bytes,
                limits,
                width,
                start,
                start + 0.05,
                1 << 26,
                options,
            )
            .unwrap();
        let copied = prepare_display_tiles_from_pixels(
            window.image.as_raw(),
            window.image.width(),
            window.image.height(),
            window.plan.first_row,
            window.plan.full_height,
            previous,
        );
        let mut rendered_rects = 0;
        let (plan, direct) = decoder
            .render_window_tiles(
                &bytes,
                limits,
                width,
                start,
                start + 0.05,
                1 << 26,
                options,
                |r| {
                    prepare_display_tiles(r.plan(), previous, |rect, out| {
                        rendered_rects += 1;
                        r.render_rect(rect.top, rect.height, rect.left, rect.width, out)
                    })
                },
            )
            .unwrap();
        assert_eq!(plan, window.plan);
        assert_eq!(copied.len(), direct.len());
        let entering = direct.iter().filter(|tile| tile.pixels.is_some()).count();
        assert_eq!(
            rendered_rects, entering,
            "mounted strips must not be rendered"
        );
        for (a, b) in copied.iter().zip(&direct) {
            assert_eq!(a.rect, b.rect);
            assert_eq!(
                a.pixels.as_ref().map(|p| p.as_bytes().to_vec()),
                b.pixels.as_ref().map(|p| p.as_bytes().to_vec())
            );
        }
        previous = Some(plan);
    }
}

#[test]
fn logical_reflow_visible_window_and_tall_textures() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(516., 700.));
    let dir = tempfile::tempdir().unwrap();
    let (images, _receiver) = mpsc::channel();
    let chapter = ChapterId::new(reader_domain::SeriesId::new("fixture", "series"), "chapter");
    let reader = Reader {
        chapter,
        source: None,
        pages: (0..20)
            .map(|i| PageInput::Local {
                path: PathBuf::new(),
                id: format!("stable-{i}"),
            })
            .collect(),
        ratios: vec![0.1; 20],
        requested: BTreeSet::new(),
        retained: BTreeSet::new(),
        desired: BTreeSet::new(),
        failed: BTreeSet::new(),
        image_retries: BTreeMap::new(),
        image_retry_due: BTreeMap::new(),
        budget_blocked: BTreeSet::new(),
        desired_anchor: usize::MAX,
        reverse_demand: None,
        window_demand: None,
        chapter_navigation: None,
        decoded_bytes: BTreeMap::new(),
        decoded_widths: BTreeMap::new(),
        decoded_windows: BTreeMap::new(),
        decoded_responses: BTreeMap::new(),
        native_dimensions: BTreeMap::new(),
        progressive_job: None,
        presentations: BTreeMap::new(),
        display_options: reader_engine::DisplayOptions::default(),
        gap_pixels: 0.,
        chapter_boundaries: true,
        preload_epoch: 0,
        segments: Vec::new(),
        preloading: None,
        preload_nonce: 0,
        continuity_backwards: false,
        continuity_failures: BTreeMap::new(),
        continuity_error: None,
        bookmarked_chapters: BTreeSet::new(),
        target_width: 0,
        viewport_width: 500.,
        viewport_height: 500.,
        anchor: ResumeAnchor::new("stable-2", 2, 0.375).unwrap(),
        mode: ReadingMode::Webtoon,
        mode_choice: ModeChoice::Automatic,
        automatic_mode: ReadingMode::Webtoon,
        mode_switching: false,
        collection: false,
        completed: false,
        completion_eligible: false,
        anchor_gap: None,
    };
    let services = Services::open(&dir.path().join("data")).unwrap();
    let app = Arc::new(Controller {
        progress_checkpoint: crate::progress_checkpoint::ProgressWriter::new(
            services.domain.clone(),
        )
        .unwrap(),
        artwork: crate::artwork::ArtworkLoader::new(
            services.clone(),
            ui.as_weak(),
            dir.path().join("cache").join("posters"),
        ),
        services,
        chapter_cache: Arc::new(crate::chapter_cache::ChapterCache::new(
            dir.path().join("cache/viewed-chapters"),
        )),
        capture_originals: Mutex::default(),
        thumbnail_service: OnceLock::new(),
        image_worker_live: AtomicBool::new(true),
        view: Mutex::new(View {
            reader: Some(reader),
            section: 6,
            ..View::default()
        }),
        generation: AtomicU64::new(1),
        cancel: Mutex::new(CancelToken::default()),
        images,
        download_serial: Mutex::new(()),
        active_image: Mutex::new(None),
        continuation_work: Default::default(),
        metadata_refresh: Arc::default(),
    });
    // A direct History/Updates chapter open has no mounted detail hero.
    // Its OSD and capture folder must use the active series identity.
    let active_series = app.view().reader.as_ref().unwrap().chapter.series.clone();
    app.view().series = Some(Series {
        publication_status: Default::default(),
        id: active_series,
        title: "Current reader series".into(),
        description: String::new(),
        authors: vec![],
        genres: vec![],
        cover_url: None,
        canonical_url: None,
    });
    ui.set_series_title("Stale detail title".into());
    app.render(&ui);
    assert_eq!(ui.get_series_title(), "Current reader series");
    assert_eq!(
        reader_series_title(&app.view()),
        Some("Current reader series")
    );
    app.view().series.as_mut().unwrap().id.local_id = "another-series".into();
    assert_eq!(reader_series_title(&app.view()), None);
    app.view().series.as_mut().unwrap().id.local_id = "series".into();
    app.mount_pages(&ui);
    let before = app.view().reader.as_ref().unwrap().anchor.clone();
    ui.set_zoom(2.);
    app.reflow(&ui, ui.get_reader_width(), 500.);
    assert_eq!(app.view().reader.as_ref().unwrap().anchor, before);
    let expected = (0.2 + 0.1 * 0.375) * ui.get_reader_width();
    assert!((-ui.get_scroll_y() - expected).abs() < 0.01);
    app.position(&ui, 0., 500., 500.); // stale pixels from the old layout
    assert_eq!(app.view().reader.as_ref().unwrap().anchor, before);
    ui.set_zoom(1.);
    app.reflow(&ui, 500., 500.);
    // Reset deliberately: ordinary scrolling now stops at unloaded images.
    app.reader_seek(&ui, 0.);
    app.position(&ui, 0., 500., 500.);
    let mut view = app.view();
    let reader = view.reader.as_mut().unwrap();
    assert!(reader.desired.contains(&9));
    assert!(reader.desired.contains(&10)); // prefetch after ten visible pages
    assert!(!reader.completed); // unloaded placeholders cannot complete
    reader.failed.insert(0);
    reader.requested.clear();
    drop(view);
    app.request_images(&ui, 0);
    assert!(!app.view().reader.as_ref().unwrap().requested.contains(&0));

    assert_eq!(Reader::decode_width(500., 1.), 512);
    assert_eq!(Reader::decode_width(501., 1.), 512);
    assert_eq!(Reader::decode_width(500., 2.), 1024);
    assert_eq!(Reader::decode_width(1100., 3.), 3328);

    // A low-resolution preview must upgrade at the same anchor, in every
    // reading mode, even when the earlier decode completes after reflow.
    for mode in [
        ReadingMode::Webtoon,
        ReadingMode::LeftToRight,
        ReadingMode::RightToLeft,
        ReadingMode::Vertical,
    ] {
        let before = {
            let mut view = app.view();
            let reader = view.reader.as_mut().unwrap();
            reader.mode = mode;
            reader.failed.clear();
            reader.requested.clear();
            reader.retained.insert(0);
            reader.decoded_widths.insert(0, 128);
            reader.decoded_bytes.insert(0, 128 * 100 * 4);
            reader.anchor.clone()
        };
        app.reflow(&ui, 500., 500.);
        {
            let mut view = app.view();
            let reader = view.reader.as_mut().unwrap();
            assert_eq!(reader.anchor, before);
            assert!(reader.retained.contains(&0)); // keep the preview
            assert!(reader.requested.contains(&0));
            // Finish an in-flight request for the old width. Completion
            // rechecks the window after removing the requested marker.
            reader.requested.remove(&0);
            reader.decoded_widths.insert(0, 128);
        }
        app.request_images(&ui, 0);
        assert!(app.view().reader.as_ref().unwrap().requested.contains(&0));
        {
            let mut view = app.view();
            let reader = view.reader.as_mut().unwrap();
            reader.requested.remove(&0);
            reader.decoded_widths.insert(0, reader.target_width);
            // A source can remain 128px wide despite satisfying the full
            // requested quality; actual texture size must not retry it.
        }
        app.request_images(&ui, 0);
        app.request_images(&ui, 0);
        assert!(!app.view().reader.as_ref().unwrap().requested.contains(&0));
        app.reflow(&ui, 1000., 500.);
        assert!(app.view().reader.as_ref().unwrap().requested.contains(&0));
        {
            let mut view = app.view();
            let reader = view.reader.as_mut().unwrap();
            reader.requested.remove(&0);
            reader.decoded_widths.insert(0, reader.target_width);
        }
        app.reflow(&ui, 250., 500.);
        assert!(!app.view().reader.as_ref().unwrap().requested.contains(&0));
        assert_eq!(app.view().reader.as_ref().unwrap().anchor, before);
    }

    // A failed durable mode write cannot change either the active reader
    // or its control. Successful choices stay per-series, never global.
    let (before_mode, before_choice, before_anchor) = {
        let view = app.view();
        let reader = view.reader.as_ref().unwrap();
        (reader.mode, reader.mode_choice, reader.anchor.clone())
    };
    ui.set_reading_mode(mode_index(before_mode));
    ui.set_reader_mode_choice(2); // the selector optimistically selected RTL
    app.choose_reader_mode(&ui, 2, |_, _| Err("disk unavailable".into()));
    assert_eq!(ui.get_reader_mode_choice(), before_choice.selection());
    assert_eq!(ui.get_reading_mode(), mode_index(before_mode));
    assert_eq!(app.view().reader.as_ref().unwrap().mode, before_mode);
    assert_eq!(app.view().reader.as_ref().unwrap().anchor, before_anchor);
    let global = app.services.domain.snapshot().unwrap().preferences.mode;
    app.choose_reader_mode(&ui, 2, reader_modes::save);
    assert_eq!(ui.get_reader_mode_choice(), 2);
    assert_eq!(
        app.view().reader.as_ref().unwrap().mode,
        ReadingMode::RightToLeft
    );
    app.reflow(&ui, 500., 500.); // image/layout work cannot restore Automatic
    assert_eq!(
        app.view().reader.as_ref().unwrap().mode_choice,
        ModeChoice::Manual(ReadingMode::RightToLeft)
    );
    assert_eq!(app.view().reader.as_ref().unwrap().anchor, before_anchor);
    app.choose_reader_mode(&ui, 4, reader_modes::save);
    assert_eq!(
        app.view().reader.as_ref().unwrap().mode,
        ReadingMode::Webtoon
    );
    assert_eq!(
        app.services.domain.snapshot().unwrap().preferences.mode,
        global
    );
    assert_eq!(app.view().reader.as_ref().unwrap().anchor, before_anchor);

    // Switching paged -> Webtoon with two chapters loaded must rebuild row
    // positions: only Webtoon has the 96px chapter gap.
    app.choose_reader_mode(&ui, 2, reader_modes::save);
    let boundary = {
        let mut view = app.view();
        let reader = view.reader.as_mut().unwrap();
        reader.chapter_boundaries = true;
        let next = ChapterId::new(reader.chapter.series.clone(), "next");
        let second = reader_continuity::ChapterSegment {
            chapter: next,
            title: "Next".into(),
            start: 10,
            end: 20,
            source: None,
            completed: false,
        };
        reader.segments = vec![
            reader_continuity::ChapterSegment {
                end: 10,
                start: 0,
                title: "First".into(),
                chapter: reader.chapter.clone(),
                source: None,
                completed: false,
            },
            second,
        ];
        10
    };
    app.update_reader_geometry(&ui);
    app.choose_reader_mode(&ui, 0, reader_modes::save);
    {
        let view = app.view();
        let reader = view.reader.as_ref().unwrap();
        assert_eq!(reader.mode, ReadingMode::Webtoon);
        let rows = ui.get_pages();
        assert_eq!(
            rows.row_data(boundary).unwrap().position,
            reader.page_position(boundary),
            "mode switch refreshes row positions with the chapter gap"
        );
        assert_eq!(ui.get_total_ratio(), reader.total_extent());
    }

    {
        let mut view = app.view();
        let reader = view.reader.as_mut().unwrap();
        reader.decoded_bytes = BTreeMap::from([(0, 12 * 1024 * 1024), (1, 16 * 1024 * 1024)]);
        assert_eq!(reader.retained_bytes_without(0), 16 * 1024 * 1024);
        // Two 16MiB visible windows fit the steady model allowance. The
        // 12MiB old preview can survive until the next frame and still
        // remains inside the separate replacement headroom.
        assert_eq!(
            reader.retained_bytes_without(0) + 16 * 1024 * 1024,
            READER_MODEL_BYTES
        );
        assert!(
            reader.decoded_bytes.values().sum::<usize>() + 16 * 1024 * 1024 <= 64 * 1024 * 1024
        );
    }

    let bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/addons/neutral-fixture/pages/tall.png"
    ))
    .unwrap();
    let image = reader_engine::decode_display_image(
        &bytes,
        reader_engine::DecodeLimits::default(),
        400,
        65536,
    )
    .unwrap();
    assert_eq!((image.width(), image.height()), (128, 12000));
    let tiles = display_tiles(image.as_raw(), image.width(), image.height());
    assert_eq!(
        tiles.len() as u32,
        12000_u32.div_ceil(reader_engine::DISPLAY_UPLOAD_ROWS)
    );
    assert!(tiles.iter().all(|t| t.image.size().width == 128
        && t.image.size().height <= reader_engine::DISPLAY_UPLOAD_ROWS));
    assert!((tiles.iter().map(|t| t.fraction).sum::<f32>() - 1.).abs() < 0.00001);
    assert!((tiles.last().unwrap().offset + tiles.last().unwrap().fraction - 1.).abs() < 0.00001);
    // Chapter flags and deletion share the store's verified job state.
    // Running transfers must be stopped first; imported chapters are the
    // user's only local copy and are never treated as removable downloads.
    let series = app.view().series.clone().unwrap();
    let chapter = Chapter {
        id: ChapterId::new(series.id.clone(), "download-delete"),
        title: "Download deletion fixture".into(),
        label: "1".into(),
        number: Some("1".into()),
        volume: None,
        source_order: 0,
        language: None,
        scanlator: None,
        uploaded_at: None,
    };
    app.services
        .save_details(series.clone(), vec![chapter.clone()])
        .unwrap();
    let resource = reader_downloads::PageResource {
        id: "first".into(),
        url: "https://example.invalid/page".into(),
        headers: BTreeMap::new(),
    };
    app.services
        .downloads
        .enqueue(chapter.id.clone(), vec![resource.clone()])
        .unwrap();
    app.view().section = 5;
    app.view().download_states = app.services.downloads.statuses().unwrap();
    app.render(&ui);
    let row = ui.get_items().row_data(0).unwrap();
    assert!(row.has_download && !row.downloaded && !row.local_import);
    app.services
        .downloads
        .run(&chapter.id, |_| {
            assert!(
                app.remove_download(&chapter.id)
                    .unwrap_err()
                    .contains("Pause or cancel")
            );
            Ok(bytes.clone())
        })
        .unwrap();
    app.view().download_states = app.services.downloads.statuses().unwrap();
    app.render(&ui);
    let row = ui.get_items().row_data(0).unwrap();
    assert!(row.has_download && row.downloaded);
    app.remove_download(&chapter.id).unwrap();
    app.view().download_states = app.services.downloads.statuses().unwrap();
    app.render(&ui);
    let row = ui.get_items().row_data(0).unwrap();
    assert!(!row.has_download && !row.downloaded);

    let local = ChapterId::new(reader_domain::SeriesId::new("local", "import"), "chapter");
    app.services
        .downloads
        .enqueue(local.clone(), vec![resource])
        .unwrap();
    app.services
        .downloads
        .run(&local, |_| Ok(bytes.clone()))
        .unwrap();
    let local_before = app.services.downloads.offline(&local).unwrap().pages;
    assert!(
        app.remove_download(&local)
            .unwrap_err()
            .contains("Imported local")
    );
    assert_eq!(
        app.services.downloads.offline(&local).unwrap().pages,
        local_before
    );

    // Each entry restores its own durable order before publishing chapter
    // rows, including entries that have never been added to the library.
    let mut second_chapter = chapter.clone();
    second_chapter.id.local_id = "second-ordering-chapter".into();
    second_chapter.title = "Second ordering chapter".into();
    second_chapter.source_order = 2;
    app.services
        .save_details(
            series.clone(),
            vec![chapter.clone(), second_chapter.clone()],
        )
        .unwrap();
    crate::reading_preferences::set_chapter_descending(&series.id, false).unwrap();
    ui.set_detail_series_key("".into());
    app.view().section = 5;
    app.render(&ui);
    assert!(!ui.get_chapters_descending());
    assert_eq!(ui.get_items().row_data(0).unwrap().title, chapter.title);
    crate::reading_preferences::set_chapter_descending(&series.id, true).unwrap();
    ui.set_detail_series_key("".into());
    app.render(&ui);
    assert!(ui.get_chapters_descending());
    assert_eq!(
        ui.get_items().row_data(0).unwrap().title,
        second_chapter.title
    );

    // Returning from a result restores its source, search/pagination and
    // catalogue rows instead of routing to the Browse management screen.
    {
        let mut view = app.view();
        view.choices = (0..2)
            .map(|i| Choice {
                package: "fixture".into(),
                id: format!("fixture.{i}"),
                name: format!("Source {i}"),
                enabled: true,
                filters: false,
                language: "en".into(),
                latest: true,
                ..Default::default()
            })
            .collect();
        view.saved_catalogue = Some(CatalogueState {
            source_id: "fixture.1".into(),
            rows: vec![Series {
                publication_status: Default::default(),
                id: reader_domain::SeriesId::new("fixture.1", "result"),
                title: "Saved result".into(),
                description: String::new(),
                authors: vec![],
                genres: vec![],
                cover_url: None,
                canonical_url: None,
            }],
            query: "saved query".into(),
            catalogue: "latest".into(),
            page: 3,
            has_more: true,
            page_error: "Failed saved page".into(),
            selected: 1,
            filters_active: true,
        });
        view.section = 5;
        view.query.clear();
        view.selected = 0;
        view.rows.clear();
    }
    app.return_to_catalogue(&ui);
    assert_eq!(ui.get_section(), 3);
    assert!(ui.get_source_catalog_open());
    assert_eq!(ui.get_catalogue_page_error(), "Failed saved page");
    assert_eq!(ui.get_source_index(), 1);
    assert_eq!(ui.get_items().row_data(0).unwrap().title, "Saved result");
    let view = app.view();
    assert_eq!(view.query, "saved query");
    assert_eq!(view.page, 3);
    assert!(view.has_more && view.filters_active);
    drop(view);
    // A failed continuation keeps both the committed page and source-owned
    // rows; Retry requests page + 1 again. A non-advancing source must also
    // stop automatic filling instead of repeatedly returning duplicates.
    let existing = app.view().saved_catalogue.as_ref().unwrap().rows[0].clone();
    for result in [
        Err("Page temporarily unavailable".into()),
        Ok((Vec::new(), true)),
        Ok((vec![existing.clone()], true)),
    ] {
        app.complete_browse(&ui, "fixture.1".into(), 4, true, result);
        let view = app.view();
        assert_eq!(view.page, 3);
        assert_eq!(view.rows.len(), 1);
        assert!(view.has_more);
        assert!(!ui.get_catalogue_page_error().is_empty());
        assert_eq!(view.saved_catalogue.as_ref().unwrap().page, 3);
        assert!(!view.saved_catalogue.as_ref().unwrap().page_error.is_empty());
    }
    let mut new_series = existing.clone();
    new_series.id.local_id = "next-result".into();
    app.complete_browse(
        &ui,
        "fixture.1".into(),
        4,
        true,
        Ok((vec![existing, new_series], false)),
    );
    assert_eq!(app.view().page, 4);
    assert_eq!(app.view().rows.len(), 2);
    assert!(!ui.get_has_more());
    assert!(ui.get_catalogue_page_error().is_empty());
    let generation = app.generation.load(Ordering::Acquire);
    app.browse(&ui, "", None, true);
    assert_eq!(app.generation.load(Ordering::Acquire), generation);
    // Switching to a disabled source still cancels old work and clears
    // result ownership/pagination before the disabled-source early return.
    let old_cancel = app.cancel.lock().unwrap().clone();
    {
        let mut view = app.view();
        view.choices[1].enabled = false;
        view.page = 8;
        view.has_more = true;
    }
    ui.set_has_more(true);
    ui.set_busy(true);
    app.select_source(&ui, 1, "popular");
    assert!(old_cancel.is_cancelled());
    assert!(!ui.get_busy() && !ui.get_has_more());
    {
        let view = app.view();
        assert!(view.saved_catalogue.is_none());
        assert_eq!(view.page, 0);
        assert!(!view.has_more && view.rows.is_empty());
    }
    // A failed page-one request after prior pagination cannot expose an
    // old Load more state or advance the next request past page one.
    {
        let mut view = app.view();
        view.selected = 0;
        view.page = 9;
        view.has_more = true;
    }
    ui.set_has_more(true);
    app.browse(&ui, "latest", Some("new search".into()), false);
    assert!(!ui.get_has_more());
    let view = app.view();
    assert_eq!(view.page, 0);
    assert!(!view.has_more);
    drop(view);
    app.invalidate();
    ui.set_busy(false);
    app.complete_browse(
        &ui,
        "fixture.0".into(),
        1,
        false,
        Err("First page failed".into()),
    );
    let generation = app.generation.load(Ordering::Acquire);
    app.browse(&ui, "", None, true);
    assert!(app.generation.load(Ordering::Acquire) > generation);
    assert_eq!(app.view().page, 0, "Retry does not precommit page one");
    assert!(ui.get_catalogue_page_error().is_empty());
    app.invalidate();

    // Opening an uncached catalogue title publishes its existing metadata
    // synchronously. Provider completion is deliberately not pumped here:
    // even a missing/slow source must not delay the detail route or expose
    // the prior entry's chapter rows and Continue action.
    let mut uncached = series;
    uncached.id = reader_domain::SeriesId::new("unavailable", "optimistic-detail");
    uncached.title = "Immediate catalogue title".into();
    app.open_series(&ui, uncached.clone());
    assert_eq!(ui.get_section(), 5);
    assert_eq!(ui.get_series_title(), uncached.title);
    assert_eq!(ui.get_detail_origin(), 3);
    assert_eq!(ui.get_items().row_count(), 0);
    assert!(ui.get_resume_chapter().is_empty());
    assert_eq!(ui.get_resume_action_label(), "Start reading");
    assert!(ui.get_busy());
    assert!(ui.get_status().is_empty());
    app.invalidate();
}

#[test]
fn zoomed_paged_capture_geometry_matches_scaled_contain_and_local_pan() {
    let viewport = crate::ReaderCaptureViewport {
        x: 12.,
        y: 24.,
        width: 390.,
        height: 844.,
        content_x: -195.,
        content_y: -163.,
    };
    let row = PageRow {
        ratio: 1.5,
        ..Default::default()
    };
    for mode in [1, 2, 3] {
        let rect = chapter_capture_rect_with_split(&viewport, 780., mode, &row, None, 2.);
        assert_eq!(rect.width, 780.);
        assert_eq!(rect.height, 1170.);
        assert_eq!(rect.x, -183.);
        assert_eq!(rect.y, -139.);
    }
    let split = PageRow {
        ratio: 4.,
        ..Default::default()
    };
    let rect = chapter_capture_rect_with_split(&viewport, 780., 1, &split, Some(1), 2.);
    assert_eq!(rect.width, 780.);
    assert_eq!(rect.height, 3120.);
    assert_eq!(rect.y, 24. - 163. - 1560.);
}

#[test]
fn desktop_screencaps_bound_visible_media_without_exterior_gutters() {
    use crate::chapter_capture::Rect;
    let viewport = Rect {
        x: 10.,
        y: 24.,
        width: 1000.,
        height: 600.,
    };
    let strip = Rect {
        x: 150.,
        y: -200.,
        width: 720.,
        height: 2000.,
    };
    let clipped = media_capture_viewport(viewport, [strip].into_iter(), false).unwrap();
    assert_eq!(
        clipped,
        Rect {
            x: 150.,
            y: 24.,
            width: 720.,
            height: 600.
        }
    );
    let page = Rect {
        x: 210.,
        y: 124.,
        width: 600.,
        height: 400.,
    };
    assert_eq!(
        media_capture_viewport(viewport, [page].into_iter(), false).unwrap(),
        page
    );
    let zoomed = Rect {
        x: -100.,
        y: -50.,
        width: 1500.,
        height: 2000.,
    };
    assert_eq!(
        media_capture_viewport(viewport, [zoomed].into_iter(), false).unwrap(),
        viewport
    );
    // Keep internal page gaps, but exclude offscreen/unloaded geometry.
    let pages = [
        Rect {
            y: -100.,
            height: 300.,
            ..strip
        },
        Rect {
            y: 216.,
            height: 100.,
            ..strip
        },
    ];
    assert_eq!(
        media_capture_viewport(viewport, pages.into_iter(), false).unwrap(),
        Rect {
            x: 150.,
            y: 24.,
            width: 720.,
            height: 292.
        }
    );
    assert_eq!(
        media_capture_viewport(viewport, [page].into_iter(), true).unwrap(),
        viewport,
        "Android retains its existing framing"
    );
    assert!(media_capture_viewport(viewport, std::iter::empty(), false).is_err());
}

#[test]
fn chapter_screencap_geometry_keeps_scroll_pan_and_contain_letterboxing() {
    let viewport = crate::ReaderCaptureViewport {
        x: 0.,
        y: 24.,
        width: 400.,
        height: 800.,
        content_x: -100.,
        content_y: -500.,
    };
    let row = PageRow {
        ratio: 2.,
        position: 1.5,
        ..Default::default()
    };
    let webtoon = chapter_capture_rect(&viewport, 600., 0, &row);
    assert_eq!(
        (webtoon.x, webtoon.y, webtoon.width, webtoon.height),
        (-100., 424., 600., 1200.)
    );
    for mode in 1..=3 {
        let contained = chapter_capture_rect(&viewport, 600., mode, &row);
        assert_eq!(
            (contained.x, contained.y, contained.width, contained.height),
            (-100., -476., 400., 800.)
        );
    }
    let viewport = crate::ReaderCaptureViewport {
        content_x: 0.,
        content_y: 0.,
        ..viewport
    };
    let row = PageRow {
        ratio: 0.5,
        ..Default::default()
    };
    let contained = chapter_capture_rect(&viewport, 300., 1, &row);
    assert_eq!(
        (contained.x, contained.y, contained.width, contained.height),
        (50., 349., 300., 150.)
    );
}
