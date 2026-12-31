//! Preferences saved off the UI thread. The edit shows at once; storage
//! follows on the ordered domain writer. Edits to one document coalesce: a
//! burst of slider steps becomes one save from the last stored value to the
//! newest one, which keeps the field-wise merge with remote values intact.
use crate::AppWindow;
use crate::perf::OnUi as _;
use slint::ComponentHandle;
use std::sync::{Mutex, MutexGuard};

/// A failed save: the message and the value storage still holds.
pub(crate) type Saved<T> = Result<T, (String, T)>;

struct Edit<T> {
    profile: String,
    key: String,
    previous: T,
    next: T,
    revision: u64,
}

/// The unsaved edits of one kind of document.
pub(crate) struct Saver<T>(Mutex<Vec<Edit<T>>>);

impl<T> Saver<T>
where
    T: Clone + serde::Serialize + serde::de::DeserializeOwned + Send + 'static,
{
    pub(crate) const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    fn edits(&self) -> MutexGuard<'_, Vec<Edit<T>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The active profile's value for `key` that storage does not hold yet.
    /// Anything that reads the document must prefer it.
    pub(crate) fn pending(&self, key: &str) -> Option<T> {
        let profile = reader_domain::profile::active();
        self.edits()
            .iter()
            .find(|edit| edit.key == key && edit.profile == profile)
            .map(|edit| edit.next.clone())
    }

    /// Save `next`; `done` runs on the UI thread with the stored value once no
    /// newer edit of the document waits.
    pub(crate) fn save(
        &'static self,
        ui: &AppWindow,
        key: &str,
        previous: T,
        next: T,
        done: impl FnOnce(&AppWindow, Saved<T>) + Send + 'static,
    ) {
        let profile = reader_domain::profile::active();
        if !self.put(&profile, key, previous, next) {
            return;
        }
        let key = key.to_owned();
        let saved = key.clone();
        off_ui(
            ui,
            &crate::app::DOMAIN_WRITER,
            move || {
                self.write(&profile, &key, |previous, next| {
                    crate::sync_settings::persist_preferences(&key, previous, next)
                })
            },
            move |ui, result| {
                if self.pending(&saved).is_none() {
                    done(ui, result);
                }
            },
        );
    }

    /// Whether the caller must start a write; one that runs takes the edit.
    fn put(&self, profile: &str, key: &str, previous: T, next: T) -> bool {
        let mut edits = self.edits();
        if let Some(edit) = edits
            .iter_mut()
            .find(|edit| edit.key == key && edit.profile == profile)
        {
            edit.next = next;
            edit.revision += 1;
            return false;
        }
        edits.push(Edit {
            profile: profile.to_owned(),
            key: key.to_owned(),
            previous,
            next,
            revision: 0,
        });
        true
    }

    fn write(
        &self,
        profile: &str,
        key: &str,
        store: impl Fn(&T, &T) -> Result<T, String>,
    ) -> Saved<T> {
        loop {
            let (previous, next, revision) = {
                let edits = self.edits();
                let edit = edits
                    .iter()
                    .find(|edit| edit.key == key && edit.profile == profile)
                    .expect("only its own write removes an edit");
                (edit.previous.clone(), edit.next.clone(), edit.revision)
            };
            let result = store(&previous, &next);
            let mut edits = self.edits();
            let index = edits
                .iter()
                .position(|edit| edit.key == key && edit.profile == profile)
                .expect("only its own write removes an edit");
            if edits[index].revision == revision {
                edits.remove(index);
                return result.map_err(|error| (error, previous));
            }
            // Edited meanwhile: write again. A failed step keeps its
            // `previous`, so the next write includes it.
            if result.is_ok() {
                edits[index].previous = next;
            }
        }
    }
}

/// Run `work` on `writer` as the active profile, then `done` on the UI thread
/// unless the profile changed. Without an event loop to return to (tests, and
/// startup before one exists) both run here.
pub(crate) fn off_ui<T: Send + 'static>(
    ui: &AppWindow,
    writer: &'static crate::app::Writer,
    work: impl FnOnce() -> T + Send + 'static,
    done: impl FnOnce(&AppWindow, T) + Send + 'static,
) {
    if cfg!(test) || slint::invoke_from_event_loop(|| {}).is_err() {
        done(ui, work());
        return;
    }
    let weak = ui.as_weak();
    let profile = reader_domain::profile::active();
    writer.send(Box::new(move || {
        let result = reader_domain::profile::pinned(&profile, work);
        let _ = weak.on_ui(move |ui| {
            if reader_domain::profile::active() == profile {
                done(&ui, result);
            }
        });
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_during_a_write_become_one_more_write_and_keep_a_failed_step() {
        let saver = Saver::<i32>::new();
        let active = reader_domain::profile::active();
        assert!(saver.put(&active, "key", 0, 1));
        assert!(!saver.put(&active, "key", 1, 2), "joins the waiting edit");
        assert_eq!(saver.pending("key"), Some(2));
        assert_eq!(saver.pending("other"), None);
        let writes = Mutex::new(Vec::new());
        let result = saver.write(&active, "key", |previous, next| {
            let mut writes = writes.lock().unwrap();
            writes.push((*previous, *next));
            match writes.len() {
                1 => {
                    assert!(!saver.put(&active, "key", 2, 3));
                    Ok(*next)
                }
                2 => {
                    assert!(!saver.put(&active, "key", 3, 4));
                    Err("full".into())
                }
                _ => Ok(*next),
            }
        });
        assert_eq!(result, Ok(4));
        assert_eq!(*writes.lock().unwrap(), [(0, 2), (2, 3), (2, 4)]);
        assert_eq!(saver.pending("key"), None);
        // The last write failing reports what storage still holds.
        assert!(saver.put(&active, "key", 4, 5));
        let failed = saver.write(&active, "key", |_, _| Err("full".into()));
        assert_eq!(failed, Err(("full".into(), 4)));
        assert_eq!(saver.pending("key"), None);
    }
}
