# Nova Reader patch to i-slint-core 1.19.1

This directory is the exact crates.io `i-slint-core` 1.19.1 package, with the
input corrections below and this provenance note added. Its original `LICENSES/`, package
metadata and upstream source attribution are retained.

- Upstream: <https://github.com/slint-ui/slint>, version 1.19.1.
- Registry package: <https://crates.io/crates/i-slint-core/1.19.1>.
- Published archive SHA-256:
  `8764dedbc051cd5813c320dfe91e0c5be99169f171e1385c6fc183ae7e1b90ba`.

`input.rs` now emits each raw two-finger pinch delta as the current distance
scale divided by the previous scale, minus one. `ScaleRotateGestureHandler`
accumulates by multiplying `(1 + delta)`, so additive scale differences drift
and a 2× → 1× movement zeros the accumulator permanently until fingers lift.
The source regression checks actual distances 1× → 1.5× → 2× → 1× → 1.5× → 1×,
then 4× → coincident fingers → 1× → 2×. The effective scale is floored at both
`f32::EPSILON` and `last_scale * f32::EPSILON`, and that same effective scale is
stored for the next event. This keeps the relative factor representable above
zero even after a large contraction, and restores the correct absolute scale
when fingers separate again.

When one finger leaves before pinch recognition, `TwoFingersDown` now emits
`Exit` and clears primary ownership instead of synthesizing a fresh press for
the remaining existing finger. Its moves/release stay suppressed, preventing
an aborted two-finger interaction from becoming a tap, hold or page drag. The
source regression covers both lift orders, cancellation and a fresh contact
after both fingers release. Recognized pinch lifecycle events are unchanged.

`items/flickable/velocity_tracker.rs` requires at least 8 milliseconds between
the oldest and newest velocity samples before starting a release fling; each
estimator reports that span from its `ring_buffer.rs`. Without an `event_time`
from the backend, timestamps are millisecond-quantized UI delivery times, so
queued motion drained across one clock tick could turn a few 20 px deltas into
an enormous fling. Such a short window now yields no velocity without changing
the drag itself. Eight milliseconds covers approximately two 240 Hz intervals.
Slint 1.19 passes the real event times on Android, which leaves this rule for
the other backends. A source test covers the span, compiled by the workspace
adapter `tests/flick_velocity.rs`; `tests/reader_gestures.rs` exercises the
burst and an ordinary fling through the real AppWindow touch path.

This is a minimum observation window, not a maximum-speed policy or a recovery
of physical event timestamps: queued delivery spanning 8 ms or more can still
produce an inaccurate estimate. Platform backends, renderer behavior and
deceleration are unchanged. Remove these patches when the pinned upstream
version includes the corresponding input corrections.

`items/flickable.rs` makes a Flickable that pans along one axis only refuse
a drag that leans clearly towards the other axis
(`should_capture_mouse_direction`): horizontal needs the horizontal distance
past the threshold and at least the vertical one, vertical the reverse. An
exactly diagonal drag, and Flickables that pan both ways (a zoomed reader
page), keep upstream behaviour. Upstream claims on either axis passing the 8 px
threshold, so a sideways flick on a horizontal rail inside a vertical list
(History's "Pick up where you left off", Browse rails and chip rows) was taken
over by the list once the finger drifted 8 px vertically: the page moved and
the rail stopped or skipped. `tests/nested_flick.rs` drags a rail diagonally
inside a list and checks only the rail moves, and that a vertical drag still
scrolls the list.

`input.rs` and `window.rs` deliver a held-back press as soon as it becomes a
drag nobody claimed. A Flickable or SwipeGestureHandler holds each press for
100 ms before the items inside see it. A sideways flick inside a vertical list
that ended sooner was lost: the rail or swipe handler inside only got the press
on release, and the card under the finger could count it as a tap. Now, once
the pointer has moved more than 8 px and the item holding the press has not
taken the drag, the press goes through at once, followed by the move. Drags the
holding item takes, taps and holds are unchanged.

A SwipeGestureHandler that held the press back and found nothing inside to take
it now keeps the drag, as it already did when it was not the item holding it.
Before, moves reached it only while they stayed inside its geometry, so the
16 px strips along Library's screen edges never saw a swipe leave them. An item
the pointer reaches outside the strip does not end the gesture either, and once
the handler is swiping the release no longer replays the held press as a tap
(1.19 replays it otherwise).
`tests/nested_flick.rs` covers both.

When a second finger lands during a held-back press, `TouchState` releases the
first one under the second one's id. Upstream 1.19 resolves a held press only for
a release with the same id, so the press arrived later without a release and
could open a hold menu during a pinch. Any touch release now resolves it, as in
1.18. The controls still see the second id, which `ReaderImageInteraction` uses
to ignore that release.

Once the item holding the pointer gets the release, a move at the same place
refreshes what is hovered. Upstream it carries the lifted finger's id, so an item
that follows a finger before its held-back press took it for a new touch. That
move now has no finger (id 0), as in Nova; `tests/lifted_finger.rs` covers it.

`window.rs` reveals a control that gets focus out of view at once, as in 1.18.
Upstream 1.19 glides there, which adds to the pages' own scrolling.
