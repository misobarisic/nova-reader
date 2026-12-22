//! Compile the actual vendored sample history and its private regressions with
//! the same public core types. The vendored crate is excluded from the workspace.
mod animations {
    pub use i_slint_core::animations::Instant;
}
mod lengths {
    pub use i_slint_core::lengths::{LogicalPx, LogicalVector};
}
#[allow(dead_code)] // Upstream's estimators use the parts this adapter does not.
#[rustfmt::skip]
#[path = "../vendor/i-slint-core/items/flickable/velocity_tracker/ring_buffer.rs"]
mod ring_buffer;
