//! Encoded pages held in memory, including those fetched ahead.
use super::*;

/// Encoded chapter bytes are lossless, generation-scoped and memory-only.
/// Re-windowing a long page must not repeat a potentially slow source request.
#[derive(Default)]
pub(super) struct EncodedPages {
    pub(super) generation: u64,
    pub(super) pages: BTreeMap<usize, PageImage>,
    pub(super) order: std::collections::VecDeque<usize>,
    pub(super) bytes: usize,
    contexts: BTreeMap<usize, String>,
    /// What idle fetch-ahead learned about a page it fetched before any task
    /// asked: the deferred disk-cache write and whether the bytes came from
    /// the disk cache. The page's own task takes it, as if it had fetched.
    pub(super) ahead: BTreeMap<usize, FetchedAhead>,
    /// Pages whose idle fetch failed: only a task fetches them (and reports).
    pub(super) skipped: BTreeSet<usize>,
}

pub(super) struct FetchedAhead {
    pub(super) pending: Option<crate::chapter_cache::PendingWrite>,
    pub(super) reused: bool,
}

impl EncodedPages {
    pub(super) fn holds(&self, generation: u64, index: usize) -> bool {
        self.generation == generation && self.pages.contains_key(&index)
    }
    pub(super) fn skipped(&self, generation: u64, index: usize) -> bool {
        self.generation == generation && self.skipped.contains(&index)
    }
    pub(super) fn skip(&mut self, generation: u64, index: usize) {
        if self.generation == generation {
            self.skipped.insert(index);
        }
    }
    /// Bytes held for `indices`, for bounding what fetch-ahead keeps.
    pub(super) fn bytes_of(&self, indices: impl Iterator<Item = usize>) -> usize {
        indices
            .filter_map(|index| self.pages.get(&index))
            .map(PageImage::encoded_len)
            .sum()
    }
    pub(super) fn insert_ahead(
        &mut self,
        generation: u64,
        index: usize,
        context: &str,
        page: PageImage,
        fetched: Option<FetchedAhead>,
    ) {
        let _ = self.read_scoped(generation, index, context, || Ok(page));
        match fetched {
            Some(fetched) if self.pages.contains_key(&index) => {
                self.ahead.insert(index, fetched);
            }
            _ => {
                self.ahead.remove(&index);
            }
        }
    }
    pub(super) fn take_ahead(&mut self, generation: u64, index: usize) -> Option<FetchedAhead> {
        (self.generation == generation)
            .then(|| self.ahead.remove(&index))
            .flatten()
    }
    pub(super) fn read(
        &mut self,
        generation: u64,
        index: usize,
        fetch: impl FnOnce() -> Result<PageImage>,
    ) -> Result<PageImage> {
        self.read_scoped(generation, index, "", fetch)
    }
    pub(super) fn discard(&mut self, generation: u64, index: usize) {
        if self.generation != generation {
            return;
        }
        self.ahead.remove(&index);
        if let Some(page) = self.pages.remove(&index) {
            self.bytes = self.bytes.saturating_sub(page.encoded_len());
        }
        self.order.retain(|i| *i != index);
        self.contexts.remove(&index);
    }
    pub(super) fn read_scoped(
        &mut self,
        generation: u64,
        index: usize,
        context: &str,
        fetch: impl FnOnce() -> Result<PageImage>,
    ) -> Result<PageImage> {
        if self.generation != generation {
            self.pages.clear();
            self.order.clear();
            self.bytes = 0;
            self.generation = generation;
            self.contexts.clear();
            self.ahead.clear();
            self.skipped.clear();
        }
        if self.contexts.get(&index).is_some_and(|old| old != context) {
            self.ahead.remove(&index);
            if let Some(old) = self.pages.remove(&index) {
                self.bytes -= old.encoded_len();
            }
            self.order.retain(|i| *i != index);
            self.contexts.remove(&index);
        }
        if let Some(page) = self.pages.get(&index) {
            self.order.retain(|i| *i != index);
            self.order.push_back(index);
            return Ok(page.clone());
        }
        let page = fetch()?;
        let len = page.encoded_len();
        while self.bytes + len > 32 * 1024 * 1024 {
            let Some(old) = self.order.pop_front() else {
                break;
            };
            if let Some(old) = self.pages.remove(&old) {
                self.bytes -= old.encoded_len();
            }
            self.contexts.remove(&old);
        }
        if len <= 32 * 1024 * 1024 {
            self.bytes += len;
            self.pages.insert(index, page.clone());
            self.order.push_back(index);
            self.contexts.insert(index, context.into());
        }
        Ok(page)
    }
}
