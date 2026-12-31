//! Detail screen chapter list: number column, read state, status and progress,
//! the toolbar (progress pill, filter, search) pinned under the title bar, and
//! no overflow on phones or wide windows.
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use nova_reader::{AppWindow, ItemRow};
use slint::{ComponentHandle, LogicalSize, ModelRc, VecModel};
use std::time::Duration;

fn settle() {
    for _ in 0..24 {
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(16));
    }
}

fn row(ui: &AppWindow, title: &str) -> Option<ElementHandle> {
    ElementHandle::find_by_accessible_label(ui, title)
        .find(|element| element.type_name().as_deref() == Some("ChapterRow"))
}

fn has_label(ui: &AppWindow, label: &str) -> bool {
    ElementHandle::find_by_accessible_label(ui, label)
        .next()
        .is_some()
}

fn chapters() -> Vec<ItemRow> {
    vec![
        ItemRow {
            title: "Chapter 16: Night Survey".into(),
            short_title: "Night Survey".into(),
            number: "16".into(),
            release_date: "2d ago".into(),
            chapter_meta: "Lumen Scans".into(),
            ..Default::default()
        },
        ItemRow {
            title: "Chapter 9: The Quiet Meridian".into(),
            short_title: "The Quiet Meridian".into(),
            number: "9".into(),
            status: "Downloading 35%".into(),
            download_state: 2,
            download_progress: 0.35,
            has_download: true,
            release_date: "18 Sept 2026".into(),
            chapter_meta: "Lumen Scans".into(),
            ..Default::default()
        },
        ItemRow {
            title: "Chapter 7: Lanterns Under Ice".into(),
            short_title: "Lanterns Under Ice".into(),
            number: "7".into(),
            status: "Page 14 of 32".into(),
            read_fraction: 14. / 32.,
            bookmarked: true,
            downloaded: true,
            download_state: 5,
            has_download: true,
            release_date: "4 Sept 2026".into(),
            chapter_meta: "Lumen Scans · 25 MiB".into(),
            ..Default::default()
        },
        ItemRow {
            title: "Chapter 3: Paper Compass".into(),
            short_title: "Paper Compass".into(),
            number: "3".into(),
            read: true,
            status: "Failed".into(),
            status_danger: true,
            download_state: 4,
            has_download: true,
            ..Default::default()
        },
    ]
}

fn detail(width: f32) -> AppWindow {
    let ui = AppWindow::new().unwrap();
    ui.set_items(ModelRc::new(VecModel::from(chapters())));
    ui.set_detail_unread_count(3);
    ui.set_detail_downloaded_count(1);
    ui.set_detail_bookmarked_count(1);
    ui.set_series_title("Moonlit Cartographer".into());
    ui.set_section(5);
    ui.show().unwrap();
    ui.window().set_size(LogicalSize::new(width, 2400.));
    settle();
    ui
}

#[test]
fn chapter_rows_show_number_state_status_and_progress() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = detail(390.);

    // The number column sits at the row's leading edge, 30px wide.
    let night = row(&ui, "Chapter 16: Night Survey").expect("row keeps the full title");
    let number = ElementHandle::find_by_accessible_label(&ui, "16")
        .next()
        .expect("number column");
    assert!((number.absolute_position().x - night.absolute_position().x).abs() < 0.5);
    assert!((number.size().width - 30.).abs() < 0.5);
    assert!((night.size().height - 60.).abs() < 0.5);
    // The visible title drops the repeated prefix.
    assert!(has_label(&ui, "Night Survey"));

    // Read state is in the accessible description (it is only a colour on screen).
    let description = |title: &str| {
        row(&ui, title)
            .and_then(|row| row.accessible_description())
            .unwrap_or_default()
            .to_string()
    };
    assert!(description("Chapter 16: Night Survey").starts_with("Unread"));
    assert!(description("Chapter 3: Paper Compass").starts_with("Read"));
    assert!(description("Chapter 9: The Quiet Meridian").contains("Downloading 35%"));
    // "date · state · extras", with the state spelled out for quiet rows too.
    for text in [
        "2d ago · ",
        "Not read",
        "Page 14 of 32",
        "Downloading 35%",
        "Failed",
    ] {
        assert!(has_label(&ui, text), "missing {text}");
    }
    // A finished download is a mark, not a button; transfers keep their ring.
    let marks = |label: &str, kind: &str| {
        ElementHandle::find_by_accessible_label(&ui, label)
            .filter(|e| e.type_name().as_deref() == Some(kind))
            .count()
    };
    assert_eq!(marks("Downloaded", "IcDownload"), 1);
    assert_eq!(
        ElementHandle::find_by_element_type_name(&ui, "DownloadRing").count(),
        2
    );
    // Phones select with a hold instead of a ⋯ on every row.
    assert!(!has_label(&ui, "Chapter options"));

    // Only the partly read chapter draws a reading progress bar.
    let bars: Vec<_> = ElementHandle::find_by_accessible_label(&ui, "Reading progress").collect();
    assert_eq!(bars.len(), 1);
    assert_eq!(bars[0].accessible_value().as_deref(), Some("44%"));
    assert_eq!(
        bars[0].accessible_role(),
        Some(AccessibleRole::ProgressIndicator)
    );
    assert!((bars[0].size().height - 3.).abs() < 0.5);
}

fn labelled(ui: &AppWindow, label: &str, role: AccessibleRole) -> ElementHandle {
    ElementHandle::find_by_accessible_label(ui, label)
        .find(|e| e.accessible_role() == Some(role))
        .unwrap_or_else(|| panic!("missing {label}"))
}

#[test]
fn the_toolbar_shows_progress_and_filters_the_rows() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = detail(390.);
    assert_eq!(
        labelled(&ui, "1 of 4 read", AccessibleRole::ProgressIndicator)
            .accessible_value()
            .as_deref(),
        Some("25%")
    );
    let filter = || labelled(&ui, "Show chapters", AccessibleRole::Combobox);
    assert_eq!(filter().accessible_value().as_deref(), Some("All 4"));
    // The pill fills the row up to the two round buttons.
    let toolbar = ElementHandle::find_by_element_type_name(&ui, "ChapterToolbar")
        .next()
        .expect("toolbar");
    assert!((toolbar.size().width - 358.).abs() < 0.5);
    assert!((toolbar.size().height - 44.).abs() < 0.5);

    ui.set_chapter_filter(3);
    settle();
    assert_eq!(filter().accessible_value().as_deref(), Some("Bookmarked 1"));
    assert!(row(&ui, "Chapter 7: Lanterns Under Ice").is_some());
    for hidden in [
        "Chapter 16: Night Survey",
        "Chapter 9: The Quiet Meridian",
        "Chapter 3: Paper Compass",
    ] {
        assert!(row(&ui, hidden).is_none(), "{hidden} is filtered out");
    }

    ui.set_detail_bookmarked_count(0);
    ui.set_items(ModelRc::new(VecModel::from(vec![chapters().remove(0)])));
    settle();
    assert!(has_label(&ui, "No bookmarked chapters"));
}

#[test]
fn the_toolbar_stays_under_the_title_bar_while_the_list_scrolls() {
    i_slint_backend_testing::init_no_event_loop();
    for width in [390., 1280.] {
        let ui = detail(width);
        ui.set_items(ModelRc::new(VecModel::from(
            (0..60)
                .map(|n| ItemRow {
                    title: format!("Chapter {n}").into(),
                    number: n.to_string().into(),
                    ..Default::default()
                })
                .collect::<Vec<_>>(),
        )));
        ui.window().set_size(LogicalSize::new(width, 800.));
        settle();
        let at = || {
            ElementHandle::find_by_element_type_name(&ui, "ChapterToolbar")
                .next()
                .unwrap()
                .absolute_position()
                .y
        };
        let scroll = |by: f32| {
            ElementHandle::find_by_element_id(&ui, "AppWindow::page-scroll")
                .next()
                .unwrap()
                .scroll(0., by);
            settle();
        };
        let start = at();
        scroll(-900.);
        let pinned = at();
        assert!(pinned < start && pinned > 40., "pinned at {pinned}");
        scroll(-200.);
        assert!((at() - pinned).abs() < 0.5, "stays at {pinned}");
        scroll(2000.);
        assert!((at() - start).abs() < 0.5, "returns to {start}");
    }
}

#[test]
fn chapter_rows_fit_phone_and_wide_windows() {
    i_slint_backend_testing::init_no_event_loop();
    for width in [320., 1280.] {
        let ui = detail(width);
        for kind in ["ChapterRow", "DownloadIconButton", "IconAction"] {
            for element in ElementHandle::find_by_element_type_name(&ui, kind) {
                let at = element.absolute_position();
                let size = element.size();
                assert!(
                    at.x >= -0.5 && at.x + size.width <= width + 0.5,
                    "{kind} {:?} overflows {width}px: {at:?} {size:?}",
                    element.accessible_label()
                );
            }
        }
        // Row buttons keep a 44px touch height.
        for element in ElementHandle::find_by_element_type_name(&ui, "DownloadIconButton") {
            assert!(element.size().height >= 44. && element.size().width >= 44.);
        }
        for title in ["Night Survey", "Lanterns Under Ice"] {
            let text = ElementHandle::find_by_accessible_label(&ui, title)
                .next()
                .unwrap();
            assert!(text.absolute_position().x + text.size().width <= width + 0.5);
        }
    }
}

#[test]
fn wide_screens_show_the_chapters_two_to_a_row() {
    i_slint_backend_testing::init_no_event_loop();
    let at = |ui: &AppWindow, title: &str| row(ui, title).expect(title).absolute_position();
    // Phones: one column in order.
    let phone = detail(390.);
    assert_eq!(
        at(&phone, "Chapter 16: Night Survey").x,
        at(&phone, "Chapter 3: Paper Compass").x
    );
    // Desktop: left then right on each row, so neighbours stay side by side.
    let desktop = detail(1280.);
    let (first, second) = (
        at(&desktop, "Chapter 16: Night Survey"),
        at(&desktop, "Chapter 9: The Quiet Meridian"),
    );
    let (third, fourth) = (
        at(&desktop, "Chapter 7: Lanterns Under Ice"),
        at(&desktop, "Chapter 3: Paper Compass"),
    );
    assert!((second.y - first.y).abs() < 0.5);
    assert!(second.x > first.x + 200.);
    assert_eq!(third.x, first.x);
    assert!(third.y > first.y);
    assert_eq!(fourth.x, second.x);
    assert!((fourth.y - third.y).abs() < 0.5);
}

/// Every item in the window, clipped ones too: `ElementHandle` skips those,
/// so it cannot tell whether an off-screen row was created.
fn item_count(ui: &AppWindow) -> usize {
    use i_slint_core::item_tree::ItemRc;
    let mut stack = vec![ItemRc::new_root(
        i_slint_core::window::WindowInner::from_pub(ui.window()).component(),
    )];
    let mut count = 0;
    while let Some(item) = stack.pop() {
        count += 1;
        stack.extend(item.next_sibling());
        stack.extend(item.first_child());
    }
    count
}

#[test]
fn long_lists_create_only_the_rows_near_the_screen() {
    i_slint_backend_testing::init_no_event_loop();
    for (width, columns) in [(390., 1), (1280., 2)] {
        let ui = detail(width);
        ui.set_items(ModelRc::new(VecModel::from(
            (0..1000)
                .map(|n| ItemRow {
                    title: format!("Chapter {n}").into(),
                    number: n.to_string().into(),
                    ..Default::default()
                })
                .collect::<Vec<_>>(),
        )));
        ui.window().set_size(LogicalSize::new(width, 800.));
        settle();
        // Every row that belongs on screen exists, and the others are only places.
        let check = |from: usize| {
            let rows: Vec<_> = ElementHandle::find_by_element_type_name(&ui, "ChapterRow")
                .map(|row| (row.accessible_label().unwrap(), row.absolute_position().y))
                .collect();
            let on_screen = rows
                .iter()
                .filter(|(_, y)| *y > -60. && *y < 800.)
                .map(|(label, _)| label["Chapter ".len()..].parse::<usize>().unwrap())
                .collect::<Vec<_>>();
            assert!(on_screen.windows(2).all(|pair| pair[1] == pair[0] + 1));
            assert!(on_screen[0] >= from, "starts at {}", on_screen[0]);
            // A place for each of the 1000 chapters, but not a row's 20+ items.
            let items = item_count(&ui);
            assert!(items < 10_000, "{items} items at {width}px");
            on_screen
        };
        assert_eq!(check(0)[0], 0);
        let scroll = |by: f32| {
            ElementHandle::find_by_element_id(&ui, "AppWindow::page-scroll")
                .next()
                .unwrap()
                .scroll(0., by);
            settle();
        };
        scroll(-9000.);
        let shown = check(100);
        assert!(shown.len() >= 13 * columns, "{shown:?}");
        // The page is as long as before: the end is still the last chapter.
        scroll(-90000.);
        assert_eq!(check(900).last(), Some(&999));
        scroll(90000.);
        assert_eq!(check(0)[0], 0);
    }
}
