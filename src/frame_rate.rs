//! Android: asks for the display's highest refresh rate while the interface
//! moves (`nova_android::frame_rate`).
use nova_android::frame_rate::{MotionRate, highest, request};
use slint::android::AndroidApp;
use std::cell::{OnceCell, RefCell};
use std::time::{Duration, Instant};

// The UI runs on the thread `android_main` was called on.
thread_local! {
    static APP: OnceCell<AndroidApp> = const { OnceCell::new() };
    static MOTION: RefCell<MotionRate> = RefCell::default();
    static STILL: slint::Timer = slint::Timer::default();
}

pub(crate) fn initialize(app: AndroidApp) {
    APP.with(|slot| {
        let _ = slot.set(app);
    });
}

fn ask(rate: Option<f32>) {
    // There is no window while the app is in the background.
    if let Some(window) = APP.with(|app| app.get()?.native_window()) {
        // SAFETY: `window` holds a reference to the native window.
        unsafe { request(window.ptr().as_ptr().cast(), rate) };
    }
}

/// Called after every rendered frame.
pub(crate) fn rendered() {
    if !MOTION.with_borrow_mut(|motion| motion.frame(Instant::now())) {
        return;
    }
    if let Some(rate) = highest() {
        ask(Some(rate));
    }
    STILL.with(|timer| {
        timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(250),
            || {
                if MOTION.with_borrow_mut(|motion| motion.settled(Instant::now())) {
                    ask(None);
                    STILL.with(slint::Timer::stop);
                }
            },
        );
    });
}
