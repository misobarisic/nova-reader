//! Opt-in software snapshots of the production Library, including its pinned
//! category header. The cover images are deterministic colored fixtures.
use i_slint_backend_testing::{
    AccessibleRole, ElementHandle, TestingBackend, TestingBackendOptions,
};
use nova_reader::{
    Anim, AppWindow, Appearance, ItemRow, LibraryBridge, LibraryFilterOption, LibraryFilterSection,
};
use slint::{ComponentHandle, LogicalSize, ModelRc, VecModel};
use std::{path::Path, time::Duration};

fn settle() {
    for _ in 0..32 {
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(16));
    }
}
fn element(ui: &AppWindow, id: &str) -> ElementHandle {
    ElementHandle::find_by_element_id(ui, id)
        .next()
        .unwrap_or_else(|| panic!("missing {id}"))
}
fn category(ui: &AppWindow) -> ElementHandle {
    // A lane tab reads "Reading, N titles".
    ElementHandle::find_by_element_type_name(ui, "CategoryTab")
        .find(|item| {
            item.accessible_label()
                .is_some_and(|label| label.starts_with("Reading"))
        })
        .expect("production Reading category")
}
/// NOVA_READER_PREVIEW_COVERS: a folder of images to use instead of the
/// coloured fixtures.
fn covers() -> Vec<slint::Image> {
    let mut files: Vec<_> = std::env::var_os("NOVA_READER_PREVIEW_COVERS")
        .and_then(|dir| std::fs::read_dir(dir).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    files.sort();
    let images: Vec<_> = files
        .iter()
        .filter_map(|path| image::open(path).ok())
        .take(24)
        .map(|image| {
            let image = image.to_rgb8();
            slint::Image::from_rgb8(slint::SharedPixelBuffer::clone_from_slice(
                image.as_raw(),
                image.width(),
                image.height(),
            ))
        })
        .collect();
    if images.is_empty() {
        (0..6).map(cover).collect()
    } else {
        images
    }
}
fn option(section: i32, label: &str, count: i32, selected: bool) -> LibraryFilterOption {
    LibraryFilterOption {
        section,
        key: label.into(),
        label: label.into(),
        count,
        selected,
    }
}
/// The design board's filter sheet.
fn filters() -> (Vec<LibraryFilterSection>, Vec<LibraryFilterOption>) {
    let sections = [
        (
            0,
            "Show",
            vec![
                "Unread",
                "New chapters",
                "Downloaded",
                "Started",
                "Not started",
            ],
        ),
        (1, "Publication", vec!["Ongoing", "Completed", "Hiatus"]),
        (2, "Source", vec!["MangaDex", "Comick", "Local"]),
        (
            3,
            "Genre",
            vec![
                "Action",
                "Adventure",
                "Comedy",
                "Drama",
                "Fantasy",
                "Historical",
                "Horror",
                "Mystery",
                "Romance",
                "Sci-fi",
                "Slice of life",
                "Supernatural",
            ],
        ),
    ];
    let on = ["Unread", "MangaDex"];
    let sections: Vec<_> = sections
        .into_iter()
        .map(|(section, title, labels)| LibraryFilterSection {
            section,
            title: title.into(),
            options: ModelRc::new(VecModel::from(
                labels
                    .into_iter()
                    .enumerate()
                    .map(|(i, label)| {
                        option(section, label, 41 - 3 * i as i32, on.contains(&label))
                    })
                    .collect::<Vec<_>>(),
            )),
        })
        .collect();
    (
        sections,
        vec![
            option(0, "Unread", 41, true),
            option(2, "MangaDex", 41, true),
        ],
    )
}
fn cover(index: usize) -> slint::Image {
    let palette = [
        (32u8, 105u8, 110u8),
        (158, 66, 48),
        (73, 70, 133),
        (112, 106, 46),
        (54, 99, 153),
        (141, 69, 112),
    ];
    let (r, g, b) = palette[index % palette.len()];
    let mut pixels = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(160, 240);
    for (i, pixel) in pixels.make_mut_slice().iter_mut().enumerate() {
        let x = i % 160;
        let y = i / 160;
        let band = ((x + y / 2 + index * 19) / 32) % 3;
        let tint = if band == 1 { 38 } else { 0 };
        *pixel = slint::Rgba8Pixel::new(
            r.saturating_add(tint),
            g.saturating_add(tint),
            b.saturating_add(tint),
            255,
        );
    }
    slint::Image::from_rgba8(pixels)
}
fn snapshot(ui: &AppWindow, dir: &Path, label: &str, width: u32, height: u32) {
    let pixels = ui
        .window()
        .take_snapshot()
        .expect("native software Library pixels");
    let output = dir.join(format!("library-{label}-{width}x{height}.png"));
    image::save_buffer(
        &output,
        pixels.as_bytes(),
        pixels.width(),
        pixels.height(),
        image::ColorType::Rgba8,
    )
    .expect("save native Library preview");
    eprintln!("Library preview: {}", output.display());
}

#[test]
#[ignore = "manual production UI previews; writes PNGs to NOVA_READER_PREVIEW_DIR"]
fn library_native_phone_and_desktop_sticky_header_previews() {
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        mock_time: true,
        threading: false,
        renderer_name: Some("software".into()),
        ..Default::default()
    })))
    .unwrap();
    let dir = std::path::PathBuf::from(
        std::env::var("NOVA_READER_PREVIEW_DIR")
            .unwrap_or_else(|_| "/workspace/artifacts/library-preview".into()),
    );
    std::fs::create_dir_all(&dir).unwrap();
    let titles = [
        "The wandering atlas",
        "Night orchard",
        "Letters from the sea",
        "Paper constellations",
        "The last observatory",
        "A quieter season",
    ];
    for (width, height) in [(390u32, 844u32), (1120, 780)] {
        let ui = AppWindow::new().unwrap();
        ui.global::<Anim>().set_enabled(false);
        ui.global::<Appearance>().set_library_list_view(false);
        ui.global::<Appearance>().set_library_min_cols(2);
        ui.set_heading("Library".into());
        ui.set_categories(ModelRc::new(VecModel::from(
            [
                "All",
                "Reading",
                "Completed",
                "Plan to read",
                "On hold",
                "Favorites",
                "Weekend reads",
            ]
            .map(Into::into)
            .to_vec(),
        )));
        ui.set_category_counts(ModelRc::new(VecModel::from(vec![72, 24, 18, 21, 4, 9, 3])));
        ui.set_category_index(1);
        let covers = covers();
        let details = [
            ("Ch. 12 of 24", 12, 24, 0),
            ("3 new · Ch. 40", 37, 40, 3),
            ("Ch. 7 of 61", 7, 61, 0),
            ("Ch. 18 of 18", 18, 18, 0),
            ("94 chapters", 0, 94, 0),
            ("5 new · Ch. 88", 83, 88, 5),
        ];
        ui.set_items(ModelRc::new(VecModel::from(
            (0..72)
                .map(|i| ItemRow {
                    title: format!("{} {}", titles[i % titles.len()], i + 1).into(),
                    badge: "Reading".into(),
                    subtitle: "New chapters available".into(),
                    artwork_key: format!("preview-{i}").into(),
                    series_key: format!("preview-series-{i}").into(),
                    detail: details[i % details.len()].0.into(),
                    completed: details[i % details.len()].1,
                    total: details[i % details.len()].2,
                    new_count: details[i % details.len()].3,
                    downloaded_count: i32::from(i % 3 == 1),
                    poster: covers[i % covers.len()].clone(),
                    ..Default::default()
                })
                .collect::<Vec<_>>(),
        )));
        ui.show().unwrap();
        ui.window()
            .set_size(LogicalSize::new(width as f32, height as f32));
        settle();
        snapshot(&ui, &dir, "top", width, height);
        let (sections, active) = filters();
        let bridge = ui.global::<LibraryBridge>();
        bridge.set_filter_sections(ModelRc::new(VecModel::from(sections)));
        bridge.set_active_filters(ModelRc::new(VecModel::from(active)));
        settle();
        snapshot(&ui, &dir, "filtered", width, height);
        bridge.set_filters_open(true);
        settle();
        snapshot(&ui, &dir, "filters-open", width, height);
        bridge.set_filters_open(false);
        bridge.set_active_filters(ModelRc::default());
        settle();
        element(&ui, "LibraryPage::lib-scroll").scroll(0., -1100.);
        settle();
        let pinned_y = category(&ui).absolute_position().y;
        let grid_y = element(&ui, "LibraryPage::library-grid")
            .absolute_position()
            .y;
        snapshot(&ui, &dir, "scrolled", width, height);
        element(&ui, "LibraryPage::lib-scroll").scroll(0., -317.);
        settle();
        assert!(
            (category(&ui).absolute_position().y - pinned_y).abs() < 0.5,
            "category lane stays pinned while native grid scrolls"
        );
        assert!(
            element(&ui, "LibraryPage::library-grid")
                .absolute_position()
                .y
                < grid_y - 100.
        );
        snapshot(&ui, &dir, "scrolled-further", width, height);
    }
    std::fs::write(dir.join("preview-source.txt"),
        "Production AppWindow software renderer, 390x844 and 1120x780. Deterministic colored fixture covers (or NOVA_READER_PREVIEW_COVERS) and fictional series metadata; no UI mockups. Top, scrolled and scrolled-further captures exercise the real Nova LibraryScroll/header overlay. Not an Android hardware capture.\n").unwrap();
}
