//! Reader-owned identities and metadata. Backups deliberately have no path,
//! executable, session, cookie, or credential fields.
mod library_status;
pub mod profile;
pub use library_status::{PublicationStatus, ReadingStatus, library_bucket};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

pub const SCHEMA_VERSION: u32 = 1;
/// Logical key of a profile's state; `profile::key` maps it to the active profile.
pub const STATE_KEY: &str = "reader:state";
/// Installed-addon descriptors describe packages, which are device-global, so
/// they are kept out of each profile's state key.
pub const SOURCES_KEY: &str = "reader:installed-sources:v1";
const MAX_BACKUP_BYTES: usize = 32 * 1024 * 1024;
static STORE_PATH: OnceLock<PathBuf> = OnceLock::new();
static SERIAL: Mutex<()> = Mutex::new(());
/// The selected profile's state as last read or committed. Every writer of the
/// state rows holds `SERIAL` and refreshes or clears this, so reads between
/// edits skip decompressing, parsing and validating the whole library. A read
/// during a commit gets the state before it, without waiting for the disk.
static SHARED: Mutex<Option<(String, Arc<ReaderState>)>> = Mutex::new(None);

/// Persistence runs under the domain serial lock. Hooks must not call DomainStore.
/// The hook commits the validated snapshot and its sync records in one batch.
/// The first argument is the profile whose state is being updated; only the
/// active profile is ever edited by the user, inactive ones receive projections.
pub type PersistenceHook =
    dyn Fn(&str, &ReaderState, &mut ReaderState, UpdateKind) -> Result<()> + Send + Sync;
static PERSISTENCE: Mutex<Option<Arc<PersistenceHook>>> = Mutex::new(None);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateKind {
    Local,
    Checkpoint,
    ManualProgress,
    Projection,
    Seed,
}

pub fn install_persistence_hook(hook: Arc<PersistenceHook>) {
    *PERSISTENCE.lock().unwrap_or_else(|e| e.into_inner()) = Some(hook);
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(String),
    #[error(transparent)]
    Storage(#[from] nova_storage::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeriesId {
    pub source_id: String,
    pub local_id: String,
}
impl SeriesId {
    pub fn new(source_id: impl Into<String>, local_id: impl Into<String>) -> Self {
        Self {
            source_id: source_id.into(),
            local_id: local_id.into(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChapterId {
    pub series: SeriesId,
    pub local_id: String,
}
impl ChapterId {
    pub fn new(series: SeriesId, local_id: impl Into<String>) -> Self {
        Self {
            series,
            local_id: local_id.into(),
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReadingMode {
    #[default]
    Webtoon,
    LeftToRight,
    RightToLeft,
    Vertical,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReaderPreferences {
    pub mode: ReadingMode,
    pub fit_width: bool,
    pub gap_pixels: u16,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceDescriptor {
    pub id: String,
    pub addon_id: String,
    pub name: String,
    pub language: String,
    pub version: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Series {
    #[serde(default, skip_serializing_if = "PublicationStatus::is_unknown")]
    pub publication_status: PublicationStatus,
    pub id: SeriesId,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    pub cover_url: Option<String>,
    pub canonical_url: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chapter {
    pub id: ChapterId,
    pub title: String,
    pub label: String,
    pub number: Option<String>,
    pub volume: Option<String>,
    pub source_order: i64,
    pub language: Option<String>,
    pub scanlator: Option<String>,
    pub uploaded_at: Option<i64>,
}
/// Offset is a normalized fixed point fraction in [0, 1_000_000]. It survives
/// rescaling and tile changes without floating point serialization drift.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResumeAnchor {
    pub page_id: String,
    pub page_index: usize,
    pub offset_millionths: u32,
}
/// Distinguishable from any real source page identity while remaining a
/// valid non-empty wire value.
const CLEARED_PAGE_ID: &str = "\u{2063}reader-cleared";
impl ResumeAnchor {
    pub fn new(page_id: impl Into<String>, page_index: usize, offset: f64) -> Result<Self> {
        if !offset.is_finite() || !(0.0..=1.0).contains(&offset) {
            return Err(Error::Invalid("invalid page offset".into()));
        }
        Ok(Self {
            page_id: page_id.into(),
            page_index,
            offset_millionths: (offset * 1_000_000.0).round() as u32,
        })
    }
    pub fn offset(&self) -> f64 {
        f64::from(self.offset_millionths) / 1_000_000.0
    }
    /// An explicit "no saved position" marker. Completed and explicitly cleared
    /// chapters use it so they are not pinned to page one in progress labels or
    // resume, without adding a wire field older peers would reject.
    pub fn cleared() -> Self {
        Self {
            page_id: CLEARED_PAGE_ID.into(),
            page_index: 0,
            offset_millionths: 0,
        }
    }
    pub fn is_cleared(&self) -> bool {
        self.page_id == CLEARED_PAGE_ID
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadingProgress {
    pub chapter: ChapterId,
    pub anchor: ResumeAnchor,
    pub mode: ReadingMode,
    pub last_read_at: i64,
    pub completed: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibraryEntry {
    #[serde(default, skip_serializing_if = "ReadingStatus::is_auto")]
    pub reading_status: ReadingStatus,
    pub series: SeriesId,
    pub categories: BTreeSet<String>,
    pub preferences: Option<ReaderPreferences>,
    pub bookmarked: bool,
    pub added_at: i64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Category {
    pub id: String,
    pub name: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bookmark {
    pub chapter: ChapterId,
    pub anchor: ResumeAnchor,
    pub note: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryEntry {
    pub chapter: ChapterId,
    pub read_at: i64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReaderState {
    pub schema_version: u32,
    #[serde(default)]
    pub sources: Vec<SourceDescriptor>,
    #[serde(default)]
    pub series: Vec<Series>,
    #[serde(default)]
    pub chapters: Vec<Chapter>,
    #[serde(default)]
    pub library: Vec<LibraryEntry>,
    #[serde(default)]
    pub categories: Vec<Category>,
    #[serde(default)]
    pub progress: Vec<ReadingProgress>,
    #[serde(default)]
    pub history: Vec<HistoryEntry>,
    #[serde(default)]
    pub bookmarks: Vec<Bookmark>,
    #[serde(default)]
    pub preferences: ReaderPreferences,
}
impl Default for ReaderState {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            sources: vec![],
            series: vec![],
            chapters: vec![],
            library: vec![],
            categories: vec![],
            progress: vec![],
            history: vec![],
            bookmarks: vec![],
            preferences: ReaderPreferences::default(),
        }
    }
}
fn nonempty(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 8192 && !value.contains('\0')
}
fn valid_series(id: &SeriesId) -> bool {
    nonempty(&id.source_id) && nonempty(&id.local_id)
}
fn valid_chapter(id: &ChapterId) -> bool {
    valid_series(&id.series) && nonempty(&id.local_id)
}
fn decimal(value: &str) -> bool {
    let value = value.strip_prefix('-').unwrap_or(value);
    let mut parts = value.split('.');
    let first = parts.next().unwrap_or("");
    !first.is_empty()
        && first.bytes().all(|b| b.is_ascii_digit())
        && parts
            .next()
            .is_none_or(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        && parts.next().is_none()
}
fn unique<T: Ord>(items: impl Iterator<Item = T>) -> bool {
    let mut seen = BTreeSet::new();
    items.into_iter().all(|x| seen.insert(x))
}
impl ReaderState {
    /// Validate and enforce the same size bound for local and remote commits.
    pub fn storage_json(&self) -> Result<String> {
        self.validate()?;
        let json = serde_json::to_string(self)?;
        if json.len() > MAX_BACKUP_BYTES {
            return Err(Error::Invalid("metadata exceeds limit".into()));
        }
        Ok(json)
    }
    pub fn validate(&self) -> Result<()> {
        let invalid = || Error::Invalid("invalid or duplicate metadata record".into());
        if self.schema_version != SCHEMA_VERSION {
            return Err(Error::Invalid("unsupported metadata schema".into()));
        }
        if !unique(self.series.iter().map(|s| &s.id))
            || !unique(self.chapters.iter().map(|c| &c.id))
            || !unique(self.library.iter().map(|l| &l.series))
            || !unique(self.progress.iter().map(|p| &p.chapter))
            || !unique(self.categories.iter().map(|c| &c.id))
            || !unique(self.sources.iter().map(|s| &s.id))
        {
            return Err(invalid());
        }
        if self
            .series
            .iter()
            .any(|s| !valid_series(&s.id) || !nonempty(&s.title))
            || self.chapters.iter().any(|c| {
                !valid_chapter(&c.id)
                    || c.number.as_deref().is_some_and(|v| !decimal(v))
                    || c.volume.as_deref().is_some_and(|v| !decimal(v))
            })
        {
            return Err(invalid());
        }
        if self.library.iter().any(|l| {
            !valid_series(&l.series)
                || l.categories
                    .iter()
                    .any(|id| !self.categories.iter().any(|c| &c.id == id))
        }) || self
            .categories
            .iter()
            .any(|c| !nonempty(&c.id) || !nonempty(&c.name))
            || self
                .sources
                .iter()
                .any(|s| !nonempty(&s.id) || !nonempty(&s.addon_id))
        {
            return Err(invalid());
        }
        if self.progress.iter().any(|p| {
            !valid_chapter(&p.chapter)
                || !nonempty(&p.anchor.page_id)
                || p.anchor.offset_millionths > 1_000_000
        }) || self.bookmarks.iter().any(|b| {
            !valid_chapter(&b.chapter)
                || !nonempty(&b.anchor.page_id)
                || b.anchor.offset_millionths > 1_000_000
        }) || self.history.iter().any(|h| !valid_chapter(&h.chapter))
        {
            return Err(invalid());
        }
        let series: BTreeSet<_> = self.series.iter().map(|s| &s.id).collect();
        let chapters: BTreeSet<_> = self.chapters.iter().map(|c| &c.id).collect();
        if self.chapters.iter().any(|c| !series.contains(&c.id.series))
            || self.library.iter().any(|l| !series.contains(&l.series))
            || self.progress.iter().any(|p| !chapters.contains(&p.chapter))
            || self
                .bookmarks
                .iter()
                .any(|b| !chapters.contains(&b.chapter))
            || self.history.iter().any(|h| !chapters.contains(&h.chapter))
        {
            return Err(Error::Invalid("dangling metadata reference".into()));
        }
        Ok(())
    }
    pub fn set_progress(&mut self, progress: ReadingProgress) {
        self.progress.retain(|p| p.chapter != progress.chapter);
        self.history.retain(|h| h.chapter != progress.chapter);
        self.history.push(HistoryEntry {
            chapter: progress.chapter.clone(),
            read_at: progress.last_read_at,
        });
        self.progress.push(progress);
    }
}
/// A stored document from before explicit versioning (`decode` migrates it).
fn legacy_schema(raw: &str) -> bool {
    #[derive(Deserialize)]
    struct Version {
        schema_version: Option<u64>,
    }
    serde_json::from_str::<Version>(raw).map_or(true, |v| v.schema_version == Some(0))
}
fn decode(bytes: &[u8]) -> Result<ReaderState> {
    if bytes.len() > MAX_BACKUP_BYTES {
        return Err(Error::Invalid("metadata exceeds limit".into()));
    }
    // Schema zero used the identical shape before explicit versioning. Migration
    // is prepared and validated fully before the single durable replacement.
    let mut value: serde_json::Value = serde_json::from_slice(bytes)?;
    if value.get("schema_version").and_then(|v| v.as_u64()) == Some(0) {
        value["schema_version"] = SCHEMA_VERSION.into();
    }
    let state: ReaderState = serde_json::from_value(value)?;
    state.validate()?;
    Ok(state)
}
/// Proof that the domain serial lock is held ([`DomainStore::exclusive`]).
pub struct Exclusive(());
impl Exclusive {
    /// A profile's state, active or not.
    pub fn read(&self, profile: &str) -> Result<ReaderState> {
        if !profile::valid_id(profile) {
            return Err(Error::Invalid("invalid profile id".into()));
        }
        DomainStore::read(profile)
    }
}
/// Decode and validate a metadata backup (`backup_json`), migrating schema
/// zero. Installed-addon descriptors in it are not this device's.
pub fn parse_backup(bytes: &[u8]) -> Result<ReaderState> {
    decode(bytes)
}
#[derive(Clone, Debug)]
pub struct DomainStore {
    _path: PathBuf,
}
impl DomainStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        std::fs::create_dir_all(path.as_ref())?;
        let path = std::fs::canonicalize(path)?;
        if STORE_PATH.get().is_some_and(|p| p != &path) {
            return Err(Error::Invalid(
                "nova-storage supports one application directory per process".into(),
            ));
        }
        nova_storage::init_at(&path);
        let _ = STORE_PATH.set(path.clone());
        // Personal keys become profile-scoped before anything reads them. The
        // legacy layout moves into the default profile in one transaction.
        profile::enable(&profile::stored_selection().unwrap_or_default());
        profile::migrate_legacy()?;
        let active = profile::active();
        Self::forget();
        // Every launch rewrote the whole state (serialize, compress, commit)
        // before the first frame. Storage reads either layout, so only a
        // missing row, a schema-0 document or the not-yet-split sources need
        // the rewrite; otherwise the decoded state is kept for the first read.
        let raw = nova_storage::try_get_str(&profile::key_in(&active, STATE_KEY))?;
        let sources = nova_storage::try_get_str(SOURCES_KEY)?;
        let migrate = sources.is_none() || raw.as_deref().is_none_or(legacy_schema);
        let mut state = raw
            .map(|s| decode(s.as_bytes()))
            .transpose()?
            .unwrap_or_default();
        if let Some(raw) = sources {
            state.sources = serde_json::from_str(&raw)?;
        }
        if migrate {
            Self::write_direct(&active, &state)?;
        }
        Self::remember(&active, &Arc::new(state));
        Ok(Self { _path: path })
    }
    fn read(profile: &str) -> Result<ReaderState> {
        let mut state = nova_storage::try_get_str(&profile::key_in(profile, STATE_KEY))?
            .map(|s| decode(s.as_bytes()))
            .transpose()?
            .unwrap_or_default();
        if let Some(raw) = nova_storage::try_get_str(SOURCES_KEY)? {
            state.sources = serde_json::from_str(&raw)?;
        }
        Ok(state)
    }
    /// The KV rows that persist `state` for `profile`: its personal state plus the
    /// device-global addon descriptors. Hooks write these in their own batch.
    pub fn storage_entries(
        profile: &str,
        state: &ReaderState,
    ) -> Result<Vec<(String, Option<String>)>> {
        let mut personal = state.clone();
        let sources = std::mem::take(&mut personal.sources);
        let key = profile::key_in(profile, STATE_KEY);
        // One compressed row per top-level field (series, chapters, progress,
        // history, ...), so a reading checkpoint rewrites only what changed
        // instead of the whole library. The logical JSON is unchanged, and
        // Reader builds that already shipped read and keep this layout.
        nova_storage::register_collection(&key, nova_storage::CollectionKind::Object);
        Ok(vec![
            (key, Some(personal.storage_json()?)),
            (SOURCES_KEY.into(), Some(serde_json::to_string(&sources)?)),
        ])
    }
    fn write_direct(profile: &str, state: &ReaderState) -> Result<()> {
        nova_storage::try_write_batch(&Self::storage_entries(profile, state)?)?;
        Ok(())
    }
    /// An owned copy to edit or keep; [`Self::shared`] avoids the copy.
    pub fn snapshot(&self) -> Result<ReaderState> {
        self.shared().map(|state| (*state).clone())
    }
    /// The active profile's state. Unchanged state is handed out again, so this
    /// is cheap enough for the UI thread and for polling.
    pub fn shared(&self) -> Result<Arc<ReaderState>> {
        let profile = profile::active();
        if let Some(state) = Self::remembered(&profile) {
            return Ok(state);
        }
        let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        Self::shared_locked(&profile)
    }
    fn shared_locked(profile: &str) -> Result<Arc<ReaderState>> {
        if let Some(state) = Self::remembered(profile) {
            return Ok(state);
        }
        let state = Arc::new(Self::read(profile)?);
        Self::remember(profile, &state);
        Ok(state)
    }
    fn remembered(profile: &str) -> Option<Arc<ReaderState>> {
        SHARED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .filter(|(owner, _)| owner == profile)
            .map(|(_, state)| state.clone())
    }
    /// Callers hold `SERIAL`. Only the selected profile is kept: a projection
    /// into an inactive one must not push out what the screen shows.
    fn remember(profile: &str, state: &Arc<ReaderState>) {
        if profile == profile::selected() {
            *SHARED.lock().unwrap_or_else(|e| e.into_inner()) =
                Some((profile.to_owned(), state.clone()));
        }
    }
    fn forget() {
        *SHARED.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    /// A profile's state while it is not the active one (sync projection, cleanup).
    pub fn snapshot_profile(&self, profile: &str) -> Result<ReaderState> {
        let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        Self::read(profile)
    }
    /// Select the profile whose state later reads and updates use. The serial lock
    /// makes the swap atomic with respect to every in-flight update.
    pub fn set_profile(&self, id: &str) -> Result<()> {
        let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        profile::set_active(id)
    }
    pub fn active_profile(&self) -> String {
        profile::active()
    }
    pub fn update(&self, update: impl FnOnce(&mut ReaderState) -> Result<()>) -> Result<()> {
        self.update_with_kind(UpdateKind::Local, update)
    }
    pub fn update_checkpoint(
        &self,
        update: impl FnOnce(&mut ReaderState) -> Result<()>,
    ) -> Result<()> {
        self.update_with_kind(UpdateKind::Checkpoint, update)
    }
    pub fn update_manual_progress(
        &self,
        update: impl FnOnce(&mut ReaderState) -> Result<()>,
    ) -> Result<()> {
        self.update_with_kind(UpdateKind::ManualProgress, update)
    }
    pub fn update_with_kind(
        &self,
        kind: UpdateKind,
        update: impl FnOnce(&mut ReaderState) -> Result<()>,
    ) -> Result<()> {
        let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        Self::update_locked(&profile::active(), kind, update)
    }
    /// Update a named profile's state, active or not. Reading checkpoints and
    /// edits only ever target the active profile; this exists so that remote
    /// projections can materialize an inactive profile without selecting it.
    pub fn update_profile_with_kind(
        &self,
        profile: &str,
        kind: UpdateKind,
        update: impl FnOnce(&mut ReaderState) -> Result<()>,
    ) -> Result<()> {
        if !profile::valid_id(profile) {
            return Err(Error::Invalid("invalid profile id".into()));
        }
        let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        Self::update_locked(profile, kind, update)
    }
    fn update_locked(
        profile: &str,
        kind: UpdateKind,
        update: impl FnOnce(&mut ReaderState) -> Result<()>,
    ) -> Result<()> {
        let before = Self::shared_locked(profile)?;
        let mut state = (*before).clone();
        update(&mut state)?;
        let hook = PERSISTENCE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let written = if let Some(hook) = hook {
            // Validation and the size bound apply to hook-owned commits too.
            state
                .storage_json()
                .and_then(|_| hook(profile, &before, &mut state, kind))
        } else {
            Self::write_direct(profile, &state)
        };
        match written {
            Ok(()) => Self::remember(profile, &Arc::new(state)),
            // A failed hook may still have committed: read the rows again.
            Err(_) => Self::forget(),
        }
        written
    }
    /// Run `f` while holding the domain serial lock, for a transaction that
    /// commits through the persistence owner itself (a multi-profile import).
    /// The lock order is domain first, then the record owner. `f` must not call
    /// back into the store: use the [`Exclusive`] handle to read.
    pub fn exclusive<T>(&self, f: impl FnOnce(&Exclusive) -> Result<T>) -> Result<T> {
        let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let result = f(&Exclusive(()));
        // `f` may have replaced any profile's rows.
        Self::forget();
        result
    }
    pub fn backup_json(&self) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec_pretty(&self.snapshot()?)?)
    }
    pub fn restore_json(&self, bytes: &[u8]) -> Result<()> {
        let mut state = decode(bytes)?;
        // Restoring completion flags is an explicit user action, rather than a
        // delayed reading checkpoint that an existing manual register can mask.
        self.update_with_kind(UpdateKind::ManualProgress, |current| {
            // Installed addons belong to this device. The backup's list names
            // the packages of the device it came from, so it never replaces ours.
            state.sources = std::mem::take(&mut current.sources);
            *current = state;
            Ok(())
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backup_restore_and_atomic_failure() {
        let dir = tempfile::tempdir().unwrap();
        let store = DomainStore::open(dir.path()).unwrap();
        let chapter = ChapterId::new(SeriesId::new("fixture", "a"), "special");
        store
            .update(|s| {
                s.series.push(Series {
                    publication_status: Default::default(),
                    id: chapter.series.clone(),
                    title: "Fixture".into(),
                    description: String::new(),
                    authors: vec![],
                    genres: vec![],
                    cover_url: None,
                    canonical_url: None,
                });
                s.chapters.push(Chapter {
                    id: chapter.clone(),
                    title: "Special".into(),
                    label: "Special".into(),
                    number: None,
                    volume: None,
                    source_order: 0,
                    language: None,
                    scanlator: None,
                    uploaded_at: None,
                });
                s.set_progress(ReadingProgress {
                    chapter: chapter.clone(),
                    anchor: ResumeAnchor::new("page", 3, 0.123456).unwrap(),
                    mode: ReadingMode::RightToLeft,
                    last_read_at: 42,
                    completed: false,
                });
                Ok(())
            })
            .unwrap();
        let backup = store.backup_json().unwrap();
        store
            .update(|s| {
                *s = ReaderState::default();
                Ok(())
            })
            .unwrap();
        store.restore_json(&backup).unwrap();
        assert_eq!(
            store.snapshot().unwrap().progress[0]
                .anchor
                .offset_millionths,
            123456
        );
        assert!(store.restore_json(br#"{"schema_version":999}"#).is_err());
        assert!(
            store
                .update(|state| {
                    state.chapters.clear();
                    Ok(())
                })
                .is_err()
        );
        assert_eq!(store.backup_json().unwrap(), backup);
        let backup_path = dir.path().join("metadata-backup.json");
        std::fs::write(&backup_path, &backup).unwrap();
        let clean = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg("tests::clean_restore_child")
            .env("NOVA_READER_TEST_BACKUP", &backup_path)
            .output()
            .unwrap();
        assert!(
            clean.status.success(),
            "{}",
            String::from_utf8_lossy(&clean.stderr)
        );
        assert!(!String::from_utf8(backup).unwrap().contains("cookie"));
    }
    #[test]
    fn clean_restore_child() {
        let Some(backup) = std::env::var_os("NOVA_READER_TEST_BACKUP") else {
            return;
        };
        let directory = tempfile::tempdir().unwrap();
        let store = DomainStore::open(directory.path()).unwrap();
        assert_eq!(store.snapshot().unwrap(), ReaderState::default());
        store.restore_json(&std::fs::read(backup).unwrap()).unwrap();
        let restored = store.snapshot().unwrap();
        assert!(restored.sources.is_empty());
        assert_eq!(restored.progress[0].anchor.offset_millionths, 123456);
        assert!(!directory.path().join("downloads").exists());
        let mut legacy = serde_json::to_value(&restored).unwrap();
        legacy["schema_version"] = 0.into();
        store
            .restore_json(&serde_json::to_vec(&legacy).unwrap())
            .unwrap();
        assert_eq!(store.snapshot().unwrap(), restored);
        legacy["cookies"] = "forbidden".into();
        assert!(
            store
                .restore_json(&serde_json::to_vec(&legacy).unwrap())
                .is_err()
        );
    }
    fn descriptor(id: &str) -> SourceDescriptor {
        SourceDescriptor {
            id: id.into(),
            addon_id: id.into(),
            name: id.into(),
            language: "en".into(),
            version: "1.0.0".into(),
        }
    }
    /// Installed addons are device-global. A backup taken elsewhere names other
    /// packages, and restoring it must neither drop the installed ones nor list
    /// the ones that are not installed here.
    #[test]
    fn restoring_a_backup_keeps_the_installed_sources() {
        const CHILD: &str = "NOVA_READER_TEST_SOURCES_DIR";
        if let Some(directory) = std::env::var_os(CHILD) {
            let store = DomainStore::open(&directory).unwrap();
            store
                .update(|state| {
                    state.sources.push(descriptor("installed"));
                    Ok(())
                })
                .unwrap();
            let mut foreign = store.snapshot().unwrap();
            foreign.sources = vec![descriptor("elsewhere")];
            store
                .restore_json(&serde_json::to_vec(&foreign).unwrap())
                .unwrap();
            // The kept copy is exactly what the rows hold, and is reused.
            let shared = store.shared().unwrap();
            assert_eq!(*shared, DomainStore::read(&profile::active()).unwrap());
            assert!(Arc::ptr_eq(&shared, &store.shared().unwrap()));
            // A rejected edit changes neither.
            assert!(
                store
                    .update(|state| {
                        state.schema_version = 99;
                        Ok(())
                    })
                    .is_err()
            );
            assert_eq!(store.shared().unwrap(), shared);
            let after = store.snapshot().unwrap().sources;
            assert_eq!(
                after.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
                ["installed"]
            );
            let raw = nova_storage::try_get_str(SOURCES_KEY).unwrap().unwrap();
            assert!(!raw.contains("elsewhere"), "{raw}");
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::restoring_a_backup_keeps_the_installed_sources",
                "--nocapture",
            ])
            .env(CHILD, directory.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    #[test]
    fn identity_decimal_and_anchor_validation() {
        assert_ne!(SeriesId::new("a", "b:c"), SeriesId::new("a:b", "c"));
        assert!(decimal("12.50"));
        assert!(!decimal("1.2.3"));
        assert!(!decimal("NaN"));
        assert!(ResumeAnchor::new("page", 0, f64::NAN).is_err());
    }
}
