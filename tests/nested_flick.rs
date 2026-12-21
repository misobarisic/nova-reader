//! A horizontal rail inside a vertical list: a mostly sideways drag moves the
//! rail only, and a vertical drag still scrolls the list (see the Flickable
//! note in `vendor/i-slint-core/NOVA_PATCH.md`). Flicks shorter than the hold
//! on a press count too, as do swipes that leave the strip they started on.
use i_slint_backend_testing::{ElementHandle, TestingBackend, TestingBackendOptions};
use nova_reader::{Anim, AppWindow, ItemRow, ShelfEntry, TimelineBridge, TimelineEntry};
use slint::platform::{PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, LogicalSize, ModelRc, VecModel};
use std::{cell::RefCell, rc::Rc, time::Duration};

fn tick(ui: &AppWindow) {
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(16));
    let _ = ui.window().take_snapshot();
}

fn drag(ui: &AppWindow, from: (f32, f32), step: (f32, f32), steps: usize) {
    let window = ui.window();
    let at = |x: f32, y: f32| LogicalPosition::new(x, y);
    window.dispatch_event(WindowEvent::PointerPressed {
        position: at(from.0, from.1),
        button: PointerEventButton::Left,
    });
    tick(ui);
    for n in 1..=steps {
        let n = n as f32;
        window.dispatch_event(WindowEvent::PointerMoved {
            position: at(from.0 + step.0 * n, from.1 + step.1 * n),
        });
        tick(ui);
    }
    let end = at(
        from.0 + step.0 * steps as f32,
        from.1 + step.1 * steps as f32,
    );
    window.dispatch_event(WindowEvent::PointerReleased {
        position: end,
        button: PointerEventButton::Left,
    });
    for _ in 0..60 {
        tick(ui);
    }
}

fn card(ui: &AppWindow, title: &str) -> LogicalPosition {
    ElementHandle::find_by_accessible_label(ui, &format!("{title}, Ch. 1, Ready"))
        .next()
        .expect(title)
        .absolute_position()
}

fn platform() {
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        mock_time: true,
        threading: false,
        renderer_name: Some("software".into()),
        ..Default::default()
    })))
    .unwrap();
}

fn history() -> AppWindow {
    platform();
    let ui = AppWindow::new().unwrap();
    ui.global::<Anim>().set_enabled(false);
    let bridge = ui.global::<TimelineBridge>();
    bridge.set_shelf(ModelRc::new(VecModel::from(
        (0..6)
            .map(|i| ShelfEntry {
                title: format!("Shelf {i}").into(),
                headline: "Ch. 1".into(),
                detail: "Ready".into(),
                ..Default::default()
            })
            .collect::<Vec<_>>(),
    )));
    // A list well taller than the window, so it can scroll.
    let lines: Vec<_> = (0..40)
        .map(|i| TimelineEntry {
            kind: 5,
            index: i,
            y: 312. + i as f32 * 124.,
            height: 116.,
            last: true,
            progress: -1.,
            title: format!("Series {i}").into(),
            ..Default::default()
        })
        .collect();
    bridge.set_list_top(312.);
    bridge.set_content_height(312. + 40. * 124.);
    bridge.set_entries(ModelRc::new(VecModel::from(lines.clone())));
    bridge.set_shown(ModelRc::new(VecModel::from(lines)));
    ui.set_section(2);
    ui.show().unwrap();
    ui.window().set_size(LogicalSize::new(390., 844.));
    for _ in 0..30 {
        tick(&ui);
    }
    ui
}

#[test]
fn rails_keep_sideways_drags_and_lists_keep_vertical_ones() {
    let ui = history();
    let before = card(&ui, "Shelf 1");
    // Mostly sideways with a vertical drift well past the 8px threshold.
    drag(&ui, (before.x + 40., before.y + 60.), (-12., 3.), 12);
    let after = card(&ui, "Shelf 1");
    assert!(
        after.x < before.x - 60.,
        "the rail follows the drag: {before:?} -> {after:?}"
    );
    assert!(
        (after.y - before.y).abs() < 0.5,
        "the list stays put: {before:?} -> {after:?}"
    );
    // A vertical drag on the rail still scrolls the list.
    drag(&ui, (200., after.y + 60.), (1., -12.), 12);
    let scrolled = card(&ui, "Shelf 1");
    assert!(
        scrolled.y < after.y - 60.,
        "the list scrolls: {after:?} -> {scrolled:?}"
    );
}

#[test]
fn a_flick_shorter_than_the_press_hold_moves_the_rail() {
    let ui = history();
    let before = card(&ui, "Shelf 1");
    drag(&ui, (before.x + 40., before.y + 60.), (-30., 2.), 3);
    // The fling may carry it off screen altogether.
    let after = ElementHandle::find_by_accessible_label(&ui, "Shelf 1, Ch. 1, Ready")
        .next()
        .map(|card| card.absolute_position().x);
    assert!(
        after.is_none_or(|x| x < before.x - 40.),
        "the rail follows a 48ms flick: {before:?} -> {after:?}"
    );
}

#[test]
fn quick_and_edge_swipes_change_the_library_category() {
    platform();
    let ui = AppWindow::new().unwrap();
    ui.global::<Anim>().set_enabled(false);
    ui.set_section(0);
    ui.set_categories(ModelRc::new(VecModel::from(
        ["All", "Reading", "Later"].map(Into::into).to_vec(),
    )));
    ui.set_items(ModelRc::new(VecModel::from(
        (0..40)
            .map(|i| ItemRow {
                title: format!("Series {i}").into(),
                ..Default::default()
            })
            .collect::<Vec<_>>(),
    )));
    ui.set_category_index(1);
    let picks = Rc::new(RefCell::new(Vec::new()));
    ui.on_category_selected({
        let picks = picks.clone();
        move |index| picks.borrow_mut().push(index)
    });
    let opened = Rc::new(RefCell::new(Vec::new()));
    ui.on_open_item({
        let opened = opened.clone();
        move |index| opened.borrow_mut().push(index)
    });
    ui.show().unwrap();
    ui.window().set_size(LogicalSize::new(390., 844.));
    for _ in 0..30 {
        tick(&ui);
    }
    for (name, from, step, steps, expected) in [
        ("short flick left", (300., 500.), (-30., 1.), 3, 2),
        ("short flick right", (90., 500.), (30., 1.), 3, 0),
        ("from the right edge", (386., 500.), (-20., 0.), 12, 2),
        ("from the left edge", (4., 500.), (20., 0.), 12, 0),
        ("flick from the right edge", (386., 500.), (-30., 0.), 3, 2),
    ] {
        ui.set_category_index(1);
        for _ in 0..30 {
            tick(&ui);
        }
        picks.borrow_mut().clear();
        drag(&ui, from, step, steps);
        assert_eq!(*picks.borrow(), [expected], "{name}");
    }
    assert!(opened.borrow().is_empty(), "a flick is not a tap");
}
