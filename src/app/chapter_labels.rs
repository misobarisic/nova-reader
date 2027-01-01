//! Chapter counts, filters and the wording of resume actions.
use super::*;

/// Library titles a manual refresh can ask a source about. Imported folders and
/// CBZs ("local") have no remote provider, and disabled addons cannot answer;
/// counting either as a failed refresh would report errors the user cannot fix.
pub(super) fn refreshable_series(
    state: &reader_domain::ReaderState,
    disabled_packages: &[String],
) -> Vec<Series> {
    state
        .library
        .iter()
        .filter_map(|entry| state.series.iter().find(|s| s.id == entry.series))
        .filter(|series| {
            let source = series.id.source_id.as_str();
            source != "local"
                && !disabled_packages.iter().any(|package| {
                    source == package
                        || source
                            .strip_prefix(package.as_str())
                            .is_some_and(|rest| rest.starts_with('.'))
                })
        })
        .cloned()
        .collect()
}

/// (total, unread) chapter counts per series from one pass over the catalogue.
/// Library redraws run on every search keystroke, so scanning progress once per
/// chapter (or per sort comparison) would grow with chapters x progress records.
pub(super) fn series_chapter_counts(
    chapters: &[Chapter],
    progress: &[ReadingProgress],
) -> HashMap<reader_domain::SeriesId, (usize, usize)> {
    let completed: HashSet<&ChapterId> = progress
        .iter()
        .filter(|p| p.completed)
        .map(|p| &p.chapter)
        .collect();
    let mut counts: HashMap<reader_domain::SeriesId, (usize, usize)> = HashMap::new();
    for chapter in chapters {
        let entry = counts.entry(chapter.id.series.clone()).or_default();
        entry.0 += 1;
        if !completed.contains(&chapter.id) {
            entry.1 += 1;
        }
    }
    counts
}

/// Detail's Unread/Downloaded filters hide rows in Slint, which cannot count
/// them; these totals let it show an empty state instead of a blank list.
pub(crate) fn publish_chapter_filter_counts(ui: &AppWindow) {
    let model = ui.get_items();
    let rows = model.iter().collect::<Vec<_>>();
    ui.set_detail_unread_count(rows.iter().filter(|row| !row.read).count() as i32);
    ui.set_detail_downloaded_count(rows.iter().filter(|row| row.downloaded).count() as i32);
    ui.set_detail_bookmarked_count(rows.iter().filter(|row| row.bookmarked).count() as i32);
    ui.set_detail_new_count(rows.iter().filter(|row| row.is_new).count() as i32);
    // Each row's place among the rows a filter shows, so wide screens can
    // split the shown chapters into two even columns.
    let ranks = |shown: fn(&ItemRow) -> bool| {
        let mut next = 0;
        let ranks = rows
            .iter()
            .map(|row| {
                let rank = next;
                if shown(row) {
                    next += 1;
                }
                rank
            })
            .collect::<Vec<i32>>();
        ModelRc::new(VecModel::from(ranks))
    };
    ui.set_detail_rank_unread(ranks(|row| !row.read));
    ui.set_detail_rank_downloaded(ranks(|row| row.downloaded));
    ui.set_detail_rank_bookmarked(ranks(|row| row.bookmarked));
    publish_chapter_search(ui, &rows);
}

/// Detail's inline chapter search: a chapter matches when its number or
/// title contains the query (case ignored). Ranks count the rows that both
/// the current filter and the query show, for the two-column layout.
pub(super) fn publish_chapter_search(ui: &AppWindow, rows: &[ItemRow]) {
    let query = ui.get_detail_chapter_query().trim().to_lowercase();
    let filter = ui.get_chapter_filter();
    let matches = rows
        .iter()
        .map(|row| {
            query.is_empty()
                || row.number.to_lowercase().contains(&query)
                || row.title.to_lowercase().contains(&query)
                || row.short_title.to_lowercase().contains(&query)
        })
        .collect::<Vec<bool>>();
    // The highlight in the title each matching row shows.
    let hits = rows.iter().zip(&matches).map(|(row, matched)| {
        let title = if row.short_title.is_empty() {
            &row.title
        } else {
            &row.short_title
        };
        matched
            .then(|| crate::chapter_list::search_hit(title, &query))
            .flatten()
            .unwrap_or_default()
    });
    let (leads, hits): (Vec<slint::SharedString>, Vec<slint::SharedString>) =
        hits.map(|(lead, hit)| (lead.into(), hit.into())).unzip();
    ui.set_detail_search_lead(ModelRc::new(VecModel::from(leads)));
    ui.set_detail_search_hit(ModelRc::new(VecModel::from(hits)));
    let mut next = 0;
    let ranks = rows
        .iter()
        .zip(&matches)
        .map(|(row, matched)| {
            let rank = next;
            let filtered = match filter {
                1 => !row.read,
                2 => row.downloaded,
                3 => row.bookmarked,
                _ => true,
            };
            if filtered && *matched {
                next += 1;
            }
            rank
        })
        .collect::<Vec<i32>>();
    ui.set_detail_search_match(ModelRc::new(VecModel::from(matches)));
    ui.set_detail_rank_search(ModelRc::new(VecModel::from(ranks)));
    ui.set_detail_search_count(next);
}

fn has_saved_reading_position(progress: &ReadingProgress) -> bool {
    !progress.completed && !progress.anchor.is_cleared() && !progress.anchor.page_id.is_empty()
}

pub(super) fn resume_chapter<'a>(
    chapters: &'a [Chapter],
    progress: &[ReadingProgress],
) -> Option<&'a Chapter> {
    progress
        .iter()
        .filter(|p| has_saved_reading_position(p))
        .filter_map(|p| {
            chapters
                .iter()
                .find(|c| c.id == p.chapter)
                .map(|c| (p.last_read_at, c))
        })
        .max_by_key(|(read_at, _)| *read_at)
        .map(|(_, c)| c)
        .or_else(|| {
            // Pick by natural reading order, not slice position: newest-first
            // sources list the latest chapter first.
            chapters
                .iter()
                .filter(|c| !progress.iter().any(|p| p.chapter == c.id && p.completed))
                .min_by(|a, b| reader_open::reading_order(a, b))
        })
        .or_else(|| {
            chapters
                .iter()
                .min_by(|a, b| reader_open::reading_order(a, b))
        })
}

/// A cleared or completed chapter has no reading position, so the detail
/// list shows no page marker even when History records a visit.
pub(super) fn chapter_progress_label(progress: &ReadingProgress, gallery: bool) -> Option<String> {
    (!progress.completed && !progress.anchor.is_cleared()).then(|| {
        format!(
            "{}: {}",
            text::tr(if gallery { "Image" } else { "Page" }),
            progress.anchor.page_index.saturating_add(1)
        )
    })
}

pub(super) fn resume_action_label(
    chapters: &[Chapter],
    progress: &[ReadingProgress],
    gallery: bool,
) -> String {
    let target = resume_chapter(chapters, progress);
    // Keep the collection viewer's established terminology and behavior.
    if gallery {
        return if chapters.len() == 1 {
            text::tr("Continue")
        } else {
            target.map_or_else(
                || text::tr("Continue"),
                |chapter| format!("{} {}", text::tr("Continue chapter"), resume_label(chapter)),
            )
        };
    }
    let Some(chapter) = target else {
        return text::tr("Start reading");
    };
    if chapters.iter().all(|chapter| {
        progress
            .iter()
            .any(|p| p.chapter == chapter.id && p.completed)
    }) {
        text::tr("Read again")
    } else if progress.iter().any(|p| {
        (p.completed || has_saved_reading_position(p))
            && chapters.iter().any(|chapter| chapter.id == p.chapter)
    }) {
        format!("{} {}", text::tr("Continue chapter"), resume_label(chapter))
    } else {
        format!("{} {}", text::tr("Start chapter"), resume_label(chapter))
    }
}

pub(super) fn resume_label(chapter: &Chapter) -> String {
    chapter
        .number
        .as_deref()
        .filter(|n| !n.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| chapter.title.clone())
}
