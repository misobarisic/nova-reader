//! The categories either side of the shown Library category, drawn beside the
//! grid while a swipe drags them in (`LibraryPagerPage`).
use super::*;
use crate::perf::OnUi;
use library_view::SeriesFields;
use nova_reader_ui::{LibraryBridge, LibraryPagerCategory};

/// Cards per page: a tall phone or a wide window's first screenful.
const CARDS: usize = 40;
/// Missing covers fetched per page, about what a phone page shows.
const COVERS: usize = 15;
/// Renders come in bursts (sync, refreshes); the pages wait for a quiet moment.
const QUIET: std::time::Duration = std::time::Duration::from_millis(150);

/// Which category switch or render the latest pages belong to.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// One neighbour, built off the UI thread.
#[derive(Default)]
struct Page {
    cards: Vec<(Series, SeriesFields)>,
    deep: Vec<(Series, SeriesFields)>,
    /// Row index `deep` starts at; `None` for a category left at its top.
    start: Option<usize>,
    fraction: f32,
}

impl Page {
    fn build(
        snapshot: &reader_domain::ReaderState,
        projection: &library_view::Selection,
        position: &library_navigation::Position,
        download_states: &BTreeMap<ChapterId, reader_downloads::JobStatus>,
    ) -> Self {
        let rows = &projection.rows;
        let start = (!position.series_key.is_empty())
            .then(|| {
                rows.iter().position(|series| {
                    serde_json::to_string(&series.id).ok().as_deref()
                        == Some(position.series_key.as_str())
                })
            })
            .flatten();
        let window = |from: usize| {
            let rows = &rows[from..rows.len().min(from + CARDS)];
            rows.iter()
                .cloned()
                .zip(projection.fields(snapshot, rows, download_states))
                .collect()
        };
        Self {
            cards: window(0),
            deep: start.map(window).unwrap_or_default(),
            start,
            fraction: position.fraction,
        }
    }
}

impl Controller {
    /// Rebuild both pages for the shown category, once things are quiet.
    pub(super) fn schedule_library_pages(&self, ui: &AppWindow) {
        let Some(app) = LIFECYCLE
            .get()
            .and_then(Weak::upgrade)
            .filter(|app| std::ptr::eq(Arc::as_ptr(app), self))
        else {
            return;
        };
        let generation = GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
        let weak = ui.as_weak();
        slint::Timer::single_shot(QUIET, move || {
            if GENERATION.load(Ordering::Acquire) == generation
                && let Some(ui) = weak.upgrade()
            {
                app.refresh_library_pages(&ui);
            }
        });
    }

    /// Rebuild both pages for the shown category now, on a worker.
    pub(super) fn refresh_library_pages(self: &Arc<Self>, ui: &AppWindow) {
        let generation = GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
        let (snapshot, query, filters, download_states, category, positions) = {
            let view = self.view();
            let Some(snapshot) = view.rendered.clone().filter(|_| view.section == 0) else {
                return;
            };
            let navigation = &view.library_navigation;
            let category = navigation.category_index(&snapshot.categories);
            let position = |index| navigation.position_of(index, &snapshot.categories);
            let positions = [category.checked_sub(1).map(position), {
                let last = reader_domain::ReadingStatus::BUILTINS.len() + snapshot.categories.len();
                (category < last).then(|| position(category + 1))
            }];
            (
                snapshot.clone(),
                view.query.to_lowercase(),
                navigation.filters().clone(),
                view.download_states.clone(),
                category,
                positions,
            )
        };
        let appearance = ui.global::<Appearance>();
        let sort = appearance.get_library_sort();
        let reversed = appearance.get_library_sort_reversed();
        let app = self.clone();
        let weak = ui.as_weak();
        crate::profiles::spawn(move || {
            let build = |index: usize, position: &library_navigation::Position| {
                let (category_id, status) = library_view::filter_for(index, &snapshot.categories);
                let selection = library_view::select(
                    &snapshot,
                    &query,
                    category_id.as_deref(),
                    status,
                    sort,
                    reversed,
                    &download_states,
                    &filters,
                );
                Page::build(&snapshot, &selection, position, &download_states)
            };
            let mut pages = [Page::default(), Page::default()];
            for (side, position) in positions.iter().enumerate() {
                if GENERATION.load(Ordering::Acquire) != generation {
                    return;
                }
                if let Some(position) = position {
                    pages[side] = build(category + 2 * side - 1, position);
                }
            }
            let _ = weak.on_ui(move |ui| {
                if GENERATION.load(Ordering::Acquire) == generation {
                    app.publish_library_pages(&ui, category, pages);
                }
            });
        });
    }

    fn publish_library_pages(&self, ui: &AppWindow, category: usize, pages: [Page; 2]) {
        let mut wanted = Vec::new();
        let view = self.view();
        let [previous, next] = pages.map(|page| {
            // The covers a swipe would show first: the remembered row's, or
            // the top's.
            let shown = if page.start.is_some() {
                &page.deep
            } else {
                &page.cards
            };
            wanted.extend(shown.iter().take(COVERS).map(|(series, _)| series.clone()));
            let model = |cards: Vec<(Series, SeriesFields)>| {
                ModelRc::new(VecModel::from(
                    cards
                        .into_iter()
                        .map(|(series, fields)| {
                            fields.into_row(
                                self.artwork.cached_image(&series).unwrap_or_default(),
                                library_selection::is_selected(&view, &series.id),
                            )
                        })
                        .collect::<Vec<_>>(),
                ))
            };
            LibraryPagerCategory {
                cards: model(page.cards),
                deep: model(page.deep),
                start: page
                    .start
                    .and_then(|start| i32::try_from(start).ok())
                    .unwrap_or(-1),
                fraction: page.fraction,
            }
        });
        drop(view);
        let bridge = ui.global::<LibraryBridge>();
        bridge.set_pager_prev(previous);
        bridge.set_pager_next(next);
        bridge.set_pager_category(category as i32);
        // Kept while the Library is up, so a scroll's artwork pruning does not
        // cancel or evict them (see `request_artwork`).
        self.view().pager_artwork = wanted.iter().map(crate::artwork::key).collect();
        for series in &wanted {
            self.artwork.request(series);
        }
    }
}

/// Set (or drop) the cover of every page card whose key `matches`.
pub(crate) fn set_posters(ui: &AppWindow, matches: impl Fn(&str) -> bool, image: &slint::Image) {
    let bridge = ui.global::<LibraryBridge>();
    for page in [bridge.get_pager_prev(), bridge.get_pager_next()] {
        for model in [page.cards, page.deep] {
            for index in 0..model.row_count() {
                if let Some(mut row) = model.row_data(index)
                    && matches(row.artwork_key.as_str())
                    && row.poster != *image
                {
                    row.poster = image.clone();
                    model.set_row_data(index, row);
                }
            }
        }
    }
}
