//! After a finger lifts, nothing follows it any more (see the `input.rs` note
//! in `vendor/i-slint-core/NOVA_PATCH.md`).
use i_slint_core::{input::TouchPhase, lengths::LogicalPoint, platform::InternalEvent};
use slint::ComponentHandle;
use slint::platform::WindowEvent;
use std::{cell::RefCell, rc::Rc};

slint::slint! {
    export component Probe inherits Window {
        callback seen(int, int);
        width: 200px; height: 200px;
        TouchArea {
            pointer-event(event) => {
                root.seen(event.kind == PointerEventKind.down ? 0
                    : event.kind == PointerEventKind.move ? 1
                    : event.kind == PointerEventKind.up ? 2 : 3, event.touch-finger-id);
            }
        }
    }
}

#[test]
fn the_move_after_a_release_names_no_finger() {
    i_slint_backend_testing::init_integration_test_with_mock_time();
    let ui = Probe::new().unwrap();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    ui.on_seen(move |kind, finger| log.borrow_mut().push((kind, finger)));
    ui.show().unwrap();
    for (y, phase) in [
        (100., TouchPhase::Started),
        (120., TouchPhase::Moved),
        (120., TouchPhase::Ended),
    ] {
        ui.window()
            .dispatch_event(WindowEvent::internal(InternalEvent::Touch {
                id: 1,
                position: LogicalPoint::new(100., y),
                phase,
                event_time: None,
                history: Default::default(),
            }));
    }
    let seen = seen.borrow();
    let up = seen.iter().position(|(kind, _)| *kind == 2).expect("up");
    assert!(
        seen[..=up].iter().all(|(_, finger)| *finger != 0),
        "{seen:?}"
    );
    assert!(
        seen[up + 1..].iter().all(|(_, finger)| *finger == 0),
        "{seen:?}"
    );
}
