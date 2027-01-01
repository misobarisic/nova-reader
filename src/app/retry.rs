//! Which failed image and chapter fetches are tried again, and when.
use super::*;

// Reader images come from flaky sources; a transient 5xx/network blip should
// not force the reader to leave and reopen the chapter. Attempts are bounded
// so a genuinely broken page settles into the visible, manual-retry state.
const IMAGE_RETRY_DELAYS_MS: [u64; 4] = [800, 2_500, 6_000, 15_000];

// 429 is a rate limit, not a blip: wait considerably longer before retrying so
// the reader does not amplify the source's throttling.
const RATE_LIMITED_RETRY_FACTOR: u64 = 5;

fn http_status(message: &str) -> Option<u16> {
    let start = message.find("http ")? + "http ".len();
    message[start..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .ok()
}

/// Auth, not-found, unsupported/corrupt images and admission limits need a
/// different action than waiting; only transport-level failures are retried.
pub(super) fn transient_image_error(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    // Checked before the permanent markers: "rate limited" also contains
    // "limit", but throttling is exactly the case bounded backoff should handle.
    if message.contains("rate limited") {
        return true;
    }
    for permanent in [
        "not found",
        "authentication required",
        "challenge required",
        "unavailable",
        "cancelled",
        "unsupported",
        "exceeds",
        "limit",
        "corrupt",
        "invalid image",
        "could not decode",
    ] {
        if message.contains(permanent) {
            return false;
        }
    }
    if let Some(status) = http_status(&message) {
        return status == 408 || status == 429 || (500..600).contains(&status);
    }
    [
        "network request failed",
        "timed out",
        "timeout",
        "connection reset",
        "connection refused",
        "connection closed",
        "broken pipe",
        "unexpected eof",
        "transfer failed",
    ]
    .iter()
    .any(|transient| message.contains(transient))
}

const DOWNLOAD_RETRY_DELAYS_MS: [u64; 3] = [2_000, 6_000, 15_000];

fn rate_limited_image_error(message: &str) -> bool {
    message.to_ascii_lowercase().contains("rate limited")
}

/// Next backoff for `attempt` (0 = first retry). `None` exhausts the budget or
/// marks the failure permanent.
pub(super) fn image_retry_delay(message: &str, attempt: usize) -> Option<std::time::Duration> {
    if !transient_image_error(message) {
        return None;
    }
    let base = *IMAGE_RETRY_DELAYS_MS.get(attempt)?;
    let millis = if rate_limited_image_error(message) {
        base.saturating_mul(RATE_LIMITED_RETRY_FACTOR)
    } else {
        base
    };
    Some(std::time::Duration::from_millis(millis))
}

/// Downloads see the same source failures as reader images but run on a shared
/// queue thread; a short in-place backoff keeps a 5xx/network blip from failing
/// a chapter that would otherwise need a manual Retry.
pub(super) fn download_retry_delay(message: &str, attempt: usize) -> Option<std::time::Duration> {
    if !transient_image_error(message) {
        return None;
    }
    let base = *DOWNLOAD_RETRY_DELAYS_MS.get(attempt)?;
    let millis = if rate_limited_image_error(message) {
        base.saturating_mul(RATE_LIMITED_RETRY_FACTOR)
    } else {
        base
    };
    Some(std::time::Duration::from_millis(millis))
}

pub(super) fn sleep_cancellable(cancel: &CancelToken, delay: std::time::Duration) -> bool {
    let step = std::time::Duration::from_millis(100);
    let mut remaining = delay;
    while !remaining.is_zero() {
        if cancel.is_cancelled() {
            return false;
        }
        let slice = remaining.min(step);
        std::thread::sleep(slice);
        remaining -= slice;
    }
    !cancel.is_cancelled()
}
