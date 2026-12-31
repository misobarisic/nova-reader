//! A preference shows at once and reaches storage from the writer thread.
use nova_reader::{Anim, AppWindow, Appearance, CaptureSettings, appearance, capture_settings};
use slint::ComponentHandle;
use std::time::{Duration, Instant};

fn stored(key: &str) -> String {
    nova_storage::try_get_str(&reader_domain::profile::key(key))
        .unwrap()
        .unwrap_or_default()
}

#[test]
fn edits_show_at_once_and_are_stored_by_the_writer() {
    i_slint_backend_testing::init_integration_test_with_system_time();
    let root = tempfile::tempdir().unwrap();
    nova_storage::init_at(root.path());
    let ui = AppWindow::new().unwrap();
    appearance::init(&ui).unwrap();
    capture_settings::init(&ui).unwrap();
    let look = ui.global::<Appearance>();
    let captures = ui.global::<CaptureSettings>();
    let animations = ui.global::<Anim>().get_enabled();
    look.invoke_setting_changed("animations".into(), i32::from(!animations));
    for quality in 60..80 {
        captures.invoke_settings_changed("jpeg_quality".into(), quality);
    }
    assert_eq!(ui.global::<Anim>().get_enabled(), !animations);
    assert_eq!(captures.get_jpeg_quality(), 79.);
    // A reload while a save waits keeps the edit.
    capture_settings::init(&ui).unwrap();
    assert_eq!(captures.get_jpeg_quality(), 79.);

    let started = Instant::now();
    let saved = move || {
        stored("reader:captures").contains("\"jpeg_quality\":79")
            && stored("reader:appearance").contains(&format!("\"animations\":{}", !animations))
    };
    std::thread::spawn(move || {
        while !saved() && started.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(5));
        }
        slint::quit_event_loop().unwrap();
    });
    slint::run_event_loop().unwrap();
    assert!(saved(), "{}", stored("reader:captures"));
    assert_eq!(captures.get_jpeg_quality(), 79.);
    assert_eq!(ui.global::<Anim>().get_enabled(), !animations);
}
