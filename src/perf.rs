//! Slow UI-thread steps, named in the saved log (ported from Nova's
//! `src/app/perf.rs`). The Slint thread also reads input: on Android a step
//! that holds it for seconds while a tap or key waits gets the app killed as
//! not responding, and shorter ones stall page turns and scrolling. Steps of
//! [`SLOW`] or more are logged, each at most once per [`REPORT_EVERY`].
use std::collections::HashMap;
use std::panic::Location;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// Long enough to be felt as a hitch; far below an ANR.
const SLOW: Duration = Duration::from_millis(100);
/// One line per step this often, however slow it stays.
const REPORT_EVERY: Duration = Duration::from_secs(10);

static READING: AtomicBool = AtomicBool::new(false);
static REPORTED: LazyLock<Mutex<HashMap<&'static str, Instant>>> = LazyLock::new(Mutex::default);
static POSTED: LazyLock<Mutex<HashMap<(&'static str, u32), Instant>>> =
    LazyLock::new(Mutex::default);

/// A book is open (section 6): the log line says so.
pub(crate) fn set_reading(reading: bool) {
    READING.store(reading, Ordering::Relaxed);
}

fn due<K: std::hash::Hash + Eq>(reported: &Mutex<HashMap<K, Instant>>, key: K) -> bool {
    let now = Instant::now();
    let mut reported = reported.lock().unwrap_or_else(|e| e.into_inner());
    let due = reported
        .get(&key)
        .is_none_or(|last| now.duration_since(*last) >= REPORT_EVERY);
    if due {
        reported.insert(key, now);
    }
    due
}

/// Note that `operation` held the UI thread for `took`.
pub(crate) fn note_slow(operation: &'static str, took: Duration) {
    if took >= SLOW && due(&REPORTED, operation) {
        tracing::info!(
            operation,
            took_ms = took.as_millis() as u64,
            reading = READING.load(Ordering::Relaxed),
            "slow UI step"
        );
    }
}

/// Times a scope on the UI thread: `let _t = perf::Timer::new("ui.render");`
pub(crate) struct Timer {
    operation: &'static str,
    start: Instant,
}

impl Timer {
    pub(crate) fn new(operation: &'static str) -> Self {
        Self {
            operation,
            start: Instant::now(),
        }
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        note_slow(self.operation, self.start.elapsed());
    }
}

/// Run work a worker posted to the UI thread, naming where it was posted
/// from when it is slow.
pub(crate) fn posted(from: &'static Location<'static>, work: impl FnOnce()) {
    let start = Instant::now();
    work();
    let took = start.elapsed();
    if took >= SLOW && due(&POSTED, (from.file(), from.line())) {
        tracing::info!(
            operation = "ui.posted",
            from = %from,
            took_ms = took.as_millis() as u64,
            reading = READING.load(Ordering::Relaxed),
            "slow UI step"
        );
    }
}

/// `upgrade_in_event_loop`, timed by [`posted`] under the caller's location.
pub(crate) trait OnUi<T> {
    fn on_ui(&self, work: impl FnOnce(T) + Send + 'static) -> Result<(), slint::EventLoopError>;
}

impl<T: slint::ComponentHandle + 'static> OnUi<T> for slint::Weak<T> {
    #[track_caller]
    fn on_ui(&self, work: impl FnOnce(T) + Send + 'static) -> Result<(), slint::EventLoopError> {
        let from = Location::caller();
        self.upgrade_in_event_loop(move |ui| posted(from, move || work(ui)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_step_is_reported_at_most_once_per_interval() {
        let reported = Mutex::new(HashMap::new());
        assert!(due(&reported, "a"));
        assert!(!due(&reported, "a"));
        assert!(due(&reported, "b"));
    }
}
