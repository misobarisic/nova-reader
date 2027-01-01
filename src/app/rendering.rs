//! Publishing a section's state to the window.
use super::*;

impl Controller {
    pub(super) fn render(&self, ui: &AppWindow) {
        let _timer = crate::perf::Timer::new("ui.render");
        match self.services.domain.shared() {
            Ok(s) => {
                let s = self.with_unsaved_progress(s);
                self.render_snapshot(ui, s)
            }
            Err(e) => ui.set_status(error(e).into()),
        }
    }
    fn render_snapshot(&self, ui: &AppWindow, snapshot: Arc<reader_domain::ReaderState>) {
        ui.set_detail_gallery_single(false);
        let mut view = self.view();
        view.rendered = Some(snapshot.clone());
        let stayed = ui.get_section() == view.section;
        let mut same_rows = false;
        if !crate::metadata_refresh::surface_allowed(view.section) {
            self.metadata_refresh.pause();
        }
        ui.set_section(view.section);
        crate::perf::set_reading(view.section == 6);
        if view.section == 6 {
            ui.set_series_title(
                reader_series_title(&view)
                    .unwrap_or(text::tr("Series").as_str())
                    .into(),
            );
        }
        let category = library_navigation::publish_categories(&mut view, &snapshot, ui);
        let (category_id, status_filter) =
            library_view::filter_for(category.index, &snapshot.categories);
        // The list counts as unchanged only while it shows the same category:
        // one that is removed or switched hands over to that category's place.
        let stayed = stayed && category.stayed;
        // Indexes built once: a category switch re-renders everything, so
        // per-title scans of the chapter/progress lists would be quadratic.
        let counts = series_chapter_counts(&snapshot.chapters, &snapshot.progress);
        let buckets = library_view::buckets(&snapshot, &counts);
        let series_by_id: SeriesById = snapshot.series.iter().map(|s| (&s.id, s)).collect();
        let library_by_id: HashMap<&reader_domain::SeriesId, &reader_domain::LibraryEntry> =
            snapshot.library.iter().map(|l| (&l.series, l)).collect();
        ui.set_category_counts(ModelRc::new(VecModel::from(library_view::category_counts(
            &snapshot, &buckets,
        ))));
        let (heading, caption) = section_heading(view.section);
        ui.set_heading(text::tr(heading).into());
        ui.set_caption(text::tr(caption).into());
        let shown = LibraryCategory {
            id: category_id,
            status: status_filter,
        };
        let lookups = Lookups {
            counts: &counts,
            buckets: &buckets,
            series: &series_by_id,
        };
        match view.section {
            0 => {
                view.rows = library_rows(&view, &snapshot, ui, &shown, &lookups);
            }
            1 => {
                view.rows = update_rows(&snapshot);
            }
            2 => {
                view.rows = history_rows(&snapshot);
            }
            5 => {
                self.publish_title_page(ui, &mut view, &snapshot, &buckets);
            }
            _ => {}
        }
        if view.section == 1 {
            view.rows.sort_by_key(|row| match row {
                Row::Chapter(c) => (
                    std::cmp::Reverse(c.uploaded_at.unwrap_or(0)),
                    std::cmp::Reverse(c.source_order),
                ),
                _ => (std::cmp::Reverse(0), std::cmp::Reverse(0)),
            });
            let label = last_checked_label();
            ui.set_caption(label.into());
        }
        let mut read_at_by_chapter: HashMap<&ChapterId, i64> = HashMap::new();
        if view.section == 2 {
            for h in &snapshot.history {
                read_at_by_chapter.entry(&h.chapter).or_insert(h.read_at);
            }
            view.rows.sort_by_key(|row| match row {
                Row::Chapter(c) => {
                    std::cmp::Reverse(read_at_by_chapter.get(&c.id).copied().unwrap_or(0))
                }
                _ => std::cmp::Reverse(0),
            });
            let query = view.query.to_lowercase();
            if !query.is_empty() {
                view.rows.retain(|row| match row {
                    Row::Chapter(c) => {
                        c.title.to_lowercase().contains(&query)
                            || series_by_id
                                .get(&c.id.series)
                                .is_some_and(|s| s.title.to_lowercase().contains(&query))
                    }
                    _ => false,
                });
            }
        }
        if view.section == 5 && ui.get_chapters_descending() {
            view.rows.reverse();
        }
        if view.section == 5 {
            record_chapter_news(&mut view);
        } else if !matches!(view.section, 6 | 23) {
            view.chapter_news = None;
        }
        // Selection belongs to one visit of the chapter list.
        if view.section != 5 {
            view.chapter_selection = None;
        }
        library_selection::settle(&mut view, &snapshot);
        chapter_selection::publish(&view, ui);
        downloads::publish_detail_queue(&view, ui);
        if view.section == 5
            && let Some(series) = view.series.as_ref()
        {
            publish_title_menu(&view, &snapshot, &series.id, ui);
        }
        let clock = crate::timeline::TimelineClock::now();
        view.artwork_rows = view
            .rows
            .iter()
            .map(|row| match row {
                Row::Series(s) => Some(s.clone()),
                Row::Chapter(c) => series_by_id.get(&c.id.series).map(|s| (*s).clone()),
            })
            .collect();
        view.artwork_seen.clear();
        let mut downloaded_by_series: HashMap<&reader_domain::SeriesId, usize> = HashMap::new();
        for (chapter, status) in &view.download_states {
            if *status == reader_downloads::JobStatus::Complete {
                *downloaded_by_series.entry(&chapter.series).or_default() += 1;
            }
        }
        let mut chapter_ids_by_series: HashMap<&reader_domain::SeriesId, Vec<&str>> =
            HashMap::new();
        if view.section == 0 {
            for c in &snapshot.chapters {
                chapter_ids_by_series
                    .entry(&c.id.series)
                    .or_default()
                    .push(c.id.local_id.as_str());
            }
        }
        let progress_by_chapter: HashMap<&ChapterId, &ReadingProgress> =
            snapshot.progress.iter().map(|p| (&p.chapter, p)).collect();
        let bookmarked: HashSet<&ChapterId> =
            snapshot.bookmarks.iter().map(|b| &b.chapter).collect();
        let chapter_series = self.chapter_series(&view.rows, &series_by_id);
        let jobs_by_chapter: HashMap<&ChapterId, &reader_downloads::ChapterDownload> = view
            .downloads
            .jobs
            .iter()
            .map(|j| (&j.chapter, j))
            .collect();
        let series_context = library_view::SeriesContext {
            section: view.section,
            counts: &counts,
            buckets: &buckets,
            library: &library_by_id,
            downloaded: &downloaded_by_series,
            chapter_ids: &chapter_ids_by_series,
            latest: &library_view::latest_numbers(&snapshot.chapters),
        };
        let chapter_context = ChapterContext {
            view: &view,
            clock: &clock,
            series: &series_by_id,
            shared: &chapter_series,
            progress: &progress_by_chapter,
            read_at: &read_at_by_chapter,
            jobs: &jobs_by_chapter,
            bookmarked: &bookmarked,
        };
        let items: Vec<_> = view
            .rows
            .iter()
            .map(|row| match row {
                Row::Series(s) => library_view::series_fields(&series_context, s).into_row(
                    self.artwork.cached_image(s).unwrap_or_default(),
                    library_selection::is_selected(&view, &s.id),
                ),
                Row::Chapter(c) => chapter_row(&chapter_context, c),
            })
            .collect();
        if matches!(view.section, 1 | 2) {
            timeline_page::publish(&mut view, &snapshot, ui, &items);
        }
        if view.section != 7 {
            same_rows = crate::artwork::update_items(ui, items) && stayed;
            publish_chapter_filter_counts(ui);
        }
        library_selection::publish(&view, ui);
        library_pick::settle(&mut view, ui);
        // Refreshed titles in an unchanged list must not move it under a scroll.
        if view.section == 0 && !same_rows {
            library_navigation::restore_position(&view, &snapshot, ui);
        }
        if view.section == 0 {
            self.schedule_library_pages(ui);
        }
        publish_browse(&view, ui);
    }

    /// The open title: its facts, its cover and its chapters in reading order.
    fn publish_title_page(
        &self,
        ui: &AppWindow,
        view: &mut View,
        snapshot: &reader_domain::ReaderState,
        buckets: &HashMap<reader_domain::SeriesId, reader_domain::ReadingStatus>,
    ) {
        if let Some(series) = &view.series {
            let detail_key = serde_json::to_string(&series.id).expect("SeriesId serializes");
            if ui.get_detail_series_key().as_str() != detail_key {
                ui.set_chapters_descending(crate::reading_preferences::chapter_descending(
                    &series.id,
                ));
            }
            ui.set_detail_series_key(detail_key.into());
            ui.set_heading(series.title.clone().into());
            ui.set_series_title(series.title.clone().into());
            let gallery = crate::content_presentation::Settings::load(&series.id)
                .unwrap_or_default()
                .effective()
                == crate::content_presentation::Presentation::Gallery;
            ui.set_detail_gallery_single(
                gallery
                    && snapshot
                        .chapters
                        .iter()
                        .filter(|chapter| chapter.id.series == series.id)
                        .count()
                        == 1,
            );
            ui.set_series_description(series.description.clone().into());
            // The meta line names the source as Browse does, not by its id.
            let source = view
                .choices
                .iter()
                .find(|choice| choice.id == series.id.source_id)
                .map(|choice| choice.name.clone())
                .unwrap_or_else(|| series.id.source_id.clone());
            ui.set_series_metadata(
                std::iter::once(series.authors.join(", "))
                    .filter(|s| !s.is_empty())
                    .chain(std::iter::once(source))
                    .collect::<Vec<_>>()
                    .join(" · ")
                    .into(),
            );
            ui.set_series_facts(
                browse_page::catalogue_detail(
                    series.publication_status,
                    snapshot
                        .chapters
                        .iter()
                        .filter(|chapter| chapter.id.series == series.id)
                        .count(),
                )
                .into(),
            );
            // Library titles show their effective reading status as a pill.
            let status = buckets.get(&series.id).copied();
            ui.set_series_reading_status(
                status
                    .map(|status| text::tr(status.label()))
                    .unwrap_or_default()
                    .into(),
            );
            ui.set_series_genres(ModelRc::new(VecModel::from(
                series
                    .genres
                    .iter()
                    .map(|s| s.clone().into())
                    .collect::<Vec<_>>(),
            )));
            let key = crate::artwork::key(series);
            ui.set_series_artwork_key(key.into());
            crate::artwork::set_series_poster(
                ui,
                self.artwork.cached_image(series).unwrap_or_default(),
            );
            ui.set_in_library(snapshot.library.iter().any(|l| l.series == series.id));
            view.chapters = snapshot
                .chapters
                .iter()
                .filter(|c| c.id.series == series.id)
                .cloned()
                .collect();
            view.chapters.sort_by(reader_open::reading_order);
            ui.set_resume_chapter(
                if ui.get_detail_gallery_single() {
                    String::new()
                } else {
                    resume_chapter(&view.chapters, &snapshot.progress)
                        .map(resume_label)
                        .unwrap_or_default()
                }
                .into(),
            );
            ui.set_resume_action_label(
                resume_action_label(&view.chapters, &snapshot.progress, gallery).into(),
            );
            view.rows = view.chapters.iter().cloned().map(Row::Chapter).collect();
        }
    }

    /// What the chapter rows of one title share: its cover key (a hash),
    /// its cover and whether it opens as a gallery.
    fn chapter_series<'a>(&self, rows: &'a [Row], series_by_id: &SeriesById) -> ChapterSeries<'a> {
        let mut chapter_series: ChapterSeries = HashMap::new();
        for row in rows {
            let Row::Chapter(c) = row else { continue };
            chapter_series.entry(&c.id.series).or_insert_with(|| {
                let series = series_by_id.get(&c.id.series).copied();
                let gallery = crate::content_presentation::Settings::load(&c.id.series)
                    .unwrap_or_default()
                    .effective()
                    == crate::content_presentation::Presentation::Gallery;
                (
                    series.map(crate::artwork::key).unwrap_or_default().into(),
                    series
                        .and_then(|series| self.artwork.cached_image(series))
                        .unwrap_or_default(),
                    gallery,
                )
            });
        }
        chapter_series
    }
}

type SeriesById<'a> = HashMap<&'a reader_domain::SeriesId, &'a Series>;
/// Cover key, cover and whether the title opens as a gallery.
type ChapterSeries<'a> =
    HashMap<&'a reader_domain::SeriesId, (slint::SharedString, slint::Image, bool)>;

/// The Library category on show: a category of the user's, or a reading status.
struct LibraryCategory {
    id: Option<String>,
    status: Option<reader_domain::ReadingStatus>,
}

/// Indexes of the snapshot, built once per render.
struct Lookups<'a> {
    counts: &'a HashMap<reader_domain::SeriesId, (usize, usize)>,
    buckets: &'a HashMap<reader_domain::SeriesId, reader_domain::ReadingStatus>,
    series: &'a SeriesById<'a>,
}

/// What a chapter's row is built from besides the chapter itself.
struct ChapterContext<'a> {
    view: &'a View,
    clock: &'a crate::timeline::TimelineClock,
    series: &'a SeriesById<'a>,
    shared: &'a ChapterSeries<'a>,
    progress: &'a HashMap<&'a ChapterId, &'a ReadingProgress>,
    read_at: &'a HashMap<&'a ChapterId, i64>,
    jobs: &'a HashMap<&'a ChapterId, &'a reader_downloads::ChapterDownload>,
    bookmarked: &'a HashSet<&'a ChapterId>,
}

/// A section's title and the line under it, before translation.
fn section_heading(section: i32) -> (&'static str, &'static str) {
    match section {
        0 => ("Library", ""),
        1 => ("Updates", ""),
        2 => ("History", ""),
        3 => ("Browse", ""),
        4 => ("More", "Make this reading space your own."),
        5 => (
            "Chapters",
            "Reading position and downloads stay with you when a source goes away.",
        ),
        7 => ("Downloads", "Your chapters, ready whenever you are."),
        8 => ("Source settings", "Settings belong to this profile."),
        9 => (
            "Local chapters",
            "Import chapter archives and image folders.",
        ),
        10 => ("Settings", "Make Nova Reader yours."),
        11 => ("Categories", "Organize your library."),
        12 => ("Data", "Backup and import."),
        13 => ("About", "Information about Nova Reader."),
        _ => ("Reader", ""),
    }
}

/// The titles of the shown category that match the search and the filters.
fn library_rows(
    view: &View,
    snapshot: &reader_domain::ReaderState,
    ui: &AppWindow,
    shown: &LibraryCategory,
    lookups: &Lookups,
) -> Vec<Row> {
    let query = view.query.to_lowercase();
    let mut series: Vec<_> = snapshot
        .library
        .iter()
        .filter(|l| {
            shown.id.as_ref().is_none_or(|id| l.categories.contains(id))
                && shown
                    .status
                    .is_none_or(|status| lookups.buckets.get(&l.series) == Some(&status))
        })
        .filter_map(|l| lookups.series.get(&l.series).copied())
        .filter(|s| query.is_empty() || s.title.to_lowercase().contains(&query))
        .cloned()
        .collect();
    let (filtered, filter_sheet) = library_view::apply_filters(
        snapshot,
        series,
        view.library_navigation.filters(),
        lookups.counts,
        &view.download_states,
    );
    series = filtered;
    filter_sheet.publish(ui);
    library_view::sort(
        &mut series,
        ui.global::<Appearance>().get_library_sort(),
        ui.global::<Appearance>().get_library_sort_reversed(),
        snapshot,
        lookups.counts,
    );
    series.into_iter().map(Row::Series).collect()
}

fn update_rows(snapshot: &reader_domain::ReaderState) -> Vec<Row> {
    let in_library: HashSet<&reader_domain::SeriesId> =
        snapshot.library.iter().map(|l| &l.series).collect();
    let completed: HashSet<&ChapterId> = snapshot
        .progress
        .iter()
        .filter(|p| p.completed)
        .map(|p| &p.chapter)
        .collect();
    // Unread chapters, plus recent read ones so the All and
    // Unread chips differ and read rows show muted.
    let recent = now() - timeline_page::RECENT_READ_SECONDS;
    snapshot
        .chapters
        .iter()
        .filter(|c| {
            in_library.contains(&c.id.series)
                && (!completed.contains(&c.id) || c.uploaded_at.is_some_and(|at| at >= recent))
        })
        .rev()
        .cloned()
        .map(Row::Chapter)
        .collect()
}

fn history_rows(snapshot: &reader_domain::ReaderState) -> Vec<Row> {
    let chapters: HashMap<&ChapterId, &Chapter> =
        snapshot.chapters.iter().map(|c| (&c.id, c)).collect();
    snapshot
        .history
        .iter()
        .rev()
        .filter_map(|h| chapters.get(&h.chapter).copied())
        .cloned()
        .map(Row::Chapter)
        .collect()
}

fn last_checked_label() -> String {
    reader_domain::profile::kv::get_str("reader:last-update")
        .and_then(|s| s.parse::<i64>().ok())
        .map(|t| {
            let stamp = crate::timeline::TimelineClock::now().history(t);
            format!(
                "{}: {} {}",
                text::tr("Library last checked"),
                stamp.group,
                stamp.timestamp
            )
        })
        .unwrap_or_else(|| text::tr("Refresh your library to check for new chapters."))
}

/// Remember which chapters this visit of the title showed, for the "new" marks.
fn record_chapter_news(view: &mut View) {
    let series = view.series.as_ref().map(|s| s.id.clone());
    if let Some(series) = series {
        if view
            .chapter_news
            .as_ref()
            .is_none_or(|visit| visit.series() != &series)
        {
            view.chapter_news = Some(crate::chapter_news::Visit::open(series));
        }
        let shown: Vec<String> = view
            .rows
            .iter()
            .filter_map(|row| match row {
                Row::Chapter(c) => Some(c.id.local_id.clone()),
                _ => None,
            })
            .collect();
        if let Some(visit) = view.chapter_news.as_mut() {
            visit.record(shown.iter().map(String::as_str));
        }
    }
}

fn chapter_row(ctx: &ChapterContext, c: &Chapter) -> ItemRow {
    let local_import = c.id.series.source_id == "local";
    let download = if local_import {
        None
    } else {
        ctx.view.download_states.get(&c.id)
    };
    let downloaded = download == Some(&reader_downloads::JobStatus::Complete);
    let series = ctx.series.get(&c.id.series).copied();
    let (key, poster, gallery) = ctx.shared.get(&c.id.series).cloned().unwrap_or_default();
    let progress = ctx.progress.get(&c.id).copied();
    let read = progress.is_some_and(|p| p.completed);
    let stamp = if ctx.view.section == 2 {
        ctx.clock
            .history(ctx.read_at.get(&c.id).copied().unwrap_or(0))
    } else {
        ctx.clock.release(c.uploaded_at)
    };
    let job = ctx.jobs.get(&c.id).copied();
    let download_progress = job
        .filter(|j| !j.pages.is_empty())
        .map(|j| j.completed_pages() as f32 / j.pages.len() as f32)
        .unwrap_or(0.);
    let download_state = download
        .map(|s| match s {
            reader_downloads::JobStatus::Complete => 5,
            reader_downloads::JobStatus::Queued => 1,
            reader_downloads::JobStatus::Running => 2,
            reader_downloads::JobStatus::Paused => 3,
            reader_downloads::JobStatus::Failed => 4,
            reader_downloads::JobStatus::Cancelled => 6,
        })
        .unwrap_or(0);
    // The page reached in a partly read chapter. Its length
    // is known only from a download's page list.
    let page = progress
        .filter(|p| !p.completed && !p.anchor.is_cleared())
        .map(|p| p.anchor.page_index);
    let page_total = job.map(|j| j.pages.len()).filter(|n| *n > 0);
    let status = if ctx.view.section == 5 {
        crate::chapter_list::status(download_state, download_progress, page, page_total, gallery)
    } else {
        None
    };
    let mut meta = Vec::new();
    let release_date = c.uploaded_at.map(|_| ctx.clock.release_date(c.uploaded_at));
    if ctx.view.section != 5 {
        meta.extend(release_date.clone());
    }
    if ctx.view.section != 5
        && let Some(progress) = progress
        && let Some(label) = chapter_progress_label(progress, gallery)
    {
        meta.push(label);
    }
    if let Some(scanlator) = &c.scanlator {
        meta.push(scanlator.clone());
    }
    if let Some(language) = &c.language {
        meta.push(language.clone());
    }
    if downloaded && ctx.view.section != 5 {
        meta.push(text::tr("Downloaded"));
    }
    // Size on disk, from the download manifest already loaded.
    if downloaded
        && ctx.view.section == 5
        && let Some(job) = job
        && job.downloaded_bytes() > 0
    {
        meta.push(text::file_size(job.downloaded_bytes() as usize));
    }
    ItemRow {
        title: if ctx.view.section == 1 || ctx.view.section == 2 {
            series
                .map(|s| s.title.clone())
                .unwrap_or_else(|| c.title.clone())
        } else {
            c.title.clone()
        }
        .into(),
        subtitle: if ctx.view.section == 1 || ctx.view.section == 2 {
            if gallery {
                progress
                    .filter(|p| !p.anchor.is_cleared())
                    .map(|p| {
                        format!(
                            "{} · {} {}",
                            c.title,
                            text::tr("Image"),
                            p.anchor.page_index.saturating_add(1)
                        )
                    })
                    .unwrap_or_else(|| c.title.clone())
            } else {
                c.title.clone()
            }
        } else {
            String::new()
        }
        .into(),
        badge: text::tr(if read { "Read" } else { "Unread" }).into(),
        read,
        downloaded,
        download_state,
        download_progress,
        number: c.number.clone().unwrap_or_default().into(),
        short_title: crate::chapter_list::short_title(&c.title, c.number.as_deref()).into(),
        status_danger: status.as_ref().is_some_and(|(_, danger)| *danger),
        status: status.map(|(status, _)| status).unwrap_or_default().into(),
        reading_status: if ctx.view.section == 5 {
            crate::chapter_list::status(0, 0., page, page_total, gallery)
                .map(|(status, _)| status)
                .unwrap_or_default()
        } else {
            String::new()
        }
        .into(),
        read_fraction: crate::chapter_list::read_fraction(page, page_total),
        selected: ctx
            .view
            .chapter_selection
            .as_ref()
            .is_some_and(|set| set.contains(&c.id)),
        is_new: ctx.view.section == 5
            && ctx
                .view
                .chapter_news
                .as_ref()
                .is_some_and(|visit| visit.is_new(&c.id.local_id)),
        has_download: download.is_some(),
        local_import,
        release_date: release_date.unwrap_or_default().into(),
        chapter_meta: meta.join(" · ").into(),
        group: stamp.group.into(),
        timestamp: stamp.timestamp.into(),
        bookmarked: ctx.bookmarked.contains(&c.id),
        poster,
        artwork_key: key,
        ..ItemRow::default()
    }
}

/// Browse: sources, paging and the open catalogue's search.
fn publish_browse(view: &View, ui: &AppWindow) {
    ui.set_has_more(view.section == 3 && view.has_more);
    ui.set_catalogue_page_error(view.catalogue_page_error.clone().into());
    ui.set_sources(ModelRc::new(VecModel::from(
        view.choices
            .iter()
            .map(|c| c.name.clone().into())
            .collect::<Vec<_>>(),
    )));
    browse_page::publish_sources(view, ui);
    ui.set_source_index(if view.choices.is_empty() {
        -1
    } else {
        view.selected.min(view.choices.len() - 1) as i32
    });
    if let Some(choice) = view.choices.get(view.selected) {
        ui.set_source_title(choice.name.clone().into());
        ui.set_source_has_filters(choice.filters && choice.enabled);
    }
    if view.section == 3 && ui.get_source_catalog_open() {
        ui.set_source_query(view.query.clone().into());
        ui.set_source_catalogue_kind(if !view.query.is_empty() {
            "search".into()
        } else if view.catalogue.is_empty() {
            "popular".into()
        } else {
            view.catalogue.clone().into()
        });
    }
}
