use super::*;
use reader_domain::{Category, LibraryEntry};
use std::sync::atomic::AtomicUsize;

fn id(local: &str) -> SeriesId {
    SeriesId::new("source", local)
}

fn ids(locals: &[&str]) -> Vec<SeriesId> {
    locals.iter().map(|local| id(local)).collect()
}

fn titles(locals: &[&str]) -> HashSet<SeriesId> {
    ids(locals).into_iter().collect()
}

pub(crate) fn series(local: &str, genres: &[&str]) -> Series {
    Series {
        id: id(local),
        title: format!("Title {local}"),
        publication_status: Default::default(),
        description: String::new(),
        authors: Vec::new(),
        genres: genres.iter().map(|genre| (*genre).to_owned()).collect(),
        cover_url: None,
        canonical_url: None,
    }
}

pub(crate) fn chapter(local: &str, n: usize) -> Chapter {
    Chapter {
        id: ChapterId::new(id(local), format!("{local}-{n}")),
        title: format!("Chapter {n}"),
        label: n.to_string(),
        number: Some(n.to_string()),
        volume: None,
        source_order: n as i64,
        language: None,
        scanlator: None,
        uploaded_at: None,
    }
}

pub(crate) fn entry(local: &str) -> LibraryEntry {
    LibraryEntry {
        reading_status: Default::default(),
        series: id(local),
        categories: BTreeSet::new(),
        preferences: None,
        bookmarked: false,
        added_at: 1,
    }
}

fn progress(chapter: &Chapter, completed: bool, page: Option<usize>) -> ReadingProgress {
    ReadingProgress {
        chapter: chapter.id.clone(),
        anchor: page.map_or_else(ResumeAnchor::cleared, |page| {
            ResumeAnchor::new(format!("page-{page}"), page, 0.5).unwrap()
        }),
        mode: Default::default(),
        last_read_at: 7,
        completed,
    }
}

/// Whether this is the child process that runs `test`; the parent starts it
/// and checks its result. The profile store is process-wide.
pub(crate) fn isolated(test: &str) -> bool {
    const CHILD: &str = "READER_LIBRARY_SELECTION_TEST";
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env(CHILD, "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    false
}

/// A controller on the Library page over `state`, without background workers.
pub(crate) fn library_app(
    ui: &AppWindow,
    directory: &std::path::Path,
    state: ReaderState,
) -> Arc<Controller> {
    let services = Services::open(&directory.join("data")).unwrap();
    services
        .domain
        .update(|stored| {
            *stored = state;
            Ok(())
        })
        .unwrap();
    let (images, _receiver) = mpsc::channel();
    Arc::new(Controller {
        progress_checkpoint: crate::progress_checkpoint::ProgressWriter::new(
            services.domain.clone(),
        )
        .unwrap(),
        artwork: crate::artwork::ArtworkLoader::new(
            services.clone(),
            ui.as_weak(),
            directory.join("posters"),
        ),
        services,
        chapter_cache: Arc::new(crate::chapter_cache::ChapterCache::new(
            directory.join("cache"),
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
    })
}

#[test]
fn a_range_runs_from_the_last_picked_title_in_the_shown_order() {
    let shown = ids(&["a", "b", "c", "d", "e"]);
    let mut selection = Selection::default();
    // Nothing picked yet: a range is just that title.
    selection.extend_to(&shown, id("d"));
    assert_eq!(selection.titles, titles(&["d"]));
    // Backwards too, and it keeps its start for the next range.
    selection.extend_to(&shown, id("b"));
    assert_eq!(selection.titles, titles(&["b", "c", "d"]));
    selection.extend_to(&shown, id("e"));
    assert_eq!(selection.titles, titles(&["b", "c", "d", "e"]));
    selection.toggle(id("c"));
    assert_eq!(selection.titles, titles(&["b", "d", "e"]));
    // The start is not on screen any more: only the clicked title is added.
    selection.toggle(id("a"));
    selection.extend_to(&ids(&["x", "y", "z"]), id("z"));
    assert_eq!(selection.titles, titles(&["a", "b", "d", "e", "z"]));
}

#[test]
fn the_selection_counts_titles_out_of_view_and_drops_removed_ones() {
    let mut selection = Selection::default();
    for title in ids(&["a", "b", "c"]) {
        selection.toggle(title);
    }
    assert_eq!(selection.hidden(&ids(&["b", "x"])), 2);
    assert_eq!(selection.hidden(&ids(&["a", "b", "c"])), 0);
    let state = ReaderState {
        library: vec![entry("a"), entry("x")],
        ..ReaderState::default()
    };
    selection.prune(&state);
    assert_eq!(selection.titles, titles(&["a"]));
}

#[test]
fn categories_start_mixed_and_only_changed_ones_are_applied() {
    let mut state = ReaderState::default();
    for name in ["all", "some", "none"] {
        state.categories.push(Category {
            id: name.into(),
            name: name.to_uppercase(),
        });
    }
    let mut first = entry("a");
    first.categories = BTreeSet::from(["all".into(), "some".into()]);
    let mut second = entry("b");
    second.categories = BTreeSet::from(["all".into()]);
    state.library = vec![first, second, entry("c")];
    let mut selection = Selection {
        titles: titles(&["a", "b"]),
        ..Selection::default()
    };
    selection.draft_categories(&state);
    let marks = |selection: &Selection| {
        selection
            .categories
            .iter()
            .map(|draft| draft.now)
            .collect::<Vec<_>>()
    };
    assert_eq!(marks(&selection), [Mark::All, Mark::Some, Mark::None]);
    assert!(selection.category_changes().is_empty());
    selection.toggle_category("all");
    selection.toggle_category("some");
    // On and off again is no change.
    selection.toggle_category("none");
    selection.toggle_category("none");
    let changes = selection.category_changes();
    assert_eq!(
        changes,
        [
            ("all".into(), "ALL".into(), false),
            ("some".into(), "SOME".into(), true)
        ]
    );
    let before = state.clone();
    let change = change_categories(&mut state, &selection.titles, &changes);
    assert_eq!(state.library[0].categories, ["some".into()].into());
    assert_eq!(state.library[1].categories, ["some".into()].into());
    assert_eq!(state.library[2], before.library[2]);
    change.restore(&mut state);
    assert_eq!(state, before);
}

#[test]
fn undo_leaves_titles_and_chapters_changed_since_alone() {
    let mut state = ReaderState {
        library: vec![entry("a"), entry("b")],
        chapters: vec![chapter("a", 1), chapter("a", 2), chapter("b", 1)],
        ..ReaderState::default()
    };
    let both = titles(&["a", "b"]);
    let marks = undo::Change::marks(&mut state, &both, |entry| {
        entry.reading_status = ReadingStatus::OnHold;
    });
    let read = undo::Change::read_state(&mut state, &both, true, 20);
    assert_eq!(state.progress.len(), 3);
    // One title and one chapter get another value before the undo.
    state.library[0].reading_status = ReadingStatus::Dropped;
    state.progress[1].completed = false;
    let kept = state.progress[1].clone();
    marks.restore(&mut state);
    read.restore(&mut state);
    assert_eq!(state.library[0].reading_status, ReadingStatus::Dropped);
    assert_eq!(state.library[1].reading_status, ReadingStatus::Auto);
    assert_eq!(state.progress, [kept]);
}

#[test]
fn marking_read_touches_only_chapters_that_need_it() {
    let mut state = ReaderState {
        library: vec![entry("a"), entry("b")],
        chapters: vec![
            chapter("a", 1),
            chapter("a", 2),
            chapter("a", 3),
            chapter("b", 1),
        ],
        ..ReaderState::default()
    };
    let done = progress(&state.chapters[0], true, None);
    let partly = progress(&state.chapters[1], false, Some(4));
    state.progress = vec![done.clone(), partly];
    let before = state.clone();
    let change = undo::Change::read_state(&mut state, &titles(&["a"]), true, 20);
    assert_eq!(state.progress[0], done, "already read: keeps its date");
    assert!(state.progress.iter().all(|p| p.completed));
    assert!(state.progress.iter().all(|p| p.anchor.is_cleared()));
    assert_eq!(state.progress.len(), 3, "the other title is untouched");
    change.restore(&mut state);
    assert_eq!(state, before);
    // Unread clears the read mark and the half-read page, and makes no entry
    // for a chapter that was never opened.
    let change = undo::Change::read_state(&mut state, &titles(&["a", "b"]), false, 30);
    assert_eq!(state.progress.len(), 2);
    assert!(
        state
            .progress
            .iter()
            .all(|p| !p.completed && p.anchor.is_cleared())
    );
    change.restore(&mut state);
    assert_eq!(state, before);
}

#[test]
fn every_action_on_a_selection_is_one_save_and_one_undo() {
    if !isolated(
        "app::library_selection::tests::every_action_on_a_selection_is_one_save_and_one_undo",
    ) {
        return;
    }
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let locals = ["a", "b", "c", "d"];
    let state = ReaderState {
        categories: vec![Category {
            id: "weekend-id".into(),
            name: "Weekend".into(),
        }],
        series: locals.iter().map(|local| series(local, &[])).collect(),
        library: locals.iter().map(|local| entry(local)).collect(),
        // "c" has no stored chapter list.
        chapters: vec![chapter("a", 1), chapter("a", 2), chapter("b", 1)],
        ..ReaderState::default()
    };
    let app = library_app(&ui, directory.path(), state);
    wire(&app, &ui);
    ui.show().unwrap();
    app.render(&ui);

    let saves = Arc::new(AtomicUsize::new(0));
    let failing = Arc::new(AtomicBool::new(true));
    let hook = {
        let (saves, failing) = (saves.clone(), failing.clone());
        move |_: &str, _: &ReaderState, _: &mut ReaderState, _: UpdateKind| {
            if failing.load(Ordering::Acquire) {
                return Err(reader_domain::Error::Invalid("disk full".into()));
            }
            saves.fetch_add(1, Ordering::AcqRel);
            Ok(())
        }
    };
    reader_domain::install_persistence_hook(Arc::new(hook));

    let bridge = &ui.global::<LibraryBridge>();
    let stored = || app.services.domain.snapshot().unwrap();
    let row = |local: &str| {
        let key = serde_json::to_string(&id(local)).unwrap();
        ui.get_items()
            .iter()
            .position(|row| row.series_key.as_str() == key)
            .unwrap() as i32
    };
    let select = |locals: &[&str]| {
        for local in locals {
            bridge.invoke_select_toggle(row(local), false);
        }
        assert!(bridge.get_selecting());
        assert_eq!(bridge.get_selected_count(), locals.len() as i32);
        assert_eq!(
            ui.get_items().iter().filter(|row| row.selected).count(),
            locals.len()
        );
    };

    // A save that fails keeps the selection and offers no undo.
    select(&["a", "b"]);
    bridge.invoke_select_action("status:1".into());
    assert!(bridge.get_selecting());
    assert_eq!(bridge.get_selected_count(), 2);
    assert!(!ui.get_undo_visible());
    assert!(!ui.get_status().is_empty());
    failing.store(false, Ordering::Release);
    bridge.invoke_select_stop();
    assert!(!bridge.get_selecting());
    assert!(ui.get_items().iter().all(|row| !row.selected));

    let mut serial = ui.get_undo_serial();
    let mut check = |picked: &[&str], act: &dyn Fn(), message: &str, changed: &dyn Fn()| {
        let before = stored();
        let start = saves.load(Ordering::Acquire);
        select(picked);
        act();
        assert_eq!(saves.load(Ordering::Acquire), start + 1, "{message}");
        assert!(!bridge.get_selecting(), "{message}");
        assert!(ui.get_undo_visible(), "{message}");
        assert_eq!(ui.get_undo_message().as_str(), message);
        assert_eq!(ui.get_undo_serial(), serial + 1, "{message}");
        serial += 1;
        changed();
        assert_ne!(stored(), before, "{message}");
        app.undo_pressed(&ui, serial);
        assert_eq!(saves.load(Ordering::Acquire), start + 2, "{message}");
        assert_eq!(stored(), before, "{message}");
        assert!(!ui.get_undo_visible(), "{message}");
    };
    let action = |action: &'static str| move || bridge.invoke_select_action(action.into());
    check(
        &["a", "c"],
        &action("status:1"),
        "2 titles set to On hold",
        &|| {
            let state = stored();
            assert_eq!(state.library[0].reading_status, ReadingStatus::OnHold);
            assert_eq!(state.library[1].reading_status, ReadingStatus::Auto);
            assert_eq!(state.library[2].reading_status, ReadingStatus::OnHold);
        },
    );
    check(
        &["a", "b"],
        &action("read"),
        "2 titles marked read",
        &|| assert_eq!(stored().progress.iter().filter(|p| p.completed).count(), 3),
    );
    check(
        &["a", "c"],
        &action("read"),
        "1 title marked read, 1 has no chapters",
        &|| assert_eq!(stored().progress.len(), 2),
    );
    check(
        &["b", "d"],
        &|| {
            bridge.invoke_select_categories_open();
            assert_eq!(bridge.get_select_categories().row_count(), 1);
            bridge.invoke_select_category_toggled("weekend-id".into());
            assert_eq!(bridge.get_select_categories().row_data(0).unwrap().mark, 2);
            bridge.invoke_select_action("categories".into());
        },
        "2 titles added to “Weekend”",
        &|| {
            let state = stored();
            assert!(state.library[1].categories.contains("weekend-id"));
            assert!(state.library[3].categories.contains("weekend-id"));
            assert!(state.library[0].categories.is_empty());
        },
    );
    check(&["b", "c"], &action("remove"), "2 titles removed", &|| {
        assert_eq!(stored().library.len(), 2);
        assert_eq!(ui.get_items().row_count(), 2);
    });

    // Nothing to mark: no save, and the bar's buttons know it.
    let start = saves.load(Ordering::Acquire);
    select(&["c"]);
    assert!(!bridge.get_selected_chapters());
    bridge.invoke_select_action("read".into());
    assert_eq!(saves.load(Ordering::Acquire), start);
    assert!(bridge.get_selecting());
    // Select all and a range work on what is shown; leaving the page ends it.
    bridge.invoke_select_all();
    assert_eq!(bridge.get_selected_count(), 4);
    assert!(!bridge.get_can_select_all());
    assert!(bridge.get_selected_chapters());
    app.view().query = "title a".into();
    app.render(&ui);
    assert_eq!(bridge.get_selected_count(), 4);
    assert_eq!(bridge.get_selected_hidden(), 3);
    app.view().section = 4;
    app.render(&ui);
    assert!(!bridge.get_selecting());
    assert!(app.view().library_selection.is_none());
}
