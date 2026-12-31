//! The undo offer ends by itself, and each new offer gets the full time.
use i_slint_backend_testing::{init_integration_test_with_mock_time, mock_elapsed_time};
use nova_reader::AppWindow;
use slint::ComponentHandle;
use std::{cell::RefCell, rc::Rc, time::Duration};

fn advance(ms: u64) {
    for _ in 0..ms / 50 {
        mock_elapsed_time(Duration::from_millis(50));
    }
}

#[test]
fn an_undo_offer_expires_after_its_own_five_seconds() {
    init_integration_test_with_mock_time();
    let ui = AppWindow::new().unwrap();
    let expired = Rc::new(RefCell::new(Vec::new()));
    let (seen, weak) = (expired.clone(), ui.as_weak());
    ui.on_undo_expired(move |serial| {
        seen.borrow_mut().push(serial);
        // As `take_undo` does.
        weak.unwrap().set_undo_visible(false);
    });
    ui.show().unwrap();
    let offer = |serial| {
        ui.set_undo_message("Removed".into());
        ui.set_undo_serial(serial);
        ui.set_undo_visible(true);
    };

    offer(1);
    advance(4_500);
    assert!(expired.borrow().is_empty());
    advance(1_000);
    assert_eq!(*expired.borrow(), [1]);

    // A second offer replaces the first and starts over.
    offer(2);
    advance(3_000);
    offer(3);
    advance(4_500);
    assert_eq!(*expired.borrow(), [1]);
    advance(1_000);
    assert_eq!(*expired.borrow(), [1, 3]);

    // One that was used does not expire.
    offer(4);
    advance(1_000);
    ui.set_undo_visible(false);
    advance(6_000);
    assert_eq!(*expired.borrow(), [1, 3]);
}
