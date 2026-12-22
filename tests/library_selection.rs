//! My Library's select mode and the Pick for me sheet, driven through the
//! window: what each gesture, key and button asks Rust to do.
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use nova_reader::{AppWindow, ItemRow, LibraryBridge, LibrarySelectCategory};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalSize, Model, ModelRc, VecModel};
use std::{cell::RefCell, rc::Rc, time::Duration};

type Calls = Rc<RefCell<Vec<String>>>;

fn settle() {
    for _ in 0..40 {
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(16));
    }
}
fn find(ui: &AppWindow, label: &str, role: AccessibleRole) -> Option<ElementHandle> {
    ElementHandle::find_by_accessible_label(ui, label)
        .find(|element| element.accessible_role() == Some(role))
}
fn button(ui: &AppWindow, label: &str) -> ElementHandle {
    find(ui, label, AccessibleRole::Button).unwrap_or_else(|| panic!("missing {label}"))
}
fn press(ui: &AppWindow, label: &str) {
    button(ui, label).invoke_accessible_default_action();
    settle();
}
fn click(ui: &AppWindow, label: &str) {
    button(ui, label).mock_single_click(PointerEventButton::Left);
    settle();
}
fn key(ui: &AppWindow, text: impl Into<slint::SharedString>) {
    let text = text.into();
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text });
    settle();
}
fn holding(ui: &AppWindow, modifier: Key, act: impl FnOnce()) {
    ui.window().dispatch_event(WindowEvent::KeyPressed {
        text: modifier.into(),
    });
    act();
    ui.window().dispatch_event(WindowEvent::KeyReleased {
        text: modifier.into(),
    });
    settle();
}

/// A Library of six titles; every select callback is written down.
fn library() -> (AppWindow, Calls) {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    ui.set_items(ModelRc::new(VecModel::from(
        (0..6)
            .map(|index| ItemRow {
                title: format!("Book {index}").into(),
                series_key: format!("book-{index}").into(),
                bookmarked: true,
                ..Default::default()
            })
            .collect::<Vec<_>>(),
    )));
    let calls = Calls::default();
    let bridge = ui.global::<LibraryBridge>();
    macro_rules! record {
        ($register:ident, |$($arg:ident),*| $text:expr) => {{
            let calls = calls.clone();
            bridge.$register(move |$($arg),*| calls.borrow_mut().push($text));
        }};
        ($register:ident, $text:literal) => {{
            let calls = calls.clone();
            bridge.$register(move || calls.borrow_mut().push($text.into()));
        }};
    }
    record!(on_select_start, |key| format!("start {key}"));
    record!(on_select_toggle, |index, range| format!(
        "toggle {index} {range}"
    ));
    record!(on_select_all, "all");
    record!(on_select_categories_open, "categories-open");
    record!(on_select_category_toggled, |id| format!("category {id}"));
    record!(on_select_action, |action| action.to_string());
    record!(on_pick_changed, "changed");
    record!(on_pick_another, "another");
    record!(on_pick_open_title, "open");
    let weak = ui.as_weak();
    bridge.on_select_stop({
        let calls = calls.clone();
        move || {
            calls.borrow_mut().push("stop".into());
            weak.unwrap().global::<LibraryBridge>().set_selecting(false);
        }
    });
    let weak = ui.as_weak();
    bridge.on_pick_start(move || weak.unwrap().global::<LibraryBridge>().set_pick_open(true));
    let weak = ui.as_weak();
    bridge.on_pick_close(move || weak.unwrap().global::<LibraryBridge>().set_pick_open(false));
    let opened = calls.clone();
    ui.on_open_item(move |index| opened.borrow_mut().push(format!("open-item {index}")));
    ui.set_section(0);
    ui.show().unwrap();
    (ui, calls)
}

/// What Rust publishes while `selected` titles are picked.
fn selecting(ui: &AppWindow, selected: &[usize], hidden: i32) {
    let bridge = ui.global::<LibraryBridge>();
    bridge.set_selecting(true);
    bridge.set_selected_count(selected.len() as i32 + hidden);
    bridge.set_selected_hidden(hidden);
    bridge.set_can_select_all(true);
    bridge.set_selected_chapters(true);
    let rows = ui.get_items();
    for index in 0..rows.row_count() {
        let mut row = rows.row_data(index).unwrap();
        row.selected = selected.contains(&index);
        rows.set_row_data(index, row);
    }
    settle();
}

fn taken(calls: &Calls) -> Vec<String> {
    std::mem::take(&mut calls.borrow_mut())
}

#[test]
fn titles_are_picked_by_menu_tap_and_modifier_clicks() {
    let (ui, calls) = library();
    for (width, height) in [(390., 844.), (1120., 780.)] {
        ui.window().set_size(LogicalSize::new(width, height));
        settle();
        // From the title menu.
        button(&ui, "Book 1").mock_single_click(PointerEventButton::Right);
        settle();
        press(&ui, "Select");
        assert_eq!(taken(&calls), ["start book-1"]);
        assert!(!ui.get_title_menu_open());
        // Ctrl and Shift clicks need no menu; a plain click still opens.
        holding(&ui, Key::Control, || click(&ui, "Book 2"));
        holding(&ui, Key::Shift, || click(&ui, "Book 4"));
        click(&ui, "Book 0");
        assert_eq!(
            taken(&calls),
            ["toggle 2 false", "toggle 4 true", "open-item 0"]
        );

        selecting(&ui, &[1, 2], 3);
        assert!(
            ElementHandle::find_by_accessible_label(&ui, "5 selected")
                .next()
                .is_some()
        );
        assert_eq!(button(&ui, "Book 1").accessible_checked(), Some(true));
        assert_eq!(button(&ui, "Book 3").accessible_checked(), Some(false));
        // A tap picks now, and there is no menu.
        click(&ui, "Book 3");
        button(&ui, "Book 3").mock_single_click(PointerEventButton::Right);
        settle();
        assert!(!ui.get_title_menu_open());
        press(&ui, "Select all");
        assert_eq!(taken(&calls), ["toggle 3 false", "all"]);
        holding(&ui, Key::Control, || key(&ui, "a"));
        assert_eq!(taken(&calls), ["all"]);
        press(&ui, "Close selection");
        assert_eq!(taken(&calls), ["stop"]);
        assert_eq!(button(&ui, "Book 3").accessible_checked(), Some(false));
    }
}

#[test]
fn the_bar_acts_once_and_back_closes_its_sheets_first() {
    let (ui, calls) = library();
    let bridge = ui.global::<LibraryBridge>();
    bridge.set_select_categories(ModelRc::new(VecModel::from(vec![
        LibrarySelectCategory {
            id: "weekend".into(),
            label: "Weekend".into(),
            mark: 2,
        },
        LibrarySelectCategory {
            id: "later".into(),
            label: "Later".into(),
            mark: 1,
        },
    ])));
    for (width, height) in [(390., 844.), (1120., 780.)] {
        ui.window().set_size(LogicalSize::new(width, height));
        selecting(&ui, &[0, 1], 0);
        for label in ["Status", "Read", "Unread", "Categories", "Remove"] {
            let size = button(&ui, label).size();
            assert!(
                size.width >= 44. && size.height >= 44.,
                "{label} at {width}px: {size:?}"
            );
        }
        press(&ui, "Read");
        press(&ui, "Unread");
        press(&ui, "Remove");
        assert_eq!(taken(&calls), ["read", "unread", "remove"]);

        press(&ui, "Status");
        press(&ui, "Mark as completed");
        assert_eq!(taken(&calls), ["status:7"]);
        press(&ui, "Status");
        assert!(find(&ui, "Mark dropped", AccessibleRole::Button).is_some());
        key(&ui, Key::Escape);
        assert!(find(&ui, "Mark dropped", AccessibleRole::Button).is_none());
        assert!(bridge.get_selecting(), "Escape closes only the sheet");
        assert!(taken(&calls).is_empty());

        press(&ui, "Categories");
        let category = |label: &str| find(&ui, label, AccessibleRole::Checkbox).unwrap();
        assert_eq!(category("Weekend").accessible_checked(), Some(true));
        let mixed = category("Later, on some of the titles");
        assert_eq!(mixed.accessible_checked(), Some(false));
        mixed.invoke_accessible_default_action();
        press(&ui, "Apply");
        assert_eq!(
            taken(&calls),
            ["categories-open", "category later", "categories"]
        );
        press(&ui, "Categories");
        press(&ui, "Cancel");
        assert_eq!(taken(&calls), ["categories-open"], "Cancel applies nothing");
        assert!(find(&ui, "Apply", AccessibleRole::Button).is_none());

        // Nothing to mark, then nothing selected: the actions are off.
        bridge.set_selected_chapters(false);
        settle();
        assert_eq!(button(&ui, "Read").accessible_enabled(), Some(false));
        assert_eq!(button(&ui, "Status").accessible_enabled(), Some(true));
        selecting(&ui, &[], 0);
        press(&ui, "Remove");
        assert!(taken(&calls).is_empty());
        key(&ui, Key::Back);
        assert_eq!(taken(&calls), ["stop"]);
        assert_eq!(ui.get_section(), 0);
    }
}

#[test]
fn pick_for_me_changes_filters_and_opens_the_title() {
    let (ui, calls) = library();
    let bridge = ui.global::<LibraryBridge>();
    bridge.set_pick_genres(ModelRc::new(VecModel::from(vec![
        "Any genre".into(),
        "Action".into(),
    ])));
    bridge.set_pick_found(true);
    bridge.set_pick_count(2);
    bridge.set_pick_title("Night Survey".into());
    bridge.set_pick_facts("Manga · 24 chapters".into());
    let radio = |label: &str| find(&ui, label, AccessibleRole::RadioButton).unwrap();
    for (width, height) in [(360., 640.), (390., 844.), (1120., 780.)] {
        ui.window().set_size(LogicalSize::new(width, height));
        settle();
        bridge.set_pick_type(0);
        bridge.set_pick_chapters(0);
        bridge.set_pick_unfinished(true);
        press(&ui, "Pick for me");
        assert!(bridge.get_pick_open());
        for label in ["Another one", "Open", "Close"] {
            let element = button(&ui, label);
            assert!(element.size().height >= 44., "{label}");
            // In view without scrolling, above the phone's navigation.
            let bottom = element.absolute_position().y + element.size().height;
            assert!(
                bottom <= height - ui.get_bottom_navigation_height(),
                "{label} ends at {bottom} of {height}"
            );
        }
        radio("Webtoon").invoke_accessible_default_action();
        settle();
        assert_eq!(bridge.get_pick_type(), 2);
        assert_eq!(radio("Webtoon").accessible_checked(), Some(true));
        // Again changes nothing, so it does not start over.
        radio("Webtoon").invoke_accessible_default_action();
        radio("Up to 25").invoke_accessible_default_action();
        assert_eq!(bridge.get_pick_chapters(), 1);
        find(&ui, "Only what I haven't finished", AccessibleRole::Switch)
            .unwrap()
            .invoke_accessible_default_action();
        assert!(!bridge.get_pick_unfinished());
        press(&ui, "Another one");
        assert_eq!(taken(&calls), ["changed", "changed", "changed", "another"]);
        // Only one fits: there is no other to show.
        bridge.set_pick_count(1);
        settle();
        assert_eq!(button(&ui, "Another one").accessible_enabled(), Some(false));
        bridge.set_pick_count(2);
        key(&ui, Key::Escape);
        assert!(!bridge.get_pick_open());
        press(&ui, "Pick for me");
        press(&ui, "Open");
        assert_eq!(taken(&calls), ["open"]);
        bridge.set_pick_open(false);
        settle();
    }
}
