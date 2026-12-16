//! Which chapters are new since a title was last opened on this profile.
//!
//! A local record per series lists the chapter IDs the detail screen has shown
//! (`reader:seen-chapters:<JSON SeriesId>`). Opening a title compares its
//! chapters with that record once and keeps the answer for the visit, so a
//! chapter stays marked while the reader is on the title (reading or marking
//! it read does not clear it), and chapters that arrive with a refresh during
//! the visit join it. Everything shown is added to the record, so the next
//! visit starts clean. The first visit of a title has no record and marks
//! nothing. The record is a device-local convenience, scoped to the profile:
//! not synced and not backed up. Rows from before scoping move to the default
//! profile with the other legacy personal keys.
use reader_domain::SeriesId;
use std::collections::{BTreeSet, HashMap};
use std::sync::{LazyLock, Mutex};

const PREFIX: &str = "reader:seen-chapters:";

fn key(series: &SeriesId) -> String {
    format!(
        "{PREFIX}{}",
        serde_json::to_string(series).expect("series identities serialize")
    )
}

/// Records already read, per profile and series. A Library render asked
/// storage once per card (a database read and a JSON parse each), on the UI
/// thread, for every render. This device is the records' only writer, so the
/// memory copy stays true.
type Records = HashMap<(String, String), Option<BTreeSet<String>>>;
static RECORDS: LazyLock<Mutex<Records>> = LazyLock::new(Default::default);

fn records() -> std::sync::MutexGuard<'static, Records> {
    RECORDS.lock().unwrap_or_else(|e| e.into_inner())
}

fn load(series: &SeriesId) -> Option<BTreeSet<String>> {
    let slot = (reader_domain::profile::active(), key(series));
    if let Some(record) = records().get(&slot) {
        return record.clone();
    }
    let record: Option<BTreeSet<String>> = reader_domain::profile::kv::try_get_str(&slot.1)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok());
    records().entry(slot).or_insert(record).clone()
}

/// How many of `chapters` arrived since the title was last opened; 0 for a
/// title never opened here. Used by the library's "+N" badge.
pub fn unseen_count<'a>(series: &SeriesId, chapters: impl IntoIterator<Item = &'a str>) -> usize {
    load(series).map_or(0, |seen| {
        chapters
            .into_iter()
            .filter(|chapter| !seen.contains(*chapter))
            .count()
    })
}

/// One visit to a title's detail screen.
pub struct Visit {
    series: SeriesId,
    /// What had been seen before this visit; `None` on a title's first visit.
    before: Option<BTreeSet<String>>,
    seen: BTreeSet<String>,
}

impl Visit {
    pub fn open(series: SeriesId) -> Self {
        let before = load(&series);
        Self {
            seen: before.clone().unwrap_or_default(),
            before,
            series,
        }
    }

    pub fn series(&self) -> &SeriesId {
        &self.series
    }

    pub fn is_new(&self, chapter: &str) -> bool {
        self.before
            .as_ref()
            .is_some_and(|before| !before.contains(chapter))
    }

    /// Remember the chapters on screen for the next visit.
    pub fn record<'a>(&mut self, chapters: impl IntoIterator<Item = &'a str>) {
        let before = self.seen.len();
        self.seen.extend(chapters.into_iter().map(str::to_owned));
        if self.seen.len() == before {
            return;
        }
        let slot = (reader_domain::profile::active(), key(&self.series));
        records().insert(slot.clone(), Some(self.seen.clone()));
        // The database commit runs from the detail render with the view
        // locked; write on a worker. Sets only grow, and each write stores the
        // newest one, so writers finishing out of order lose nothing.
        static WRITER: Mutex<()> = Mutex::new(());
        crate::profiles::spawn(move || {
            let _writer = WRITER.lock().unwrap_or_else(|e| e.into_inner());
            let Some(Some(seen)) = records().get(&slot).cloned() else {
                return;
            };
            if let Ok(raw) = serde_json::to_string(&seen)
                && let Err(error) = reader_domain::profile::kv::try_set_str(&slot.1, &raw)
            {
                tracing::warn!("could not remember seen chapters: {error}");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visit(before: Option<&[&str]>) -> Visit {
        let before: Option<BTreeSet<String>> =
            before.map(|ids| ids.iter().map(|id| id.to_string()).collect());
        Visit {
            series: SeriesId::new("source", "series"),
            seen: before.clone().unwrap_or_default(),
            before,
        }
    }

    #[test]
    fn a_first_visit_marks_nothing() {
        let visit = visit(None);
        assert!(!visit.is_new("c1"));
    }

    #[test]
    fn chapters_added_since_the_last_visit_stay_new_for_the_visit() {
        let mut visit = visit(Some(&["c1", "c2"]));
        assert!(!visit.is_new("c1"));
        assert!(visit.is_new("c3"));
        // Recording what is on screen (as each refresh does) keeps the answer
        // for this visit: c3 is still new, and a chapter arriving mid-visit is too.
        visit.seen.extend(["c1", "c2", "c3"].map(str::to_owned));
        assert!(visit.is_new("c3"));
        assert!(visit.is_new("c4"));
        // The next visit starts from everything seen.
        let next = Visit {
            series: visit.series.clone(),
            before: Some(visit.seen.clone()),
            seen: visit.seen.clone(),
        };
        assert!(!next.is_new("c3"));
    }
}
