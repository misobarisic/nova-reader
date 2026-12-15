//! Opt-in software snapshots of the series detail screen on a phone and a
//! desktop, with a tall cover fixture.
use i_slint_backend_testing::{ElementHandle, TestingBackend, TestingBackendOptions};
use nova_reader::{Anim, AppWindow, ItemRow};
use slint::{ComponentHandle, LogicalSize, ModelRc, VecModel};
use std::time::Duration;

fn settle() {
    for _ in 0..32 {
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(16));
    }
}

/// A 9:16 cover: a warm sky over a dark band, so crops are easy to spot.
fn cover(width: u32, height: u32) -> slint::Image {
    let mut pixels = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(width, height);
    for (i, pixel) in pixels.make_mut_slice().iter_mut().enumerate() {
        let y = i as u32 / width;
        let x = i as u32 % width;
        let t = y as f32 / height as f32;
        let stripe = ((x + y) / 24) % 2 == 0;
        *pixel = if t < 0.6 {
            slint::Rgba8Pixel::new(
                (200. - t * 120.) as u8,
                (90. + t * 40.) as u8,
                if stripe { 120 } else { 90 },
                255,
            )
        } else {
            slint::Rgba8Pixel::new(30, 40, if stripe { 80 } else { 60 }, 255)
        };
    }
    slint::Image::from_rgba8(pixels)
}

fn snapshot(ui: &AppWindow, dir: &std::path::Path, name: &str) {
    settle();
    let pixels = ui.window().take_snapshot().unwrap();
    image::save_buffer(
        dir.join(format!("{name}.png")),
        pixels.as_bytes(),
        pixels.width(),
        pixels.height(),
        image::ColorType::Rgba8,
    )
    .unwrap();
}

/// NOVA_READER_PREVIEW_COVER: a cover image to use instead of the fixture.
fn poster() -> slint::Image {
    std::env::var_os("NOVA_READER_PREVIEW_COVER")
        .and_then(|path| image::open(path).ok())
        .map(|image| {
            let image = image.to_rgb8();
            slint::Image::from_rgb8(slint::SharedPixelBuffer::clone_from_slice(
                image.as_raw(),
                image.width(),
                image.height(),
            ))
        })
        .unwrap_or_else(|| cover(360, 540))
}

/// The design board's chapters: 18 to 1 of 24, eleven read, one part read,
/// some downloaded, one downloading.
fn chapters() -> Vec<ItemRow> {
    let names = [
        "The second tide",
        "A map with no north",
        "What the lighthouse kept",
        "Salt in the ink",
        "The drowned road",
        "Low water",
        "Harbour of glass",
        "The tide collector",
        "Nine lanterns",
        "An honest compass",
        "Paper boats",
        "The quiet meridian",
    ];
    (1..=24usize)
        .rev()
        .map(|n| {
            let state = match n {
                24 => 2,
                12 | 10 | 9 | 18 => 5,
                _ => 0,
            };
            ItemRow {
                title: format!("Chapter {n}: {}", names[n % names.len()]).into(),
                number: n.to_string().into(),
                short_title: names[n % names.len()].into(),
                release_date: format!("{} Nov", n + 4).into(),
                status: match n {
                    24 => "Downloading 35%".into(),
                    12 => "Page 9 of 22".into(),
                    _ => Default::default(),
                },
                read_fraction: if n == 12 { 9. / 22. } else { 0. },
                read: n < 12,
                is_new: n == 24,
                bookmarked: n == 18,
                download_state: state,
                download_progress: if state == 2 { 0.35 } else { 0. },
                has_download: state != 0,
                downloaded: state == 5,
                ..Default::default()
            }
        })
        .collect()
}

#[test]
#[ignore = "manual production UI previews; writes PNGs to NOVA_READER_PREVIEW_DIR"]
fn detail_previews() {
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        mock_time: true,
        threading: false,
        renderer_name: Some("software".into()),
        ..Default::default()
    })))
    .unwrap();
    let dir = std::path::PathBuf::from(
        std::env::var("NOVA_READER_PREVIEW_DIR").unwrap_or_else(|_| "target/detail-preview".into()),
    );
    std::fs::create_dir_all(&dir).unwrap();
    for (width, height) in [(390u32, 844u32), (1280, 800), (1600, 1000)] {
        let ui = AppWindow::new().unwrap();
        ui.global::<Anim>().set_enabled(false);
        ui.set_items(ModelRc::new(VecModel::from(chapters())));
        ui.set_detail_unread_count(13);
        ui.set_detail_downloaded_count(4);
        ui.set_detail_bookmarked_count(1);
        ui.set_chapters_descending(true);
        ui.set_in_library(true);
        ui.set_series_title("Moonlit Cartographer".into());
        ui.set_series_metadata("Ines Vale · MangaDex".into());
        ui.set_series_reading_status("Reading".into());
        ui.set_series_facts("Ongoing · 24 chapters".into());
        ui.set_series_genres(ModelRc::new(VecModel::from(
            [
                "Adventure",
                "Fantasy",
                "Mystery",
                "Drama",
                "Supernatural",
                "Slice of life",
                "Historical",
            ]
            .map(Into::into)
            .to_vec(),
        )));
        ui.set_series_description("A mapmaker who charts coastlines by moonlight finds an island that is never in the same place twice, and a crew that will pay anything to reach it before the tide turns. Every chart she draws costs her a memory, and the last blank page is already filling itself in.".into());
        ui.set_resume_chapter("12".into());
        ui.set_resume_action_label("Continue chapter 12".into());
        // What `artwork::set_series_poster` publishes: the cover and its
        // few-pixel copy.
        ui.set_series_poster(poster());
        ui.set_series_backdrop(cover(12, 18));
        ui.set_section(5);
        ui.show().unwrap();
        ui.window()
            .set_size(LogicalSize::new(width as f32, height as f32));
        snapshot(&ui, &dir, &format!("detail-{width}-top"));
        let scroll = |by: f32| {
            ElementHandle::find_by_element_id(&ui, "AppWindow::page-scroll")
                .next()
                .unwrap()
                .scroll(0., by);
            settle();
        };
        scroll(-420.);
        snapshot(&ui, &dir, &format!("detail-{width}-scrolled"));
        ui.set_detail_search_open(true);
        snapshot(&ui, &dir, &format!("detail-{width}-search-empty"));
        // What `publish_chapter_search` sets for "tide".
        let rows = chapters();
        let found: Vec<bool> = rows
            .iter()
            .map(|row| row.short_title.contains("tide"))
            .collect();
        let mut count = 0;
        ui.set_detail_rank_search(ModelRc::new(VecModel::from(
            found
                .iter()
                .map(|found| {
                    let rank = count;
                    count += i32::from(*found);
                    rank
                })
                .collect::<Vec<_>>(),
        )));
        ui.set_detail_search_count(count);
        ui.set_detail_search_match(ModelRc::new(VecModel::from(found.clone())));
        ui.set_detail_search_hit(ModelRc::new(VecModel::from(
            found
                .iter()
                .map(|found| if *found { "tide".into() } else { "".into() })
                .collect::<Vec<slint::SharedString>>(),
        )));
        ui.set_detail_search_lead(ModelRc::new(VecModel::from(
            rows.iter()
                .map(|row| {
                    row.short_title
                        .find("tide")
                        .map(|at| row.short_title[..at + 4].into())
                        .unwrap_or_default()
                })
                .collect::<Vec<slint::SharedString>>(),
        )));
        ui.set_detail_chapter_query("tide".into());
        snapshot(&ui, &dir, &format!("detail-{width}-search"));
        ui.set_detail_chapter_query("".into());
        ui.set_detail_search_open(false);
        let mut rows = chapters();
        for row in &mut rows[12..15] {
            row.selected = true;
        }
        ui.set_items(ModelRc::new(VecModel::from(rows)));
        ui.set_chapter_selecting(true);
        ui.set_chapter_selected_count(3);
        ui.set_chapter_selected_downloads(true);
        scroll(-300.);
        snapshot(&ui, &dir, &format!("detail-{width}-selecting"));
        ElementHandle::find_by_accessible_label(&ui, "More actions")
            .next()
            .unwrap()
            .invoke_accessible_default_action();
        snapshot(&ui, &dir, &format!("detail-{width}-selecting-more"));
    }
}
