use super::library_selection::tests::{chapter, entry, isolated, library_app, series};
use super::*;

fn candidate(local: &str, kind: Option<Kind>, chapters: usize) -> Candidate {
    Candidate {
        series: series(local, &["Action"]),
        kind,
        chapters,
        finished: false,
    }
}

fn names(titles: &[&Candidate]) -> Vec<String> {
    titles
        .iter()
        .map(|title| title.series.id.local_id.clone())
        .collect()
}

#[test]
fn no_title_repeats_until_every_fitting_one_was_shown() {
    let mut session = Session {
        titles: ["a", "b", "c"]
            .iter()
            .map(|local| candidate(local, None, 1))
            .collect(),
        ..Session::default()
    };
    session.filter(Filters::default(), 5);
    for round in 0..4 {
        let mut seen = HashSet::from([session.current.clone().unwrap()]);
        for step in 0..2 {
            session.next(round * 7 + step);
            assert!(seen.insert(session.current.clone().unwrap()));
        }
        let last = session.current.clone();
        session.next(round);
        assert_ne!(session.current, last, "a new round starts with another one");
    }
    // The only title that fits stays.
    session.titles.truncate(1);
    session.filter(Filters::default(), 1);
    let only = session.current.clone();
    assert!(only.is_some());
    session.next(3);
    assert_eq!(session.current, only);
    session.titles.clear();
    session.filter(Filters::default(), 1);
    assert!(session.picked().is_none());
}

#[test]
fn filters_combine_and_unknown_facts_are_counted_apart() {
    let mut finished = candidate("finished", Some(Kind::Manga), 12);
    finished.finished = true;
    let mut other_genre = candidate("other", Some(Kind::Manga), 12);
    other_genre.series.genres = vec!["Drama".into()];
    let mut session = Session {
        titles: vec![
            candidate("short", Some(Kind::Manga), 25),
            candidate("long", Some(Kind::Manga), 26),
            candidate("strip", Some(Kind::Webtoon), 10),
            candidate("comic", Some(Kind::Comic), 10),
            candidate("untyped", None, 10),
            candidate("unlisted", Some(Kind::Manga), 0),
            // Its known chapter count already rules it out.
            candidate("untyped-long", None, 200),
            finished,
            other_genre,
        ],
        ..Session::default()
    };
    assert_eq!(session.fitting().len(), 9);
    assert_eq!(session.unknown(), 0, "nothing asked, nothing left out");
    session.filter(
        Filters {
            kind: Some(Kind::Manga),
            most: Some(25),
            genre: "action".into(),
            unfinished: true,
        },
        0,
    );
    assert_eq!(names(&session.fitting()), ["short"]);
    assert_eq!(session.unknown(), 2);
}

#[test]
fn candidates_come_from_the_stored_library_only() {
    let mut state = ReaderState {
        series: vec![
            series("manga", &["Japanese", " action "]),
            series("webtoon", &["Manhwa", "Action"]),
            series("plain", &["Drama"]),
            series("browsed", &["Horror"]),
        ],
        library: vec![entry("manga"), entry("webtoon"), entry("plain")],
        ..ReaderState::default()
    };
    state.library[1].reading_status = ReadingStatus::Completed;
    state.chapters = vec![
        chapter("manga", 1),
        chapter("manga", 2),
        chapter("plain", 1),
        chapter("browsed", 1),
    ];
    state.progress.push(ReadingProgress {
        chapter: state.chapters[2].id.clone(),
        anchor: ResumeAnchor::cleared(),
        mode: Default::default(),
        last_read_at: 3,
        completed: true,
    });
    let titles = candidates(&state, |series| match series.local_id.as_str() {
        "plain" => ModeChoice::Manual(ReadingMode::RightToLeft),
        _ => ModeChoice::Default,
    });
    let facts: Vec<_> = titles
        .iter()
        .map(|title| (title.kind, title.chapters, title.finished))
        .collect();
    assert_eq!(
        facts,
        [
            (Some(Kind::Manga), 2, false),
            // Set to Completed by hand, chapters never loaded.
            (Some(Kind::Webtoon), 0, true),
            // Known only from its own reader mode; every chapter is read.
            (Some(Kind::Manga), 1, true),
        ]
    );
    assert_eq!(genres(&titles).len(), 4, "one Action whatever its case");
}

#[test]
fn the_sheet_picks_filters_and_opens_the_title() {
    if !isolated("app::library_pick::tests::the_sheet_picks_filters_and_opens_the_title") {
        return;
    }
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let state = ReaderState {
        series: vec![
            series("manga", &["Manga", "Drama"]),
            series("webtoon", &["Webtoon", "Action"]),
        ],
        library: vec![entry("manga"), entry("webtoon")],
        chapters: vec![chapter("manga", 1), chapter("webtoon", 1)],
        ..ReaderState::default()
    };
    let app = library_app(&ui, directory.path(), state);
    wire(&app, &ui);
    ui.show().unwrap();
    app.render(&ui);
    let bridge = ui.global::<LibraryBridge>();
    bridge.invoke_pick_start();
    assert!(bridge.get_pick_open() && bridge.get_pick_found());
    assert!(!bridge.get_pick_loading());
    assert_eq!(bridge.get_pick_count(), 2);
    let first = bridge.get_pick_title();
    bridge.invoke_pick_another();
    assert_ne!(bridge.get_pick_title(), first);
    bridge.set_pick_type(2);
    bridge.invoke_pick_changed();
    assert_eq!(bridge.get_pick_title(), "Title webtoon");
    assert_eq!(bridge.get_pick_facts(), "Webtoon · 1 chapter");
    assert_eq!(bridge.get_pick_genre_line(), "Webtoon, Action");
    // Genres by name after "Any genre": Action, Drama, Manga, Webtoon.
    bridge.set_pick_genre(2);
    bridge.invoke_pick_changed();
    assert!(!bridge.get_pick_found());
    assert_eq!(bridge.get_pick_count(), 0);
    bridge.set_pick_type(0);
    bridge.invoke_pick_changed();
    assert_eq!(bridge.get_pick_title(), "Title manga");
    // A title that left the library meanwhile is not opened.
    app.services
        .domain
        .update(|state| {
            state
                .library
                .retain(|entry| entry.series.local_id != "manga");
            Ok(())
        })
        .unwrap();
    bridge.invoke_pick_open_title();
    assert!(!bridge.get_pick_open());
    assert_eq!(app.view().section, 0);
    bridge.invoke_pick_start();
    assert_eq!(bridge.get_pick_title(), "Title webtoon");
    bridge.invoke_pick_open_title();
    assert_eq!(app.view().section, 5);
    assert_eq!(
        app.view().series.as_ref().unwrap().id.local_id.as_str(),
        "webtoon"
    );
}
