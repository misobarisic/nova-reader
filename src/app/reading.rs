//! The open book: page geometry, reading position, decode windows and the
//! memory budget of what is on screen.
use super::*;

// Leave half of the 64MiB display allowance for replacements: renderer/model
// references can survive until the next frame even after a model update.
pub(super) const READER_MODEL_BYTES: usize = 32 * 1024 * 1024;

thread_local! {
    /// The last geometry's page positions (`Reader::page_position`).
    static GEOMETRY: std::cell::RefCell<Option<GeometryMemo>> = const { std::cell::RefCell::new(None) };
}

/// Page positions with every input they depend on. Validated by content on
/// each use (one compare of the height list, cheap next to rebuilding it),
/// so no mutation site has to remember to invalidate it.
pub(super) struct GeometryMemo {
    pub(super) ratios: Vec<f32>,
    pub(super) pages: usize,
    pub(super) width: u32,
    pub(super) gap: u32,
    pub(super) webtoon: bool,
    pub(super) boundaries: bool,
    pub(super) chapter: ChapterId,
    pub(super) segments: Vec<(usize, usize, ChapterId)>,
    /// One more than the pages: the last entry is where the list ends.
    pub(super) positions: Vec<f32>,
}

impl GeometryMemo {
    pub(super) fn new(reader: &Reader) -> Self {
        let width = reader.viewport_width.max(1.);
        // The same left-to-right accumulation as `page_position_direct`
        // (its sums start at -0.0), so every value is bit-identical.
        let (mut ratios, mut gaps) = (-0_f32, -0_f32);
        let positions = (0..=reader.ratios.len())
            .map(|i| {
                if i > 0 {
                    ratios += reader.ratios[i - 1];
                    gaps += reader.gap_after(i - 1) / width;
                }
                ratios + gaps
            })
            .collect();
        Self {
            ratios: reader.ratios.clone(),
            pages: reader.pages.len(),
            width: reader.viewport_width.to_bits(),
            gap: reader.gap_pixels.to_bits(),
            webtoon: reader.mode == ReadingMode::Webtoon,
            boundaries: reader.chapter_boundaries,
            chapter: reader.chapter.clone(),
            segments: reader
                .segments
                .iter()
                .map(|s| (s.start, s.end, s.chapter.clone()))
                .collect(),
            positions,
        }
    }
    pub(super) fn matches(&self, reader: &Reader) -> bool {
        self.width == reader.viewport_width.to_bits()
            && self.pages == reader.pages.len()
            && self.gap == reader.gap_pixels.to_bits()
            && self.webtoon == (reader.mode == ReadingMode::Webtoon)
            && self.boundaries == reader.chapter_boundaries
            && self.segments.len() == reader.segments.len()
            && self.ratios.len() == reader.ratios.len()
            && self
                .ratios
                .iter()
                .zip(&reader.ratios)
                .all(|(a, b)| a.to_bits() == b.to_bits())
            && self
                .segments
                .iter()
                .zip(&reader.segments)
                .all(|(a, b)| a.0 == b.start && a.1 == b.end && a.2 == b.chapter)
            && self.chapter == reader.chapter
    }
}

pub(super) struct Reader {
    pub(super) chapter: ChapterId,
    pub(super) source: Option<Source>,
    pub(super) pages: Vec<PageInput>,
    pub(super) ratios: Vec<f32>,
    pub(super) requested: BTreeSet<usize>,
    pub(super) retained: BTreeSet<usize>,
    pub(super) desired: BTreeSet<usize>,
    pub(super) failed: BTreeSet<usize>,
    /// Automatic transient-failure retries already spent, per page.
    pub(super) image_retries: BTreeMap<usize, u8>,
    /// Stable page retry deadlines survive retained-reader generation changes.
    pub(super) image_retry_due: BTreeMap<String, std::time::Instant>,
    pub(super) budget_blocked: BTreeSet<usize>,
    pub(super) desired_anchor: usize,
    /// Stable identity of a previous page blocked by scroll admission.
    pub(super) reverse_demand: Option<String>,
    pub(super) window_demand: Option<reader_scroll_admission::WindowDemand>,
    pub(super) chapter_navigation: Option<reader_chapter_navigation::ChapterNavigation>,
    pub(super) decoded_bytes: BTreeMap<usize, usize>,
    // Track the requested quality, since source dimensions and the display
    // pixel limit can produce a texture narrower than that request.
    pub(super) decoded_widths: BTreeMap<usize, u32>,
    pub(super) decoded_windows: BTreeMap<usize, reader_engine::DisplayWindowPlan>,
    // Weak identity never extends the encoded-response memory cache budget.
    pub(super) decoded_responses: BTreeMap<usize, WeakPage>,
    pub(super) native_dimensions: BTreeMap<usize, reader_engine::PageDimensions>,
    pub(super) progressive_job: Option<(usize, u64)>,
    pub(super) presentations: BTreeMap<usize, reader_engine::PagePresentation>,
    pub(super) display_options: reader_engine::DisplayOptions,
    pub(super) gap_pixels: f32,
    pub(super) chapter_boundaries: bool,
    pub(super) preload_epoch: u64,
    pub(super) segments: Vec<reader_continuity::ChapterSegment>,
    pub(super) preloading: Option<ChapterId>,
    pub(super) preload_nonce: u64,
    pub(super) continuity_backwards: bool,
    pub(super) continuity_failures: BTreeMap<ChapterId, String>,
    pub(super) continuity_error: Option<(ChapterId, String)>,
    pub(super) bookmarked_chapters: BTreeSet<ChapterId>,
    pub(super) target_width: u32,
    pub(super) viewport_width: f32,
    pub(super) viewport_height: f32,
    pub(super) anchor: ResumeAnchor,
    pub(super) mode: ReadingMode,
    pub(super) mode_choice: ModeChoice,
    pub(super) automatic_mode: ReadingMode,
    pub(super) mode_switching: bool,
    pub(super) collection: bool,
    pub(super) completed: bool,
    /// Only a real reader selection may infer completion or replace progress.
    /// Neutral Pages settlement keeps this false across checkpoints and exit.
    pub(super) completion_eligible: bool,
    /// How far (in width units) the viewport top sits past the end of the
    /// anchored image, inside the gap below it, and for which page. A
    /// `ResumeAnchor` cannot encode a gap, so `restore_position` adds this
    /// back; otherwise every geometry update snaps the canvas to the image end.
    pub(super) anchor_gap: Option<(String, f32)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PositionOrigin {
    User,
    Restoration,
    ZoomSettlement,
    OverviewSettlement,
}

impl Reader {
    pub(super) fn gap_after(&self, index: usize) -> f32 {
        if self.mode != ReadingMode::Webtoon {
            return 0.;
        }
        if index + 1 < self.pages.len()
            && self.owner(index) != self.owner(index + 1)
            && self.chapter_boundaries
        {
            96.
        } else {
            self.gap_pixels
        }
    }
    /// Where page `index` starts, in widths (`index == pages` is the end).
    /// Webtoon scrolling asks this many times per frame, inside loops; each
    /// answer re-added every earlier page and searched the chapter segments
    /// twice per gap. Positions are now computed once per geometry and kept
    /// (`GEOMETRY`); `page_position_direct` is the reference they match.
    pub(super) fn page_position(&self, index: usize) -> f32 {
        GEOMETRY.with(|memo| {
            let mut memo = memo.borrow_mut();
            if !memo.as_ref().is_some_and(|memo| memo.matches(self)) {
                *memo = Some(GeometryMemo::new(self));
            }
            memo.as_ref().unwrap().positions[index]
        })
    }
    fn page_position_direct(&self, index: usize) -> f32 {
        self.ratios[..index].iter().sum::<f32>()
            + (0..index)
                .map(|i| self.gap_after(i) / self.viewport_width.max(1.))
                .sum::<f32>()
    }
    /// `page_position(i)` for every page in one pass. The ratio and gap sums
    /// accumulate left to right exactly like `page_position`'s two iterator
    /// sums (which start at -0.0), so every value is bit-identical, but the
    /// whole list costs O(n) instead of O(n^2).
    pub(super) fn page_positions(&self) -> Vec<f32> {
        let positions = self.page_positions_unchecked();
        debug_assert!(
            positions
                .iter()
                .enumerate()
                .all(|(i, p)| p.to_bits() == self.page_position_direct(i).to_bits()),
            "batched positions must equal page_position"
        );
        positions
    }
    pub(super) fn page_positions_unchecked(&self) -> Vec<f32> {
        let width = self.viewport_width.max(1.);
        let (mut ratios, mut gaps) = (-0_f32, -0_f32);
        (0..self.ratios.len())
            .map(|i| {
                if i > 0 {
                    ratios += self.ratios[i - 1];
                    gaps += self.gap_after(i - 1) / width;
                }
                ratios + gaps
            })
            .collect()
    }
    pub(super) fn total_extent(&self) -> f32 {
        self.page_position(self.ratios.len().saturating_sub(1))
            + self.ratios.last().copied().unwrap_or(0.)
    }
    pub(super) fn progress_record(&self) -> ReadingProgress {
        let index = self.anchor.page_index;
        ReadingProgress {
            chapter: self.owner(index).clone(),
            // A completed chapter keeps its read flag but no resume page, so the
            // next open starts at image one instead of the last page finished.
            // The exception is a place the viewer is actively reading in a
            // chapter already read (e.g. scrolled back up into it).
            anchor: if self.completed && !self.keeps_place_in_read_chapter() {
                ResumeAnchor::cleared()
            } else {
                ResumeAnchor::new(
                    self.page_id(index),
                    self.local_index(index),
                    self.anchor.offset(),
                )
                .unwrap_or_default()
            },
            mode: self.mode,
            last_read_at: now(),
            completed: self.completed,
        }
    }
    /// True when a chapter already marked read is being read partway: live
    /// reading (not a neutral overview), past the first image's top and short
    /// of its end. The end of a read chapter restarts, like finishing it.
    fn keeps_place_in_read_chapter(&self) -> bool {
        let index = self.anchor.page_index;
        let last = self
            .chapter_segment(index)
            .map_or(self.pages.len(), |segment| segment.end)
            .saturating_sub(1);
        self.completion_eligible
            && (self.local_index(index) > 0 || self.anchor.offset() > 0.)
            && index < last
            && !self.chapter_finished()
    }
    pub(super) fn activate_page(&mut self, index: usize) -> Option<ReadingProgress> {
        self.activate_page_by(index, false)
    }
    /// `explicit`: the Previous/Next chapter buttons. Jumping away is not
    /// finishing: the departing chapter keeps its own completion state and,
    /// unless that rule was met, its real reading position.
    pub(super) fn activate_page_by(
        &mut self,
        index: usize,
        explicit: bool,
    ) -> Option<ReadingProgress> {
        let owner = self.owner(index).clone();
        if self.chapter == owner {
            return None;
        }
        let mut old = self.progress_record();
        if index > self.anchor.page_index && !explicit {
            // Finishing a chapter keeps its read flag but drops the resume page.
            old.completed = true;
            old.anchor = ResumeAnchor::cleared();
        }
        self.source = self.source_for(index);
        self.chapter = owner;
        self.completed = self.continuity_completion(index, old.completed);
        Some(old)
    }
    pub(super) fn is_split(&self, index: usize) -> bool {
        self.presentations.get(&index).is_some_and(|p| p.split)
    }
    /// Mihon marks a chapter read when its final source image is selected;
    /// selecting the first half of a split image is enough. Loading is allowed,
    /// but an explicitly failed image cannot newly finish a chapter.
    pub(super) fn selected_image_finishes_chapter(&self, index: usize) -> bool {
        self.completion_eligible
            && !self.collection
            && index < self.pages.len()
            && self
                .chapter_segment(index)
                .map_or(self.pages.len(), |s| s.end)
                == index + 1
            && !self.failed.contains(&index)
    }
    pub(super) fn paged_chapter_finished(&self) -> bool {
        self.mode != ReadingMode::Webtoon
            && self.selected_image_finishes_chapter(self.anchor.page_index)
    }
    /// Webtoon tracks the last image whose bottom is visible or whose top has
    /// passed the viewport top (Mihon's WebtoonLayoutManager rule). The anchor
    /// stays at our top visible source point, so a short final image can be
    /// selected below it. Adjacent retained chapters never extend this chapter.
    pub(super) fn chapter_finished(&self) -> bool {
        if self.collection
            || self.pages.is_empty()
            || self.chapter_navigation.is_some()
            || self.mode_switching
        {
            return false;
        }
        if self.mode != ReadingMode::Webtoon {
            return self.paged_chapter_finished();
        }
        if self.viewport_width <= 0. || self.viewport_height <= 0. {
            return false;
        }
        let index = self.anchor.page_index;
        let last = self
            .chapter_segment(index)
            .map_or(self.pages.len(), |segment| segment.end)
            - 1;
        let viewport_start = (self.page_position(index)
            + self.ratios[index] * self.anchor.offset() as f32)
            * self.viewport_width;
        let viewport_end = viewport_start + self.viewport_height;
        let image_start = self.page_position(last) * self.viewport_width;
        let image_end = image_start + self.ratios[last] * self.viewport_width;
        self.selected_image_finishes_chapter(last)
            && image_start < viewport_end
            && image_end > viewport_start
            && (image_end <= viewport_end || image_start < viewport_start)
    }
    pub(super) fn decode_width(width: f32, scale_factor: f32) -> u32 {
        // Small layout changes share a decode, while high-density screens get
        // physical-pixel detail within a bounded display allocation.
        let physical = (width * scale_factor).clamp(128., 16384.);
        ((physical / 128.).ceil() as u32 * 128).clamp(128, 16384)
    }

    /// Do not let provisional page heights become a reading anchor. Scrolling
    /// goes on until the first page still loading fills the viewport from its
    /// top, a position its real height cannot move; past that it waits. Only a
    /// small edge of a chapter's last page may show, so a guessed height never
    /// finishes a chapter. Explicit seeks and restored anchors remain valid
    /// starting points.
    pub(super) fn loaded_scroll_offset(
        &self,
        requested: f32,
        width: f32,
        viewport: f32,
        ready: impl Fn(usize) -> bool,
    ) -> f32 {
        let current = (self.page_position(self.anchor.page_index)
            + self.ratios[self.anchor.page_index] * self.anchor.offset() as f32)
            * width;
        let requested = requested.max(0.);
        let loading_edge = 48_f32.min(viewport.max(0.));
        if requested > current {
            for index in self.anchor.page_index..self.pages.len() {
                if !ready(index) {
                    let last = self
                        .chapter_segment(index)
                        .map_or(self.pages.len(), |segment| segment.end)
                        - 1;
                    let limit = (self.page_position(index) * width)
                        .min(self.page_position(last) * width - viewport + loading_edge)
                        .max(current);
                    return requested.min(limit);
                }
                if self.page_position(index) * width > requested + viewport {
                    break;
                }
            }
        } else if requested < current {
            for index in (0..=self.anchor.page_index).rev() {
                if !ready(index) {
                    let limit = (self.page_position(index + 1) * width).min(current);
                    return requested.max(limit);
                }
                if (self.page_position(index) + self.ratios[index]) * width < requested {
                    break;
                }
            }
        }
        requested
    }

    pub(super) fn visible_end(&self) -> usize {
        let index = self.anchor.page_index.min(self.pages.len() - 1);
        let mut end = index;
        if self.mode == ReadingMode::Webtoon && self.viewport_width > 0. {
            let mut covered =
                self.ratios[index] * self.viewport_width * (1. - self.anchor.offset() as f32);
            while end + 1 < self.pages.len() && covered < self.viewport_height {
                end += 1;
                covered +=
                    self.ratios[end] * self.viewport_width + self.gap_after(end.saturating_sub(1));
            }
        }
        end
    }
    fn visible_span(&self, index: usize) -> (f64, f64) {
        self.span_with_ratio(index, self.ratios[index])
    }
    fn span_with_ratio(&self, index: usize, actual_ratio: f32) -> (f64, f64) {
        if self.mode != ReadingMode::Webtoon {
            return if index == self.anchor.page_index && self.is_split(index) {
                let half = if self.anchor.offset() >= 0.5 { 0.5 } else { 0. };
                (half, half + 0.5)
            } else {
                // Adjacent pages can be visible during a gallery drag. A
                // loaded preview must cover its entire page, not a top strip.
                (0., 1.)
            };
        }
        let page_start = f64::from(self.page_position(index));
        let anchor = self.anchor.page_index.min(self.pages.len() - 1);
        let correction = if index < anchor {
            f64::from(actual_ratio - self.ratios[index])
        } else {
            0.
        };
        let viewport_start = f64::from(self.page_position(anchor))
            + correction
            + f64::from(if index == anchor {
                actual_ratio
            } else {
                self.ratios[anchor]
            }) * self.anchor.offset();
        let viewport_end =
            viewport_start + f64::from(self.viewport_height / self.viewport_width.max(1.));
        let ratio = f64::from(actual_ratio);
        (
            ((viewport_start - page_start) / ratio).clamp(0., 1.),
            ((viewport_end - page_start) / ratio).clamp(0., 1.),
        )
    }
    pub(super) fn window_request(
        &self,
        index: usize,
        dimensions: reader_engine::PageDimensions,
    ) -> Option<(u32, (f64, f64), usize)> {
        if index >= self.pages.len()
            || self.ratios.len() != self.pages.len()
            || dimensions.width == 0
            || dimensions.height == 0
        {
            return None;
        }
        let ratio = dimensions.height as f32 / dimensions.width as f32;
        let anchor = self.anchor.page_index.min(self.pages.len() - 1);
        let mut end = anchor;
        if self.mode == ReadingMode::Webtoon {
            let ratio_at = |i| if i == index { ratio } else { self.ratios[i] };
            let mut covered =
                ratio_at(anchor) * self.viewport_width * (1. - self.anchor.offset() as f32);
            while end + 1 < self.pages.len() && covered < self.viewport_height {
                end += 1;
                covered +=
                    ratio_at(end) * self.viewport_width + self.gap_after(end.saturating_sub(1));
            }
        }
        let handoff = self.handoff_budgets(Some((index, dimensions)));
        let budget = if let Some(budget) = handoff.as_ref().and_then(|b| b.get(&index)) {
            *budget
        } else if self.reverse_target() == Some(index) {
            // Visible geometry is not yet trustworthy. Its completion explicitly
            // restarts scheduling; do not decode an ordinary full-size neighbor.
            return None;
        } else {
            (READER_MODEL_BYTES / (end - anchor + 1)).min(reader_engine::DISPLAY_WINDOW_BYTES)
        };
        let width = if self.mode == ReadingMode::Webtoon {
            self.target_width
        } else {
            self.paged_detail_width_with_budget(index, dimensions, budget)
        };
        let span = self.navigation_span(index, dimensions).unwrap_or_else(|| {
            self.demand_window_span(index, dimensions, self.span_with_ratio(index, ratio))
        });
        Some((width, span, budget))
    }
    pub(super) fn reverse_target(&self) -> Option<usize> {
        // Explicit chapter entry works in every mode and in both directions.
        // It shares the same old-visible-first bounded handoff as scroll demand.
        if let Some(index) = self.navigation_pixel_target() {
            return Some(index);
        }
        if self.mode != ReadingMode::Webtoon {
            return None;
        }
        if let Some(index) = self.window_demand_target() {
            return Some(index);
        }
        let identity = self.reverse_demand.as_ref()?;
        (0..self.anchor.page_index).find(|index| self.row_page_id(*index) == *identity)
    }

    /// Reserve a bounded previous tail only after accounting for every visible
    /// row at the existing physical detail. The caller may supply newly probed
    /// geometry before it has been published to the UI model.
    pub(super) fn handoff_budgets(
        &self,
        probed: Option<(usize, reader_engine::PageDimensions)>,
    ) -> Option<BTreeMap<usize, usize>> {
        let target = self.reverse_target()?;
        let mut floors = BTreeMap::new();
        let mut required = 0usize;
        for index in self.anchor.page_index..=self.visible_end() {
            if self.failed.contains(&index) && !self.retained.contains(&index) {
                floors.insert(index, 0);
                continue;
            }
            let dimensions = probed
                .filter(|(i, _)| *i == index)
                .map(|(_, d)| d)
                .or_else(|| {
                    self.presentations
                        .get(&index)
                        .map(|presentation| presentation.effective)
                })
                .or_else(|| {
                    self.failed
                        .contains(&index)
                        .then(|| self.native_dimensions.get(&index).copied())
                        .flatten()
                })?;
            let width = if self.mode == ReadingMode::Webtoon {
                self.target_width.min(dimensions.width).max(1)
            } else {
                self.decoded_windows
                    .get(&index)
                    .map(|plan| plan.width)
                    .unwrap_or_else(|| self.paged_detail_width(index, dimensions))
                    .min(dimensions.width)
                    .max(1)
            };
            let height = (u64::from(dimensions.height) * u64::from(width)
                / u64::from(dimensions.width))
            .max(1) as u32;
            let (mut start, mut end) =
                self.span_with_ratio(index, dimensions.height as f32 / dimensions.width as f32);
            if let Some(span) = self.navigation_span(index, dimensions) {
                start = start.min(span.0);
                end = end.max(span.1);
            }
            // Match display::visible_rows exactly, including its one-row floor.
            let first = ((start * f64::from(height)).floor() as u32).min(height - 1);
            let last = ((end * f64::from(height)).ceil() as u32)
                .max(first + 1)
                .min(height);
            let mut bytes = ((last - first) as usize).checked_mul(width as usize * 4)?;
            if self.failed.contains(&index) {
                // A terminal replacement failure pins its surviving pixels.
                // Reclaiming that overscan is no longer runnable work; reserve
                // the previous tail from the bytes that can actually be freed.
                bytes = bytes.max(self.decoded_bytes.get(&index).copied().unwrap_or(0));
            }
            required = required.saturating_add(bytes);
            floors.insert(index, bytes);
        }
        let reserve = READER_MODEL_BYTES
            .saturating_sub(required)
            .min(READER_MODEL_BYTES / 2);
        let extra = READER_MODEL_BYTES
            .saturating_sub(required)
            .saturating_sub(reserve)
            / floors.len();
        for bytes in floors.values_mut() {
            *bytes += extra;
        }
        let mut used_destination = 0usize;
        for index in self.navigation_pixel_targets() {
            if index != target && !floors.contains_key(&index) {
                let bytes = self
                    .decoded_bytes
                    .get(&index)
                    .copied()
                    .unwrap_or(0)
                    .min(reserve.saturating_sub(used_destination));
                used_destination = used_destination.saturating_add(bytes);
                floors.insert(index, bytes);
            }
        }
        let target_floor = floors.get(&target).copied().unwrap_or(0);
        floors.insert(
            target,
            target_floor.saturating_add(reserve.saturating_sub(used_destination)),
        );
        Some(floors)
    }

    fn budget_for(&self, index: usize) -> usize {
        self.handoff_budgets(None)
            .and_then(|b| b.get(&index).copied())
            .unwrap_or_else(|| self.window_budget())
    }

    pub(super) fn handoff_waits_for_visible(&self, target: usize) -> bool {
        if self.reverse_target() != Some(target) {
            return false;
        }
        let Some(budgets) = self.handoff_budgets(None) else {
            if (self.anchor.page_index..=self.visible_end()).contains(&target) {
                // This target is itself an unresolved visible page. Permit its
                // worker probe; the post-probe phase guard will then schedule
                // any other visible shrink before target decoding/publication.
                return (self.anchor.page_index..=self.visible_end())
                    .filter(|i| *i != target)
                    .any(|i| {
                        !self.failed.contains(&i)
                            && (!self.has_visible_pixels(i) || !self.presentations.contains_key(&i))
                    });
            }
            return true;
        };
        // Even a zero-byte tail is runnable: probing its actual output width
        // lets ordinary display admission produce an honest terminal limit
        // error. Deferring it forever would recreate the boundary deadlock.
        (self.anchor.page_index..=self.visible_end()).any(|index| {
            if index == target {
                return false;
            }
            (!self.failed.contains(&index) && !self.has_visible_pixels(index))
                || self.decoded_bytes.get(&index).copied().unwrap_or(0) > budgets[&index]
        })
    }

    pub(super) fn observe_reverse_scroll(
        &mut self,
        attempted: f32,
        width: f32,
        ready: impl Fn(usize) -> bool,
    ) {
        let current = (self.page_position(self.anchor.page_index)
            + self.ratios[self.anchor.page_index] * self.anchor.offset() as f32)
            * width;
        if attempted > current + 0.5 {
            self.reverse_demand = None;
        } else if attempted < self.page_position(self.anchor.page_index) * width
            && let Some(target) = (0..self.anchor.page_index)
                .rev()
                .find(|i| !ready(*i) && (self.page_position(*i + 1) * width) > attempted)
        {
            let identity = self.row_page_id(target);
            if self.reverse_demand.as_ref() != Some(&identity) {
                self.reverse_demand = Some(identity);
                // A changed allocation is a new admission opportunity.
                self.budget_blocked.remove(&target);
            }
        }
    }

    /// Revalidate queued/decoded work against the live viewport and allocation.
    /// A demand may appear while a speculative decode is already running.
    pub(super) fn accepts_window(
        &self,
        index: usize,
        dimensions: reader_engine::PageDimensions,
        plan: reader_engine::DisplayWindowPlan,
    ) -> bool {
        let Some((_, (start, end), budget)) = self.window_request(index, dimensions) else {
            return false;
        };
        !self.defers_prefetch(index) && plan.covers(start, end) && plan.byte_len() <= budget
    }

    pub(super) fn has_visible_pixels(&self, index: usize) -> bool {
        self.retained.contains(&index)
            && self.decoded_windows.get(&index).is_some_and(|plan| {
                let (start, end) = self.visible_span(index);
                plan.covers(start, end)
            })
    }
    /// Preserve the same source-column detail as Webtoon before the renderer
    /// fits a paged image. A second CPU fit-downsample loses thin strokes and
    /// makes the renderer interpolate an already reduced image again.
    fn paged_detail_width(&self, index: usize, dimensions: reader_engine::PageDimensions) -> u32 {
        self.paged_detail_width_with_budget(index, dimensions, self.window_budget())
    }
    fn paged_detail_width_with_budget(
        &self,
        index: usize,
        dimensions: reader_engine::PageDimensions,
        budget: usize,
    ) -> u32 {
        let (start, end) = self.navigation_span(index, dimensions).unwrap_or_else(|| {
            self.span_with_ratio(index, dimensions.height as f32 / dimensions.width as f32)
        });
        let source = self
            .presentations
            .get(&index)
            .map(|presentation| presentation.source)
            .unwrap_or(dimensions);
        let source_bytes = u64::from(source.width) * u64::from(source.height) * 4;
        let copy_budget = (reader_engine::current_limits()
            .max_decoded_bytes
            .saturating_sub(source_bytes)
            / 2) as usize;
        let budget = budget.min(copy_budget);
        let mut low = 1;
        let mut high = self.target_width.min(dimensions.width).max(1);
        while low < high {
            let candidate = low + (high - low).div_ceil(2);
            if reader_engine::plan_display_window(dimensions, candidate, start, end, budget).is_ok()
            {
                low = candidate;
            } else {
                high = candidate - 1;
            }
        }
        low
    }
    pub(super) fn quality_width(&self, index: usize) -> u32 {
        if self.mode == ReadingMode::Webtoon {
            return self.target_width;
        }
        self.native_dimensions
            .get(&index)
            .map(|dimensions| {
                self.paged_detail_width_with_budget(index, *dimensions, self.budget_for(index))
            })
            .unwrap_or(self.target_width)
    }
    pub(super) fn window_budget(&self) -> usize {
        let visible = self.visible_end() + 1 - self.anchor.page_index.min(self.pages.len() - 1);
        (READER_MODEL_BYTES / visible).min(reader_engine::DISPLAY_WINDOW_BYTES)
    }
    pub(super) fn needs_window(&self, index: usize) -> bool {
        self.decoded_windows.get(&index).is_some_and(|plan| {
            let (start, end) = self
                .native_dimensions
                .get(&index)
                .and_then(|dimensions| self.window_request(index, *dimensions).map(|r| r.1))
                .unwrap_or_else(|| self.visible_span(index));
            !plan.covers_with_margin(start, end) || plan.byte_len() > self.budget_for(index)
        })
    }

    // The worker retains one decoded original. Decoding an offscreen page
    // before a long visible page's final window would evict that original and
    // make its next scroll window decompress the entire source again.
    pub(super) fn defers_prefetch(&self, target: usize) -> bool {
        if self.pages.is_empty() {
            return false;
        }
        if self.reverse_target() == Some(target) {
            return self.handoff_waits_for_visible(target);
        }
        let visible = self.anchor.page_index.min(self.pages.len() - 1)..=self.visible_end();
        !visible.contains(&target)
            && visible.into_iter().any(|index| {
                self.retained.contains(&index)
                    && self
                        .decoded_windows
                        .get(&index)
                        .is_some_and(|plan| plan.first_row + plan.rows < plan.full_height)
            })
    }
    pub(super) fn start_image(&mut self, index: usize) -> bool {
        if !self.desired.contains(&index) || self.defers_prefetch(index) {
            self.requested.remove(&index);
            false
        } else {
            true
        }
    }

    pub(super) fn retained_bytes_without(&self, index: usize) -> usize {
        self.decoded_bytes
            .iter()
            .filter(|(page, _)| **page != index)
            .map(|(_, bytes)| *bytes)
            .sum()
    }

    pub(super) fn retry_index(&self, identity: &str, due: std::time::Instant) -> Option<usize> {
        (self.image_retry_due.get(identity) == Some(&due))
            .then(|| (0..self.pages.len()).find(|i| self.row_page_id(*i) == identity))
            .flatten()
    }

    pub(super) fn prune_retry_deadlines(&mut self) {
        let live = self
            .image_retry_due
            .keys()
            .filter(|id| (0..self.pages.len()).any(|i| self.row_page_id(i) == **id))
            .cloned()
            .collect::<BTreeSet<_>>();
        self.image_retry_due.retain(|id, _| live.contains(id));
    }

    pub(super) fn page_id(&self, index: usize) -> String {
        match &self.pages[index] {
            #[cfg(test)]
            PageInput::Local { id, .. } => id.clone(),
            PageInput::Verified(resource) => resource.id.clone(),
            PageInput::Remote(p) => p.id.clone(),
        }
    }
}

pub(super) fn task_window_request(
    reader: &Reader,
    generation: u64,
    task: &ImageTask,
    dimensions: reader_engine::PageDimensions,
) -> Result<(u32, (f64, f64), usize)> {
    if generation != task.generation {
        return Err(text::tr("Operation cancelled"));
    }
    if reader.defers_prefetch(task.index) {
        return Err(text::tr("Operation cancelled"));
    }
    reader
        .window_request(task.index, dimensions)
        .ok_or_else(|| text::tr("Operation cancelled"))
}

pub(super) fn record_task_presentation(
    reader: &mut Reader,
    generation: u64,
    task: &ImageTask,
    identity: (&ChapterId, &str),
    options: reader_engine::DisplayOptions,
    presentation: reader_engine::PagePresentation,
) -> Result<()> {
    if generation != task.generation
        || reader.pages.get(task.index).is_none()
        || reader.owner(task.index) != identity.0
        || reader.page_id(task.index) != identity.1
        || reader.display_options != options
    {
        return Err(text::tr("Operation cancelled"));
    }
    reader.presentations.insert(task.index, presentation);
    Ok(())
}
