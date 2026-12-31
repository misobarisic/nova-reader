//! Library screen ordering, category counts and the short lines under each
//! title. Kept apart from rendering so the choices are testable.
use super::*;
use reader_domain::{PublicationStatus, ReaderState, SeriesId};

/// Library sort codes, as stored in `reader:appearance/library_sort`.
pub(super) const RECENTLY_ADDED: i32 = 0;
pub(super) const TITLE: i32 = 1;
pub(super) const UNREAD: i32 = 2;
pub(super) const LAST_READ: i32 = 3;
pub(super) const LATEST_CHAPTER: i32 = 4;

/// Order `series` for the library. Each sort has a natural direction (newest,
/// A→Z or most first); `reversed` flips it. Titles with nothing to sort by
/// (never read, no chapter dates) stay last either way.
pub(super) fn sort(
    series: &mut [Series],
    sort: i32,
    reversed: bool,
    state: &ReaderState,
    counts: &HashMap<SeriesId, (usize, usize)>,
) {
    // One pass over the big lists instead of a scan per title.
    let mut added: HashMap<&SeriesId, i64> = HashMap::new();
    let mut latest: HashMap<&SeriesId, i64> = HashMap::new();
    match sort {
        RECENTLY_ADDED => {
            for l in &state.library {
                added.entry(&l.series).or_insert(l.added_at);
            }
        }
        LAST_READ => {
            let progress = state
                .progress
                .iter()
                .map(|p| (&p.chapter.series, p.last_read_at));
            let history = state.history.iter().map(|h| (&h.chapter.series, h.read_at));
            for (series, at) in progress.chain(history) {
                let slot = latest.entry(series).or_insert(at);
                *slot = (*slot).max(at);
            }
        }
        LATEST_CHAPTER => {
            for c in &state.chapters {
                if let Some(at) = c.uploaded_at {
                    let slot = latest.entry(&c.id.series).or_insert(at);
                    *slot = (*slot).max(at);
                }
            }
        }
        _ => {}
    }
    // A key per title: `None` sorts last in both directions.
    let key = |s: &Series| -> Option<i64> {
        match sort {
            RECENTLY_ADDED => added.get(&s.id).copied(),
            UNREAD => Some(counts.get(&s.id).map_or(0, |(_, unread)| *unread) as i64),
            LAST_READ | LATEST_CHAPTER => latest.get(&s.id).copied(),
            _ => None,
        }
    };
    if sort == TITLE {
        series.sort_by_cached_key(|s| s.title.to_lowercase());
        if reversed {
            series.reverse();
        }
        return;
    }
    // Stable: equal keys keep their library order.
    series.sort_by_cached_key(|s| {
        let key = key(s);
        (
            key.is_none(),
            match key {
                // Natural order is descending; reversing makes it ascending.
                Some(value) if reversed => value,
                Some(value) => -value,
                None => 0,
            },
        )
    });
}

/// Every library entry's status bucket, computed in one pass. Equivalent to
/// `reader_domain::library_bucket` per entry (which rescans all chapters and
/// progress each call), from the per-series `(total, unread)` counts.
pub(super) fn buckets(
    state: &ReaderState,
    counts: &HashMap<SeriesId, (usize, usize)>,
) -> HashMap<SeriesId, reader_domain::ReadingStatus> {
    use reader_domain::ReadingStatus;
    let publication: HashMap<&SeriesId, PublicationStatus> = state
        .series
        .iter()
        .map(|s| (&s.id, s.publication_status))
        .collect();
    let started: HashSet<&SeriesId> = state.progress.iter().map(|p| &p.chapter.series).collect();
    state
        .library
        .iter()
        .map(|entry| {
            let bucket = if entry.reading_status != ReadingStatus::Auto {
                entry.reading_status
            } else {
                let (total, unread) = counts.get(&entry.series).copied().unwrap_or_default();
                let publication = publication.get(&entry.series).copied().unwrap_or_default();
                if publication == PublicationStatus::Completed && total > 0 && unread == 0 {
                    ReadingStatus::Completed
                } else if started.contains(&entry.series) {
                    ReadingStatus::Reading
                } else {
                    ReadingStatus::PlanToRead
                }
            };
            (entry.series.clone(), bucket)
        })
        .collect()
}

/// Titles per category for the chips, ignoring the search text: All, then the
/// built-in statuses, then the user's categories.
pub(super) fn category_counts(
    state: &ReaderState,
    buckets: &HashMap<SeriesId, reader_domain::ReadingStatus>,
) -> Vec<i32> {
    // Only entries whose series is known show up in the grid.
    let known: HashSet<&SeriesId> = state.series.iter().map(|s| &s.id).collect();
    let shown: Vec<_> = state
        .library
        .iter()
        .filter(|entry| known.contains(&entry.series))
        .collect();
    std::iter::once(shown.len())
        .chain(reader_domain::ReadingStatus::BUILTINS.iter().map(|status| {
            shown
                .iter()
                .filter(|entry| buckets.get(&entry.series) == Some(status))
                .count()
        }))
        .chain(state.categories.iter().map(|category| {
            shown
                .iter()
                .filter(|entry| entry.categories.contains(&category.id))
                .count()
        }))
        .map(|count| count as i32)
        .collect()
}

/// The highest chapter number of each series, as its source writes it.
pub(super) fn latest_numbers(chapters: &[Chapter]) -> HashMap<&SeriesId, &str> {
    let mut latest: HashMap<&SeriesId, (f64, &str)> = HashMap::new();
    for chapter in chapters {
        let Some(text) = chapter.number.as_deref().map(str::trim) else {
            continue;
        };
        let Ok(number) = text.parse::<f64>() else {
            continue;
        };
        let best = latest.entry(&chapter.id.series).or_insert((number, text));
        if number > best.0 {
            *best = (number, text);
        }
    }
    latest
        .into_iter()
        .map(|(series, (_, text))| (series, text))
        .collect()
}

/// The line under a grid title: what is new since the last visit, else how far
/// the reader has come.
pub(super) fn grid_detail(read: usize, total: usize, new: usize, latest: Option<&str>) -> String {
    if total == 0 {
        return String::new();
    }
    if new > 0 {
        let new = format!("{new} {}", text::tr("new"));
        return match latest {
            Some(latest) => format!("{new} · {} {latest}", text::tr("Ch.")),
            None => new,
        };
    }
    if read == 0 {
        return text::chapters_label(total);
    }
    format!("{} {read} {} {total}", text::tr("Ch."), text::tr("of"))
}

/// The detail line of a list row: status, source and downloads.
pub(super) fn list_detail(status: &str, source: &str, downloaded: usize) -> String {
    let mut parts = vec![status.to_owned(), source.to_owned()];
    if downloaded > 0 {
        parts.push(format!("{downloaded} {}", text::tr("downloaded")));
    }
    parts.retain(|part| !part.is_empty());
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series(id: &str) -> Series {
        Series {
            publication_status: PublicationStatus::Unknown,
            id: SeriesId::new("source", id),
            title: id.to_uppercase(),
            description: String::new(),
            authors: Vec::new(),
            genres: Vec::new(),
            cover_url: None,
            canonical_url: None,
        }
    }

    fn chapter(series: &str, n: i64, uploaded: Option<i64>) -> Chapter {
        Chapter {
            id: ChapterId::new(SeriesId::new("source", series), format!("{series}-{n}")),
            title: format!("Chapter {n}"),
            label: format!("Chapter {n}"),
            number: Some(n.to_string()),
            volume: None,
            source_order: n,
            language: None,
            scanlator: None,
            uploaded_at: uploaded,
        }
    }

    fn order(list: &[Series]) -> Vec<String> {
        list.iter().map(|s| s.id.local_id.clone()).collect()
    }

    #[test]
    fn each_sort_orders_both_ways_and_keeps_missing_keys_last() {
        let mut state = ReaderState::default();
        state.chapters = vec![
            chapter("a", 1, Some(30)),
            chapter("b", 1, Some(10)),
            chapter("b", 2, None),
            chapter("c", 1, None),
        ];
        state.progress.push(ReadingProgress {
            chapter: state.chapters[0].id.clone(),
            anchor: ResumeAnchor::cleared(),
            mode: state.preferences.mode,
            last_read_at: 5,
            completed: true,
        });
        state.history.push(reader_domain::HistoryEntry {
            chapter: state.chapters[1].id.clone(),
            read_at: 9,
        });
        let counts = series_chapter_counts(&state.chapters, &state.progress);
        let all = vec![series("c"), series("a"), series("b")];
        let run = |sort_code: i32, reversed: bool| {
            let mut list = all.clone();
            sort(&mut list, sort_code, reversed, &state, &counts);
            order(&list)
        };
        assert_eq!(run(TITLE, false), ["a", "b", "c"]);
        assert_eq!(run(TITLE, true), ["c", "b", "a"]);
        // b has 2 unread, c 1, a 0.
        assert_eq!(run(UNREAD, false), ["b", "c", "a"]);
        assert_eq!(run(UNREAD, true), ["a", "c", "b"]);
        // Never read (c) stays last either way.
        assert_eq!(run(LAST_READ, false), ["b", "a", "c"]);
        assert_eq!(run(LAST_READ, true), ["a", "b", "c"]);
        // No dated chapter (c) stays last either way.
        assert_eq!(run(LATEST_CHAPTER, false), ["a", "b", "c"]);
        assert_eq!(run(LATEST_CHAPTER, true), ["b", "a", "c"]);
    }

    #[test]
    fn detail_lines_describe_reading_state() {
        assert_eq!(grid_detail(12, 24, 0, Some("24")), "Ch. 12 of 24");
        assert_eq!(grid_detail(18, 18, 0, None), "Ch. 18 of 18");
        assert_eq!(grid_detail(37, 40, 3, Some("40")), "3 new · Ch. 40");
        assert_eq!(grid_detail(37, 40, 3, None), "3 new");
        assert_eq!(grid_detail(0, 94, 0, Some("94")), "94 chapters");
        assert_eq!(grid_detail(0, 0, 0, None), "");
        let mut chapters: Vec<_> = [9, 40, 11].map(|n| chapter("a", n, None)).into();
        chapters[2].number = Some("extra".into());
        assert_eq!(
            latest_numbers(&chapters)[&SeriesId::new("source", "a")],
            "40"
        );
        assert_eq!(
            list_detail("Reading", "mangadex", 3),
            "Reading · mangadex · 3 downloaded"
        );
        assert_eq!(list_detail("Reading", "mangadex", 0), "Reading · mangadex");
    }
}

/// Everything a library or catalogue card shows except its poster, as plain
/// data. `slint::Image` stays on the UI thread, so workers build these and the
/// event loop turns them into `ItemRow`s with the cached cover.
pub(super) struct SeriesFields {
    series_key: String,
    title: String,
    subtitle: String,
    badge: String,
    bookmarked: bool,
    new_count: i32,
    downloaded_count: i32,
    detail: String,
    list_detail: String,
    artwork_key: String,
    completed: i32,
    total: i32,
}

impl SeriesFields {
    pub(super) fn into_row(self, poster: slint::Image, selected: bool) -> ItemRow {
        ItemRow {
            series_key: self.series_key.into(),
            title: self.title.into(),
            subtitle: self.subtitle.into(),
            badge: self.badge.into(),
            bookmarked: self.bookmarked,
            new_count: self.new_count,
            downloaded_count: self.downloaded_count,
            detail: self.detail.into(),
            list_detail: self.list_detail.into(),
            poster,
            artwork_key: self.artwork_key.into(),
            completed: self.completed,
            total: self.total,
            selected,
            ..ItemRow::default()
        }
    }
}

/// The per-render indexes a card is built from.
pub(super) struct SeriesContext<'a> {
    pub section: i32,
    pub counts: &'a HashMap<SeriesId, (usize, usize)>,
    pub buckets: &'a HashMap<SeriesId, reader_domain::ReadingStatus>,
    pub library: &'a HashMap<&'a SeriesId, &'a reader_domain::LibraryEntry>,
    pub downloaded: &'a HashMap<&'a SeriesId, usize>,
    pub chapter_ids: &'a HashMap<&'a SeriesId, Vec<&'a str>>,
    pub latest: &'a HashMap<&'a SeriesId, &'a str>,
}

pub(super) fn series_fields(ctx: &SeriesContext, s: &Series) -> SeriesFields {
    let gallery = crate::content_presentation::Settings::load(&s.id)
        .unwrap_or_default()
        .effective()
        == crate::content_presentation::Presentation::Gallery;
    let (total, unread) = ctx.counts.get(&s.id).copied().unwrap_or_default();
    let downloaded = ctx.downloaded.get(&s.id).copied().unwrap_or(0);
    let bucket = ctx.buckets.get(&s.id).copied();
    let status_label = bucket
        .map(|bucket| text::tr(bucket.label()))
        .unwrap_or_default();
    let library = ctx.section == 0;
    let new = if library {
        crate::chapter_news::unseen_count(
            &s.id,
            ctx.chapter_ids.get(&s.id).into_iter().flatten().copied(),
        )
    } else {
        0
    };
    SeriesFields {
        series_key: serde_json::to_string(&s.id).unwrap_or_default(),
        title: s.title.clone(),
        subtitle: bucket
            .map(|bucket| {
                format!(
                    "{} · {}",
                    text::tr(bucket.label()),
                    text::chapter_count(unread, total)
                )
            })
            .unwrap_or_else(|| text::chapter_count(unread, total)),
        badge: s.id.source_id.clone(),
        bookmarked: ctx.library.contains_key(&s.id),
        new_count: new as i32,
        downloaded_count: if library { downloaded as i32 } else { 0 },
        detail: if library && !gallery {
            grid_detail(total - unread, total, new, ctx.latest.get(&s.id).copied())
        } else if ctx.section == 3 {
            browse_page::catalogue_detail(s.publication_status, total)
        } else {
            String::new()
        },
        list_detail: if library {
            list_detail(&status_label, &s.id.source_id, downloaded)
        } else if ctx.section == 3 {
            browse_page::catalogue_detail(s.publication_status, total)
        } else {
            String::new()
        },
        artwork_key: crate::artwork::key(s),
        // A last-viewed gallery image does not imply that all preceding
        // images were viewed. Keep manual status intact.
        completed: if gallery { 0 } else { (total - unread) as i32 },
        total: if gallery { 0 } else { total as i32 },
    }
}

/// The built-in status and the user category a chip index selects (0 is All,
/// then the built-in statuses, then the user's categories).
pub(super) fn filter_for(
    category: usize,
    categories: &[reader_domain::Category],
) -> (Option<String>, Option<reader_domain::ReadingStatus>) {
    let builtins = reader_domain::ReadingStatus::BUILTINS;
    let id = category
        .checked_sub(builtins.len() + 1)
        .and_then(|index| categories.get(index))
        .map(|category| category.id.clone());
    let status = category
        .checked_sub(1)
        .and_then(|index| builtins.get(index))
        .copied();
    (id, status)
}

/// A filtered, sorted Library with its card fields, built off the UI thread.
pub(super) struct Projection {
    pub rows: Vec<Series>,
    pub items: Vec<SeriesFields>,
    pub filters: FilterSheet,
}

/// One category's titles in order, with the indexes their cards need.
pub(super) struct Selection {
    pub rows: Vec<Series>,
    pub(super) filters: FilterSheet,
    counts: HashMap<SeriesId, (usize, usize)>,
    pub(super) buckets: HashMap<SeriesId, reader_domain::ReadingStatus>,
}

// The Library's view state, passed as it is held by the caller.
#[allow(clippy::too_many_arguments)]
pub(super) fn project(
    snapshot: &ReaderState,
    query: &str,
    category_id: Option<&str>,
    status: Option<reader_domain::ReadingStatus>,
    sort_code: i32,
    reversed: bool,
    download_states: &BTreeMap<ChapterId, reader_downloads::JobStatus>,
    filters: &Filters,
) -> Projection {
    let selection = select(
        snapshot,
        query,
        category_id,
        status,
        sort_code,
        reversed,
        download_states,
        filters,
    );
    let items = selection.fields(snapshot, &selection.rows, download_states);
    Projection {
        rows: selection.rows,
        items,
        filters: selection.filters,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn select(
    snapshot: &ReaderState,
    query: &str,
    category_id: Option<&str>,
    status: Option<reader_domain::ReadingStatus>,
    sort_code: i32,
    reversed: bool,
    download_states: &BTreeMap<ChapterId, reader_downloads::JobStatus>,
    filters: &Filters,
) -> Selection {
    let counts = series_chapter_counts(&snapshot.chapters, &snapshot.progress);
    let buckets = buckets(snapshot, &counts);
    let series_by_id: HashMap<&SeriesId, &Series> =
        snapshot.series.iter().map(|s| (&s.id, s)).collect();
    let rows: Vec<Series> = snapshot
        .library
        .iter()
        .filter(|l| {
            category_id.is_none_or(|id| l.categories.contains(id))
                && status.is_none_or(|status| buckets.get(&l.series) == Some(&status))
        })
        .filter_map(|l| series_by_id.get(&l.series).copied())
        .filter(|s| query.is_empty() || s.title.to_lowercase().contains(query))
        .cloned()
        .collect();
    let (mut rows, sheet) = apply_filters(snapshot, rows, filters, &counts, download_states);
    sort(&mut rows, sort_code, reversed, snapshot, &counts);
    Selection {
        rows,
        filters: sheet,
        counts,
        buckets,
    }
}

impl Selection {
    /// The cards of `rows`, some or all of this selection's titles.
    pub(super) fn fields(
        &self,
        snapshot: &ReaderState,
        rows: &[Series],
        download_states: &BTreeMap<ChapterId, reader_downloads::JobStatus>,
    ) -> Vec<SeriesFields> {
        let library_by_id: HashMap<&SeriesId, &reader_domain::LibraryEntry> =
            snapshot.library.iter().map(|l| (&l.series, l)).collect();
        let mut downloaded: HashMap<&SeriesId, usize> = HashMap::new();
        for (chapter, status) in download_states {
            if *status == reader_downloads::JobStatus::Complete {
                *downloaded.entry(&chapter.series).or_default() += 1;
            }
        }
        let mut chapter_ids: HashMap<&SeriesId, Vec<&str>> = HashMap::new();
        for chapter in &snapshot.chapters {
            chapter_ids
                .entry(&chapter.id.series)
                .or_default()
                .push(chapter.id.local_id.as_str());
        }
        let context = SeriesContext {
            section: 0,
            counts: &self.counts,
            buckets: &self.buckets,
            library: &library_by_id,
            downloaded: &downloaded,
            chapter_ids: &chapter_ids,
            latest: &latest_numbers(&snapshot.chapters),
        };
        rows.iter().map(|s| series_fields(&context, s)).collect()
    }
}

/// Library's Refresh and filters. The page's other callbacks
/// reach the window through `page_factories.rs`.
pub(super) fn wire(app: &Arc<Controller>, ui: &AppWindow) {
    let bridge = ui.global::<nova_reader_ui::LibraryBridge>();
    let weak = ui.as_weak();
    bridge.on_refresh(move || {
        if let Some(ui) = weak.upgrade() {
            ui.invoke_browse("refresh".into());
        }
    });
    let owner = Arc::downgrade(app);
    let weak = ui.as_weak();
    bridge.on_filter_toggled(move |section, key| {
        if let (Some(app), Some(ui)) = (owner.upgrade(), weak.upgrade()) {
            app.change_library_filters(&ui, |filters| filters.toggle(section, key.as_str()));
        }
    });
    let owner = Arc::downgrade(app);
    let weak = ui.as_weak();
    bridge.on_filters_cleared(move || {
        if let (Some(app), Some(ui)) = (owner.upgrade(), weak.upgrade()) {
            app.change_library_filters(&ui, Filters::clear);
        }
    });
}

// ------------------------------------------------------------------ filters

/// Filter sections, in sheet order.
pub(super) const SHOW: i32 = 0;
pub(super) const STATUS: i32 = 1;
pub(super) const SOURCE: i32 = 2;
pub(super) const GENRE: i32 = 3;
const SHOW_CHOICES: [(&str, &str); 5] = [
    ("unread", "Unread"),
    ("downloaded", "Downloaded"),
    ("new", "New chapters"),
    ("bookmarked", "Bookmarked"),
    ("local", "Local"),
];
const STATUS_CHOICES: [(&str, PublicationStatus, &str); 4] = [
    ("ongoing", PublicationStatus::Ongoing, "Ongoing"),
    ("completed", PublicationStatus::Completed, "Completed"),
    ("hiatus", PublicationStatus::OnHiatus, "On hiatus"),
    ("cancelled", PublicationStatus::Cancelled, "Cancelled"),
];
/// The most common genres only: a long tail of one-title tags is noise.
const MAX_GENRES: usize = 40;
const MAX_KEYS: usize = 256;
const MAX_KEY_BYTES: usize = 512;
const LOCAL_SOURCE: &str = "local";

/// The Library's filters: AND across sections, OR within one. Device-local,
/// kept with the last category in `library_navigation` and never synced.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Filters {
    show: BTreeSet<String>,
    status: BTreeSet<String>,
    source: BTreeSet<String>,
    genre: BTreeSet<String>,
}

impl Filters {
    fn set(&self, section: i32) -> Option<&BTreeSet<String>> {
        match section {
            SHOW => Some(&self.show),
            STATUS => Some(&self.status),
            SOURCE => Some(&self.source),
            GENRE => Some(&self.genre),
            _ => None,
        }
    }
    fn set_mut(&mut self, section: i32) -> Option<&mut BTreeSet<String>> {
        match section {
            SHOW => Some(&mut self.show),
            STATUS => Some(&mut self.status),
            SOURCE => Some(&mut self.source),
            GENRE => Some(&mut self.genre),
            _ => None,
        }
    }
    pub(super) fn is_empty(&self) -> bool {
        [SHOW, STATUS, SOURCE, GENRE]
            .iter()
            .all(|section| self.set(*section).is_none_or(BTreeSet::is_empty))
    }
    pub(super) fn is_selected(&self, section: i32, key: &str) -> bool {
        self.set(section).is_some_and(|set| set.contains(key))
    }
    /// Turn one choice on or off. Unknown sections and oversized keys are ignored.
    pub(super) fn toggle(&mut self, section: i32, key: &str) {
        if key.is_empty() || key.len() > MAX_KEY_BYTES {
            return;
        }
        let Some(set) = self.set_mut(section) else {
            return;
        };
        if !set.remove(key) && set.len() < MAX_KEYS {
            set.insert(key.to_owned());
        }
    }
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }
    /// Bounded, so a damaged record cannot blow up a render.
    pub(super) fn valid(&self) -> bool {
        [SHOW, STATUS, SOURCE, GENRE].iter().all(|section| {
            self.set(*section).is_none_or(|set| {
                set.len() <= MAX_KEYS
                    && set
                        .iter()
                        .all(|key| !key.is_empty() && key.len() <= MAX_KEY_BYTES)
            })
        })
    }
    /// Whether a title passes: every section with picks needs one of them.
    fn passes(&self, facts: &Facts) -> bool {
        [SHOW, STATUS, SOURCE, GENRE].iter().all(|section| {
            self.set(*section).is_none_or(|set| {
                set.is_empty() || set.iter().any(|key| facts.matches(*section, key))
            })
        })
    }
}

/// What the filters can see of one title.
struct Facts<'a> {
    unread: bool,
    downloaded: bool,
    new: bool,
    bookmarked: bool,
    status: PublicationStatus,
    source: &'a str,
    genres: BTreeSet<String>,
}

impl Facts<'_> {
    fn matches(&self, section: i32, key: &str) -> bool {
        match section {
            SHOW => match key {
                "unread" => self.unread,
                "downloaded" => self.downloaded,
                "new" => self.new,
                "bookmarked" => self.bookmarked,
                "local" => self.source == LOCAL_SOURCE,
                _ => false,
            },
            STATUS => STATUS_CHOICES
                .iter()
                .any(|(choice, status, _)| *choice == key && *status == self.status),
            SOURCE => self.source == key,
            GENRE => self.genres.contains(key),
            _ => false,
        }
    }
}

/// A genre's key: case and surrounding space never split one genre in two.
pub(super) fn genre_key(genre: &str) -> String {
    genre.trim().to_lowercase()
}

/// One sheet choice or active chip, as plain data (built off the UI thread).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct FilterChoice {
    pub section: i32,
    pub key: String,
    pub label: String,
    pub count: usize,
    pub selected: bool,
}

/// The sheet's sections (those with data) and the active chips.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct FilterSheet {
    pub sections: Vec<(i32, String, Vec<FilterChoice>)>,
    pub active: Vec<FilterChoice>,
}

impl FilterSheet {
    /// Hand the sheet to the page (UI thread).
    pub(super) fn publish(&self, ui: &AppWindow) {
        let option = |choice: &FilterChoice| crate::LibraryFilterOption {
            section: choice.section,
            key: choice.key.as_str().into(),
            label: choice.label.as_str().into(),
            count: i32::try_from(choice.count).unwrap_or(i32::MAX),
            selected: choice.selected,
        };
        let sections: Vec<crate::LibraryFilterSection> = self
            .sections
            .iter()
            .map(|(section, title, choices)| crate::LibraryFilterSection {
                section: *section,
                title: title.as_str().into(),
                options: ModelRc::new(VecModel::from(
                    choices.iter().map(option).collect::<Vec<_>>(),
                )),
            })
            .collect();
        let bridge = ui.global::<nova_reader_ui::LibraryBridge>();
        bridge.set_filter_sections(ModelRc::new(VecModel::from(sections)));
        bridge.set_active_filters(ModelRc::new(VecModel::from(
            self.active.iter().map(option).collect::<Vec<_>>(),
        )));
    }
}

/// Narrow `candidates` (the current category and search) by `filters`, and
/// build the sheet: counts are the candidates each choice matches on its own,
/// so they follow the category. Status, Source and Genre appear only when the
/// library has such data; a pick that no longer matches anything stays listed
/// so it can be turned off.
pub(super) fn apply_filters(
    snapshot: &ReaderState,
    candidates: Vec<Series>,
    filters: &Filters,
    counts: &HashMap<SeriesId, (usize, usize)>,
    download_states: &BTreeMap<ChapterId, reader_downloads::JobStatus>,
) -> (Vec<Series>, FilterSheet) {
    let mut downloaded: HashSet<&SeriesId> = HashSet::new();
    for (chapter, status) in download_states {
        if *status == reader_downloads::JobStatus::Complete {
            downloaded.insert(&chapter.series);
        }
    }
    let bookmarked: HashSet<&SeriesId> = snapshot
        .bookmarks
        .iter()
        .map(|bookmark| &bookmark.chapter.series)
        .collect();
    let wanted: HashSet<&SeriesId> = candidates.iter().map(|s| &s.id).collect();
    let mut chapter_ids: HashMap<&SeriesId, Vec<&str>> = HashMap::new();
    for chapter in &snapshot.chapters {
        if wanted.contains(&chapter.id.series) {
            chapter_ids
                .entry(&chapter.id.series)
                .or_default()
                .push(chapter.id.local_id.as_str());
        }
    }
    let facts: Vec<Facts> = candidates
        .iter()
        .map(|s| Facts {
            unread: counts.get(&s.id).is_some_and(|(_, unread)| *unread > 0),
            downloaded: downloaded.contains(&s.id),
            new: crate::chapter_news::unseen_count(
                &s.id,
                chapter_ids.get(&s.id).into_iter().flatten().copied(),
            ) > 0,
            bookmarked: bookmarked.contains(&s.id),
            status: s.publication_status,
            source: s.id.source_id.as_str(),
            genres: s.genres.iter().map(|g| genre_key(g)).collect(),
        })
        .collect();
    let count = |section: i32, key: &str| facts.iter().filter(|f| f.matches(section, key)).count();
    let choice = |section: i32, key: &str, label: String| FilterChoice {
        section,
        key: key.to_owned(),
        label,
        count: count(section, key),
        selected: filters.is_selected(section, key),
    };

    // What the whole library has, so sections and choices do not come and go
    // with the category.
    let in_library: HashSet<&SeriesId> = snapshot.library.iter().map(|l| &l.series).collect();
    let library: Vec<&Series> = snapshot
        .series
        .iter()
        .filter(|s| in_library.contains(&s.id))
        .collect();
    let mut sections = Vec::new();
    sections.push((
        SHOW,
        text::tr("Show"),
        SHOW_CHOICES
            .iter()
            .map(|&(key, label)| choice(SHOW, key, text::tr(label)))
            .collect::<Vec<_>>(),
    ));
    let statuses: Vec<FilterChoice> = STATUS_CHOICES
        .iter()
        .filter(|&&(key, status, _)| {
            filters.is_selected(STATUS, key)
                || library.iter().any(|s| s.publication_status == status)
        })
        .map(|&(key, _, label)| choice(STATUS, key, text::tr(label)))
        .collect();
    if !statuses.is_empty() {
        sections.push((STATUS, text::tr("Status"), statuses));
    }
    let mut sources: BTreeMap<&str, usize> = BTreeMap::new();
    for s in &library {
        *sources.entry(s.id.source_id.as_str()).or_default() += 1;
    }
    for key in filters.set(SOURCE).into_iter().flatten() {
        sources.entry(key.as_str()).or_default();
    }
    let mut sources: Vec<(&str, usize)> = sources.into_iter().collect();
    sources.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    if !sources.is_empty() {
        let name = |id: &str| {
            if id == LOCAL_SOURCE {
                return text::tr("Local files");
            }
            snapshot
                .sources
                .iter()
                .find(|source| source.id == id)
                .map(|source| source.name.clone())
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| id.to_owned())
        };
        sections.push((
            SOURCE,
            text::tr("Source"),
            sources
                .iter()
                .map(|&(key, _)| choice(SOURCE, key, name(key)))
                .collect(),
        ));
    }
    // Genre keys with the spelling most titles use as the label.
    let mut genres: HashMap<String, (usize, BTreeMap<&str, usize>)> = HashMap::new();
    for s in &library {
        let mut seen = HashSet::new();
        for genre in &s.genres {
            let key = genre_key(genre);
            if key.is_empty() || key.len() > MAX_KEY_BYTES || !seen.insert(key.clone()) {
                continue;
            }
            let entry = genres.entry(key).or_default();
            entry.0 += 1;
            *entry.1.entry(genre.trim()).or_default() += 1;
        }
    }
    let mut genres: Vec<(String, usize, String)> = genres
        .into_iter()
        .map(|(key, (titles, spellings))| {
            let label = spellings
                .into_iter()
                .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(a.0)))
                .map(|(spelling, _)| spelling.to_owned())
                .unwrap_or_else(|| key.clone());
            (key, titles, label)
        })
        .collect();
    genres.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.2.to_lowercase().cmp(&b.2.to_lowercase()))
    });
    genres.truncate(MAX_GENRES);
    for key in filters.set(GENRE).into_iter().flatten() {
        if !genres.iter().any(|(listed, _, _)| listed == key) {
            genres.push((key.clone(), 0, key.clone()));
        }
    }
    if !genres.is_empty() {
        genres.sort_by_cached_key(|genre| genre.2.to_lowercase());
        sections.push((
            GENRE,
            text::tr("Genre"),
            genres
                .into_iter()
                .map(|(key, _, label)| choice(GENRE, key.as_str(), label))
                .collect(),
        ));
    }
    let active = sections
        .iter()
        .flat_map(|(_, _, choices)| choices.iter().filter(|c| c.selected).cloned())
        .collect();
    let keep: Vec<bool> = facts.iter().map(|facts| filters.passes(facts)).collect();
    drop(facts);
    let kept = candidates
        .into_iter()
        .zip(keep)
        .filter_map(|(series, keep)| keep.then_some(series))
        .collect();
    (kept, FilterSheet { sections, active })
}

#[cfg(test)]
mod filter_tests {
    use super::*;

    fn facts(source: &str) -> Facts<'_> {
        Facts {
            unread: false,
            downloaded: false,
            new: false,
            bookmarked: false,
            status: PublicationStatus::Unknown,
            source,
            genres: BTreeSet::new(),
        }
    }

    #[test]
    fn filters_are_or_within_a_section_and_and_across() {
        let mut filters = Filters::default();
        assert!(filters.is_empty());
        filters.toggle(SOURCE, "a");
        filters.toggle(SOURCE, "b");
        assert!(filters.passes(&facts("a")));
        assert!(filters.passes(&facts("b")));
        assert!(!filters.passes(&facts("c")));
        filters.toggle(SHOW, "unread");
        assert!(!filters.passes(&facts("a")));
        let unread = Facts {
            unread: true,
            ..facts("a")
        };
        assert!(filters.passes(&unread));
        filters.toggle(SHOW, "unread");
        assert!(filters.passes(&facts("a")));
        filters.toggle(SHOW, "local");
        assert!(!filters.passes(&facts(LOCAL_SOURCE)));
        filters.toggle(SOURCE, LOCAL_SOURCE);
        assert!(filters.passes(&facts(LOCAL_SOURCE)));
        filters.clear();
        assert!(filters.is_empty() && filters.valid());
    }

    #[test]
    fn filters_ignore_unknown_sections_and_oversized_keys() {
        let mut filters = Filters::default();
        filters.toggle(9, "x");
        filters.toggle(GENRE, "");
        filters.toggle(GENRE, &"x".repeat(MAX_KEY_BYTES + 1));
        assert!(filters.is_empty());
        let genres = Facts {
            genres: [genre_key(" Action ")].into(),
            ..facts("a")
        };
        filters.toggle(GENRE, "action");
        assert!(filters.passes(&genres));
    }

    #[test]
    fn filters_round_trip_and_reject_unknown_fields() {
        let mut filters = Filters::default();
        filters.toggle(STATUS, "ongoing");
        let json = serde_json::to_string(&filters).unwrap();
        assert_eq!(serde_json::from_str::<Filters>(&json).unwrap(), filters);
        assert_eq!(
            serde_json::from_str::<Filters>("{}").unwrap(),
            Filters::default()
        );
        assert!(serde_json::from_str::<Filters>(r#"{"year":["2020"]}"#).is_err());
    }
}
