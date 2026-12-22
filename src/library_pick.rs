//! Pick for me in My Library: one random title that fits a type, a chapter
//! count and a genre. Offline and local: everything comes from the stored
//! library, is read once per sheet on a worker, and a title is not shown again
//! until every fitting one has been. The open sheet is `View::library_pick`.
use super::*;
use nova_reader_ui::LibraryBridge;
use reader_domain::{ReaderState, ReadingMode, ReadingStatus, SeriesId};

/// The most chapters a pick may have; the first choice is any number.
const CHAPTERS: [Option<usize>; 3] = [None, Some(25), Some(100)];

/// Only the latest opening may deliver its titles.
static OPENING: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Manga,
    Webtoon,
    /// Manhua and western comics: known, but neither of the two on offer.
    Comic,
}

impl Kind {
    fn of(mode: ReadingMode) -> Option<Self> {
        match mode {
            ReadingMode::Webtoon => Some(Self::Webtoon),
            ReadingMode::RightToLeft => Some(Self::Manga),
            ReadingMode::LeftToRight => Some(Self::Comic),
            ReadingMode::Vertical => None,
        }
    }

    /// What the title is read as: its own reader mode where that says so,
    /// else the same tags and source the automatic reader mode goes by.
    fn detect(series: &Series, source: &str, choice: ModeChoice) -> Option<Self> {
        match choice {
            ModeChoice::LongStripWithGaps => return Some(Self::Webtoon),
            ModeChoice::Manual(mode @ (ReadingMode::Webtoon | ReadingMode::RightToLeft)) => {
                return Self::of(mode);
            }
            _ => {}
        }
        crate::reader_modes::classify(&series.genres, source).and_then(Self::of)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Manga => "Manga",
            Self::Webtoon => "Webtoon",
            Self::Comic => "Comic",
        }
    }
}

/// What a pick needs to know of a library title.
#[derive(Clone, Debug, PartialEq)]
struct Candidate {
    series: Series,
    kind: Option<Kind>,
    /// 0 while the chapter list was never loaded.
    chapters: usize,
    finished: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Filters {
    kind: Option<Kind>,
    /// Titles with exactly this many chapters still fit.
    most: Option<usize>,
    /// A [`library_view::genre_key`]; empty is any.
    genre: String,
    unfinished: bool,
}

impl Filters {
    /// Whether the title fits; `None` when it might, but its type or chapter
    /// count is not known.
    fn fits(&self, title: &Candidate) -> Option<bool> {
        if self.unfinished && title.finished
            || !self.genre.is_empty()
                && !title
                    .series
                    .genres
                    .iter()
                    .any(|genre| library_view::genre_key(genre) == self.genre)
        {
            return Some(false);
        }
        let kind = match (self.kind, title.kind) {
            (None, _) => Some(true),
            (Some(_), None) => None,
            (Some(wanted), Some(kind)) => Some(wanted == kind),
        };
        let chapters = match (self.most, title.chapters) {
            (None, _) => Some(true),
            (Some(_), 0) => None,
            (Some(most), chapters) => Some(chapters <= most),
        };
        match (kind, chapters) {
            (Some(false), _) | (_, Some(false)) => Some(false),
            (Some(true), Some(true)) => Some(true),
            _ => None,
        }
    }
}

#[derive(Default)]
pub(super) struct Session {
    titles: Vec<Candidate>,
    filters: Filters,
    shown: HashSet<SeriesId>,
    current: Option<SeriesId>,
}

impl Session {
    fn fitting(&self) -> Vec<&Candidate> {
        self.titles
            .iter()
            .filter(|title| self.filters.fits(title) == Some(true))
            .collect()
    }

    /// Titles left out only because their type or chapter count is not known.
    fn unknown(&self) -> usize {
        self.titles
            .iter()
            .filter(|title| self.filters.fits(title).is_none())
            .count()
    }

    /// New filters start over.
    fn filter(&mut self, filters: Filters, random: u64) {
        self.filters = filters;
        self.shown.clear();
        self.current = None;
        self.next(random);
    }

    /// Go to a title not shown yet; once all were, start again with any other
    /// than the one on screen.
    fn next(&mut self, random: u64) {
        let fitting: Vec<SeriesId> = self
            .fitting()
            .into_iter()
            .map(|title| title.series.id.clone())
            .collect();
        let mut open: Vec<&SeriesId> = fitting
            .iter()
            .filter(|title| !self.shown.contains(title))
            .collect();
        if open.is_empty() {
            self.shown.clear();
            open = fitting
                .iter()
                .filter(|title| fitting.len() == 1 || self.current.as_ref() != Some(title))
                .collect();
        }
        self.current =
            (!open.is_empty()).then(|| open[(random % open.len() as u64) as usize].clone());
        self.shown.extend(self.current.clone());
    }

    fn picked(&self) -> Option<&Candidate> {
        let current = self.current.as_ref()?;
        self.titles.iter().find(|title| title.series.id == *current)
    }

    /// The cover on the sheet, so the grid's cleanup leaves it alone.
    pub(super) fn poster_key(&self) -> Option<String> {
        self.picked()
            .map(|title| crate::artwork::key(&title.series))
    }
}

/// Every genre of the titles once, by name.
fn genres(titles: &[Candidate]) -> Vec<String> {
    let mut genres: Vec<String> = titles
        .iter()
        .flat_map(|title| &title.series.genres)
        .map(|genre| genre.trim().to_owned())
        .filter(|genre| !genre.is_empty())
        .collect();
    genres.sort_by_cached_key(|genre| library_view::genre_key(genre));
    genres.dedup_by_key(|genre| library_view::genre_key(genre));
    genres
}

/// Read what a pick needs for each title in the library.
fn candidates(state: &ReaderState, mode: impl Fn(&SeriesId) -> ModeChoice) -> Vec<Candidate> {
    let counts = series_chapter_counts(&state.chapters, &state.progress);
    let buckets = library_view::buckets(state, &counts);
    state
        .series
        .iter()
        .filter_map(|series| {
            // Only titles in the library have a bucket.
            let bucket = buckets.get(&series.id)?;
            let (chapters, unread) = counts.get(&series.id).copied().unwrap_or_default();
            let source = crate::reader_modes::stored_source_name(state, &series.id.source_id);
            Some(Candidate {
                kind: Kind::detect(series, source, mode(&series.id)),
                chapters,
                finished: *bucket == ReadingStatus::Completed || chapters > 0 && unread == 0,
                series: series.clone(),
            })
        })
        .collect()
}

fn random() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::hash::RandomState::new().build_hasher().finish()
}

/// During a render: the sheet closes with the Library page and the profile.
pub(super) fn settle(view: &mut View, ui: &AppWindow) {
    if view.section != 0 {
        view.library_pick = None;
    }
    let bridge = ui.global::<LibraryBridge>();
    if view.library_pick.is_none() && bridge.get_pick_open() {
        bridge.set_pick_open(false);
    }
}

/// Set (or drop) the sheet's cover when its key `matches`.
pub(crate) fn set_poster(ui: &AppWindow, matches: impl Fn(&str) -> bool, image: &slint::Image) {
    let bridge = ui.global::<LibraryBridge>();
    if bridge.get_pick_open() && matches(bridge.get_pick_artwork_key().as_str()) {
        bridge.set_pick_poster(image.clone());
    }
}

impl Controller {
    fn open_pick_sheet(self: &Arc<Self>, ui: &AppWindow) {
        let opening = OPENING.fetch_add(1, Ordering::AcqRel) + 1;
        {
            let mut view = self.view();
            if view.section != 0 {
                return;
            }
            view.library_pick = Some(Session::default());
        }
        let bridge = ui.global::<LibraryBridge>();
        bridge.set_pick_type(0);
        bridge.set_pick_chapters(0);
        bridge.set_pick_genre(0);
        bridge.set_pick_unfinished(true);
        bridge.set_pick_genres(ModelRc::default());
        bridge.set_pick_loading(true);
        bridge.set_pick_found(false);
        bridge.set_pick_count(0);
        bridge.set_pick_unknown(0);
        bridge.set_pick_open(true);
        let app = self.clone();
        let read = move || {
            let Ok(state) = app.services.domain.shared() else {
                return Vec::new();
            };
            candidates(&state, |series| {
                crate::reader_modes::load(series, None).unwrap_or_default()
            })
        };
        // Tests drive the controller without an event loop.
        #[cfg(test)]
        self.pick_titles_ready(ui, opening, read());
        #[cfg(not(test))]
        {
            let app = self.clone();
            let weak = ui.as_weak();
            crate::profiles::spawn(move || {
                let titles = read();
                let _ = crate::perf::OnUi::on_ui(&weak, move |ui| {
                    app.pick_titles_ready(&ui, opening, titles);
                });
            });
        }
    }

    fn pick_titles_ready(&self, ui: &AppWindow, opening: u64, titles: Vec<Candidate>) {
        if OPENING.load(Ordering::Acquire) != opening {
            return;
        }
        let genres = genres(&titles);
        match self.view().library_pick.as_mut() {
            Some(session) => session.titles = titles,
            None => return,
        }
        let bridge = ui.global::<LibraryBridge>();
        bridge.set_pick_genres(ModelRc::new(VecModel::from(
            std::iter::once(text::tr("Any genre").into())
                .chain(genres.into_iter().map(slint::SharedString::from))
                .collect::<Vec<slint::SharedString>>(),
        )));
        bridge.set_pick_loading(false);
        self.pick_filters_changed(ui);
    }

    fn pick_filters_changed(&self, ui: &AppWindow) {
        let bridge = ui.global::<LibraryBridge>();
        if bridge.get_pick_loading() {
            return;
        }
        let row = |index: i32| usize::try_from(index).unwrap_or_default();
        let filters = Filters {
            kind: match bridge.get_pick_type() {
                1 => Some(Kind::Manga),
                2 => Some(Kind::Webtoon),
                _ => None,
            },
            most: CHAPTERS
                .get(row(bridge.get_pick_chapters()))
                .copied()
                .flatten(),
            // Row 0 is any genre.
            genre: match row(bridge.get_pick_genre()) {
                0 => String::new(),
                index => library_view::genre_key(
                    &bridge.get_pick_genres().row_data(index).unwrap_or_default(),
                ),
            },
            unfinished: bridge.get_pick_unfinished(),
        };
        if let Some(session) = self.view().library_pick.as_mut() {
            session.filter(filters, random());
        }
        self.publish_pick(ui);
    }

    fn pick_another(&self, ui: &AppWindow) {
        if let Some(session) = self.view().library_pick.as_mut() {
            session.next(random());
        }
        self.publish_pick(ui);
    }

    fn publish_pick(&self, ui: &AppWindow) {
        let (picked, count, unknown) = match self.view().library_pick.as_ref() {
            Some(session) => (
                session.picked().cloned(),
                session.fitting().len(),
                session.unknown(),
            ),
            None => return,
        };
        let bridge = ui.global::<LibraryBridge>();
        bridge.set_pick_count(count as i32);
        bridge.set_pick_unknown(unknown as i32);
        bridge.set_pick_found(picked.is_some());
        let Some(picked) = picked else {
            bridge.set_pick_artwork_key("".into());
            return;
        };
        bridge.set_pick_title(picked.series.title.as_str().into());
        bridge
            .set_pick_facts(text::pick_facts(picked.kind.map(Kind::label), picked.chapters).into());
        let genres: Vec<&str> = picked
            .series
            .genres
            .iter()
            .map(|genre| genre.trim())
            .filter(|genre| !genre.is_empty())
            .take(3)
            .collect();
        bridge.set_pick_genre_line(genres.join(", ").into());
        let poster = self.artwork.cached_image(&picked.series);
        let missing = poster.is_none();
        bridge.set_pick_artwork_key(crate::artwork::key(&picked.series).into());
        bridge.set_pick_poster(poster.unwrap_or_default());
        if missing {
            // Arrives through `set_poster`.
            self.artwork.request(&picked.series);
        }
    }

    fn open_picked_title(self: &Arc<Self>, ui: &AppWindow) {
        let picked = self
            .view()
            .library_pick
            .as_ref()
            .and_then(|session| session.current.clone());
        self.close_pick_sheet(ui);
        // The title may have left the library since the sheet was opened.
        let series = picked.and_then(|id| {
            let state = self.services.domain.shared().ok()?;
            state.library.iter().find(|entry| entry.series == id)?;
            state.series.iter().find(|series| series.id == id).cloned()
        });
        if let Some(series) = series {
            self.open_series(ui, series);
        }
    }

    fn close_pick_sheet(&self, ui: &AppWindow) {
        OPENING.fetch_add(1, Ordering::AcqRel);
        self.view().library_pick = None;
        let bridge = ui.global::<LibraryBridge>();
        bridge.set_pick_open(false);
        bridge.set_pick_artwork_key("".into());
        bridge.set_pick_poster(slint::Image::default());
    }
}

/// Connect the Library's Pick for me sheet.
pub(super) fn wire(app: &Arc<Controller>, ui: &AppWindow) {
    let bridge = ui.global::<LibraryBridge>();
    macro_rules! wire {
        ($register:ident, $action:ident) => {{
            let owner = Arc::downgrade(app);
            let weak = ui.as_weak();
            bridge.$register(move || {
                if let (Some(app), Some(ui)) = (owner.upgrade(), weak.upgrade()) {
                    app.$action(&ui);
                }
            });
        }};
    }
    wire!(on_pick_start, open_pick_sheet);
    wire!(on_pick_changed, pick_filters_changed);
    wire!(on_pick_another, pick_another);
    wire!(on_pick_open_title, open_picked_title);
    wire!(on_pick_close, close_pick_sheet);
}

#[cfg(test)]
#[path = "library_pick_tests.rs"]
mod tests;
