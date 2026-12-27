//! `%LOCALAPPDATA%\memoR\session\`: the tab list and the text of untitled or unsaved tabs,
//! so closing the window (or a crash) never loses what was typed.
//!
//! Layout: `session.json` holds the tab list, `buffers\<id>.txt` the text of each tab that
//! needs one (UTF-8 without BOM, LF line breaks), and `lock` is held by the one process that
//! owns the session. Nothing here touches GPUI: callers run these functions on background
//! tasks.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::hash::{Hash as _, Hasher as _};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::document::{self, Encoding, FileStamp, LineEnding};

pub const SESSION_VERSION: u32 = 2;
/// Version 1 had `bom` where version 2 has `encoding`; it is still read.
const OLDEST_VERSION: u32 = 1;
const SESSION_FILE: &str = "session.json";
const BUFFERS_DIR: &str = "buffers";
const LOCK_FILE: &str = "lock";

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SessionFile {
    pub version: u32,
    /// Index of the selected tab.
    pub active: usize,
    /// Whether the sidebar was open in Notepad mode.
    pub sidebar_open: bool,
    /// Whether it was open in Vault mode. Each mode keeps its own, because Vault mode shows
    /// the sidebar by default.
    #[serde(default = "shown")]
    pub vault_sidebar_open: bool,
    /// Whether long lines wrap, once chosen with Alt+Z. `None` until then, and in a session
    /// written before Phase 9: `config.toml` decides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soft_wrap: Option<bool>,
    /// The body text's zoom in percent. `None` in a session written before Phase 9.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoom: Option<u16>,
    /// The sidebar's width in logical pixels, shared by both modes. `None` in a session
    /// written before Phase 12.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar_width: Option<u16>,
    pub tabs: Vec<TabRecord>,
}

fn shown() -> bool {
    true
}

/// How a tab shows its text, as chosen in the bar over the text. Each tab has its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TabView {
    /// The user cannot change the text.
    pub locked: bool,
    /// The text goes across the window instead of keeping to the width that reads well.
    pub full_width: bool,
    pub mode: ViewMode,
}

/// What of a tab's text is on screen. Whatever asks goes by [`ViewMode::shows_text`] and
/// [`ViewMode::shows_preview`], so that a mode with both side by side can be added here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewMode {
    /// The text itself, to write in.
    #[default]
    Edit,
    /// The Markdown as it reads.
    Preview,
}

impl ViewMode {
    pub fn shows_text(self) -> bool {
        self == Self::Edit
    }

    pub fn shows_preview(self) -> bool {
        self == Self::Preview
    }
}

impl<'de> serde::Deserialize<'de> for ViewMode {
    /// A mode of a later version comes back as the text, as failing would lose every tab.
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        Ok(match name.as_str() {
            "preview" => Self::Preview,
            _ => Self::Edit,
        })
    }
}

impl TabView {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(from = "StoredTabRecord")]
pub struct TabRecord {
    /// Made by the UI from ASCII letters, digits and `-`; names `buffers\<id>.txt`.
    pub id: String,
    /// `None` for an untitled tab.
    pub path: Option<PathBuf>,
    /// Has changes that are not in the file on disk.
    pub dirty: bool,
    /// The tab's text is in `buffers\<id>.txt` (untitled or dirty tabs).
    pub has_buffer: bool,
    pub encoding: Encoding,
    /// The user picked `encoding`, so the file is read in it instead of being guessed again.
    pub encoding_picked: bool,
    /// Part of the file did not decode, so saving over it loses those bytes.
    pub lossy: bool,
    pub line_ending: LineEnding,
    /// Caret position as a UTF-8 byte offset.
    pub cursor: usize,
    /// The file as the tab last read or wrote it, so that unsaved text restored in the next
    /// run can still tell whether another program changed the file in between.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<FileStamp>,
    /// Left out while nothing in it was changed, and in a session written before v0.5.
    #[serde(skip_serializing_if = "TabView::is_default")]
    pub view: TabView,
}

/// A [`TabRecord`] as read from `session.json`, where version 1 has `bom` in place of
/// `encoding` and lacks the fields added since.
#[derive(serde::Deserialize)]
struct StoredTabRecord {
    id: String,
    path: Option<PathBuf>,
    dirty: bool,
    has_buffer: bool,
    #[serde(default)]
    encoding: Option<Encoding>,
    #[serde(default)]
    bom: bool,
    #[serde(default)]
    encoding_picked: bool,
    #[serde(default)]
    lossy: bool,
    line_ending: LineEnding,
    cursor: usize,
    #[serde(default)]
    disk: Option<FileStamp>,
    #[serde(default)]
    view: TabView,
}

impl From<StoredTabRecord> for TabRecord {
    fn from(stored: StoredTabRecord) -> Self {
        let encoding = stored.encoding.unwrap_or(if stored.bom {
            Encoding::Utf8Bom
        } else {
            Encoding::Utf8
        });
        Self {
            id: stored.id,
            path: stored.path,
            dirty: stored.dirty,
            has_buffer: stored.has_buffer,
            encoding,
            encoding_picked: stored.encoding_picked,
            lossy: stored.lossy,
            line_ending: stored.line_ending,
            cursor: stored.cursor,
            disk: stored.disk,
            view: stored.view,
        }
    }
}

pub enum BufferContent {
    Text(String),
    /// Keep the buffer written earlier: the tab has not been loaded in this run.
    Keep,
}

pub struct Snapshot {
    /// Increases with every snapshot the UI takes, so a stale one that arrives late is
    /// dropped instead of overwriting newer text.
    pub seq: u64,
    pub file: SessionFile,
    /// One entry for every tab whose record has `has_buffer`.
    pub buffers: Vec<(String, BufferContent)>,
}

#[derive(Debug)]
pub enum LoadError {
    Io(io::Error),
    /// `session.json` was unreadable and has been moved aside, together with its buffers.
    Corrupt(String),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::Io(error) => write!(f, "{error}"),
            LoadError::Corrupt(reason) => write!(f, "session.json is corrupt: {reason}"),
        }
    }
}

impl std::error::Error for LoadError {}

pub struct SessionStore {
    dir: PathBuf,
    /// Held for the life of the store; the OS releases the lock when the process exits.
    _lock: File,
    state: Mutex<SaveState>,
}

#[derive(Default)]
struct SaveState {
    /// The newest snapshot that started writing.
    newest_seq: Option<u64>,
    /// Hash of the text last written for each buffer, to skip rewriting unchanged tabs.
    written: HashMap<String, u64>,
}

impl SessionStore {
    /// `%LOCALAPPDATA%\memoR\session`, or `None` when `LOCALAPPDATA` is not set.
    pub fn default_dir() -> Option<PathBuf> {
        std::env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("memoR").join("session"))
    }

    /// Opens the session folder, creating it if needed. Returns `Ok(None)` when another
    /// process holds the session.
    pub fn open(dir: PathBuf) -> io::Result<Option<SessionStore>> {
        fs::create_dir_all(dir.join(BUFFERS_DIR))?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(LOCK_FILE))?;
        match lock.try_lock() {
            Ok(()) => Ok(Some(SessionStore {
                dir,
                _lock: lock,
                state: Mutex::new(SaveState::default()),
            })),
            Err(fs::TryLockError::WouldBlock) => Ok(None),
            Err(fs::TryLockError::Error(error)) => Err(error),
        }
    }

    /// Reads `session.json`. `Ok(None)` means there is no session yet. A corrupt file is
    /// renamed (never deleted) so a fresh session can start without losing the old text.
    pub fn load(&self) -> Result<Option<SessionFile>, LoadError> {
        let path = self.dir.join(SESSION_FILE);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(LoadError::Io(error)),
        };
        let reason = match serde_json::from_slice::<SessionFile>(&bytes) {
            Ok(file) if !(OLDEST_VERSION..=SESSION_VERSION).contains(&file.version) => {
                format!("unsupported version {}", file.version)
            }
            Ok(file) if file.tabs.iter().all(|t| valid_id(&t.id)) => return Ok(Some(file)),
            Ok(_) => "invalid tab id".to_string(),
            Err(error) => error.to_string(),
        };
        self.set_aside().map_err(LoadError::Io)?;
        Err(LoadError::Corrupt(reason))
    }

    /// Moves `session.json` and `buffers` to `*.broken-<seconds>` so the next save cannot
    /// clean up buffers that the broken file still referred to. `buffers` goes first: if
    /// only that succeeds, the broken `session.json` is set aside again on the next launch,
    /// and if it fails, nothing has moved.
    fn set_aside(&self) -> io::Result<()> {
        let stamp = unix_seconds();
        for (name, is_dir) in [(BUFFERS_DIR, true), (SESSION_FILE, false)] {
            let from = self.dir.join(name);
            let to = unused_path(&self.dir, &format!("{name}.broken-{stamp}"));
            fs::rename(&from, &to)?;
            if is_dir {
                fs::create_dir_all(&from)?;
            }
        }
        Ok(())
    }

    pub fn read_buffer(&self, id: &str) -> io::Result<String> {
        fs::read_to_string(self.buffer_path(id)?)
    }

    /// Renames the buffer of a tab whose text could not be read, before the tab is closed,
    /// so the next save does not clean it up. A buffer that is already gone is fine.
    pub fn keep_unreadable_buffer(&self, id: &str) -> io::Result<()> {
        let from = self.buffer_path(id)?;
        let to = unused_path(
            &self.dir.join(BUFFERS_DIR),
            &format!("{id}.unreadable-{}.txt", unix_seconds()),
        );
        match fs::rename(from, to) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    /// Writes a snapshot: changed buffers first, then `session.json`, and only then removes
    /// buffers no tab refers to. A snapshot older than the newest one started is ignored,
    /// even if that one failed, so it cannot put older text back.
    pub fn save(&self, snapshot: Snapshot) -> io::Result<()> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state
            .newest_seq
            .is_some_and(|newest| snapshot.seq <= newest)
        {
            return Ok(());
        }
        state.newest_seq = Some(snapshot.seq);

        let referenced: HashSet<&str> = snapshot
            .file
            .tabs
            .iter()
            .filter(|tab| tab.has_buffer)
            .map(|tab| tab.id.as_str())
            .collect();
        for (id, content) in &snapshot.buffers {
            let BufferContent::Text(text) = content else {
                continue;
            };
            let hash = text_hash(text);
            if state.written.get(id) == Some(&hash) {
                continue;
            }
            document::write_atomic(&self.buffer_path(id)?, text.as_bytes())?;
            state.written.insert(id.clone(), hash);
        }

        let json = serde_json::to_vec_pretty(&snapshot.file).map_err(io::Error::other)?;
        document::write_atomic(&self.dir.join(SESSION_FILE), &json)?;

        // Cleanup failures do not matter: the files are retried on the next save.
        state
            .written
            .retain(|id, _| referenced.contains(id.as_str()));
        if let Ok(entries) = fs::read_dir(self.dir.join(BUFFERS_DIR)) {
            for entry in entries.flatten() {
                let path = entry.path();
                let stale = path.extension().is_some_and(|ext| ext == "txt")
                    && path
                        .file_stem()
                        .and_then(|stem| stem.to_str())
                        .is_some_and(|id| valid_id(id) && !referenced.contains(id));
                if stale {
                    let _ = fs::remove_file(path);
                }
            }
        }
        Ok(())
    }

    fn buffer_path(&self, id: &str) -> io::Result<PathBuf> {
        if !valid_id(id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid buffer id",
            ));
        }
        Ok(self.dir.join(BUFFERS_DIR).join(format!("{id}.txt")))
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn text_hash(text: &str) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn unix_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

fn unused_path(dir: &Path, name: &str) -> PathBuf {
    let mut path = dir.join(name);
    let mut n = 1;
    while path.exists() {
        path = dir.join(format!("{name}-{n}"));
        n += 1;
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(id: &str, has_buffer: bool) -> TabRecord {
        TabRecord {
            id: id.into(),
            path: (!has_buffer).then(|| PathBuf::from(format!("C:\\notes\\{id}.txt"))),
            dirty: false,
            has_buffer,
            encoding: Encoding::Utf8,
            encoding_picked: false,
            lossy: false,
            line_ending: LineEnding::Crlf,
            cursor: 3,
            disk: None,
            view: TabView::default(),
        }
    }

    fn snapshot(seq: u64, tabs: Vec<TabRecord>, buffers: Vec<(&str, BufferContent)>) -> Snapshot {
        Snapshot {
            seq,
            file: SessionFile {
                version: SESSION_VERSION,
                active: 0,
                sidebar_open: true,
                vault_sidebar_open: false,
                soft_wrap: Some(false),
                zoom: Some(120),
                sidebar_width: Some(300),
                tabs,
            },
            buffers: buffers
                .into_iter()
                .map(|(id, content)| (id.to_string(), content))
                .collect(),
        }
    }

    fn text(s: &str) -> BufferContent {
        BufferContent::Text(s.into())
    }

    #[test]
    fn a_second_open_is_locked_out() {
        let dir = tempfile::tempdir().unwrap();
        let first = SessionStore::open(dir.path().to_path_buf()).unwrap();
        assert!(first.is_some());
        assert!(
            SessionStore::open(dir.path().to_path_buf())
                .unwrap()
                .is_none()
        );
        drop(first);
        assert!(
            SessionStore::open(dir.path().to_path_buf())
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn round_trips_tabs_and_buffers() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::open(dir.path().to_path_buf())
            .unwrap()
            .unwrap();
        assert!(store.load().unwrap().is_none());

        let mut tabs = vec![record("a-1", true), record("b-2", false)];
        tabs[1].disk = Some(FileStamp {
            modified: 1_700_000_000_123_456_700,
            len: 42,
            hash: u64::MAX,
        });
        tabs[1].view = TabView {
            locked: true,
            full_width: true,
            mode: ViewMode::Preview,
        };
        store
            .save(snapshot(
                1,
                tabs.clone(),
                vec![("a-1", text("無題のメモ\n二行目"))],
            ))
            .unwrap();
        let loaded = store.load().unwrap().unwrap();
        assert_eq!(loaded.tabs, tabs);
        assert!(loaded.sidebar_open);
        assert_eq!((loaded.soft_wrap, loaded.zoom), (Some(false), Some(120)));
        assert_eq!(loaded.sidebar_width, Some(300));
        assert_eq!(store.read_buffer("a-1").unwrap(), "無題のメモ\n二行目");
    }

    #[test]
    fn an_unreadable_buffer_survives_its_tab() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::open(dir.path().to_path_buf())
            .unwrap()
            .unwrap();
        store
            .save(snapshot(
                1,
                vec![record("a-1", true)],
                vec![("a-1", text("本文"))],
            ))
            .unwrap();

        store.keep_unreadable_buffer("a-1").unwrap();
        // The tab is gone, and the next save cleans up unreferenced buffers.
        store.save(snapshot(2, vec![], vec![])).unwrap();
        let kept: Vec<String> = fs::read_dir(dir.path().join(BUFFERS_DIR))
            .unwrap()
            .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect();
        assert_eq!(kept, ["本文"]);

        // A buffer that is already gone is not an error.
        store.keep_unreadable_buffer("b-2").unwrap();
    }

    #[test]
    fn ignores_a_stale_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::open(dir.path().to_path_buf())
            .unwrap()
            .unwrap();
        store
            .save(snapshot(
                5,
                vec![record("a", true)],
                vec![("a", text("new"))],
            ))
            .unwrap();
        store
            .save(snapshot(
                4,
                vec![record("a", true)],
                vec![("a", text("old"))],
            ))
            .unwrap();
        assert_eq!(store.read_buffer("a").unwrap(), "new");
    }

    #[test]
    fn keep_leaves_the_buffer_and_unreferenced_ones_go() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::open(dir.path().to_path_buf())
            .unwrap()
            .unwrap();
        store
            .save(snapshot(
                1,
                vec![record("a", true), record("b", true)],
                vec![("a", text("kept")), ("b", text("closed later"))],
            ))
            .unwrap();
        // Tab "b" was closed; tab "a" was never loaded in this run.
        store
            .save(snapshot(
                2,
                vec![record("a", true)],
                vec![("a", BufferContent::Keep)],
            ))
            .unwrap();
        assert_eq!(store.read_buffer("a").unwrap(), "kept");
        assert!(store.read_buffer("b").is_err());
        // Files that are not buffers are never touched.
        fs::write(dir.path().join(BUFFERS_DIR).join("note.md"), "x").unwrap();
        store
            .save(snapshot(
                3,
                vec![record("a", true)],
                vec![("a", BufferContent::Keep)],
            ))
            .unwrap();
        assert!(dir.path().join(BUFFERS_DIR).join("note.md").exists());
    }

    #[test]
    fn rewrites_a_buffer_only_when_it_changes() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::open(dir.path().to_path_buf())
            .unwrap()
            .unwrap();
        let tabs = vec![record("a", true)];
        store
            .save(snapshot(1, tabs.clone(), vec![("a", text("same"))]))
            .unwrap();
        // If the unchanged text were written again, it would replace this marker.
        let buffer = dir.path().join(BUFFERS_DIR).join("a.txt");
        fs::write(&buffer, "marker").unwrap();
        store
            .save(snapshot(2, tabs.clone(), vec![("a", text("same"))]))
            .unwrap();
        assert_eq!(fs::read_to_string(&buffer).unwrap(), "marker");
        store
            .save(snapshot(3, tabs, vec![("a", text("changed"))]))
            .unwrap();
        assert_eq!(fs::read_to_string(&buffer).unwrap(), "changed");
    }

    #[test]
    fn sets_a_corrupt_session_aside_with_its_buffers() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::open(dir.path().to_path_buf())
            .unwrap()
            .unwrap();
        fs::write(dir.path().join(BUFFERS_DIR).join("old.txt"), "precious").unwrap();
        fs::write(dir.path().join(SESSION_FILE), "{ not json").unwrap();

        assert!(matches!(store.load(), Err(LoadError::Corrupt(_))));
        assert!(!dir.path().join(SESSION_FILE).exists());
        let names: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        let broken_json = names.iter().find(|n| n.starts_with("session.json.broken-"));
        let broken_buffers = names.iter().find(|n| n.starts_with("buffers.broken-"));
        assert!(broken_json.is_some(), "{names:?}");
        let broken_buffers = dir.path().join(broken_buffers.expect("buffers set aside"));
        assert_eq!(
            fs::read_to_string(broken_buffers.join("old.txt")).unwrap(),
            "precious"
        );
        // A fresh session can start right away.
        assert!(store.load().unwrap().is_none());
        store
            .save(snapshot(
                1,
                vec![record("a", true)],
                vec![("a", text("new"))],
            ))
            .unwrap();
        assert_eq!(store.read_buffer("a").unwrap(), "new");
    }

    #[test]
    fn treats_an_unknown_version_as_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::open(dir.path().to_path_buf())
            .unwrap()
            .unwrap();
        fs::write(
            dir.path().join(SESSION_FILE),
            r#"{"version":3,"active":0,"sidebar_open":false,"tabs":[]}"#,
        )
        .unwrap();
        assert!(matches!(store.load(), Err(LoadError::Corrupt(_))));
    }

    #[test]
    fn a_session_from_before_vault_mode_shows_the_vault_sidebar() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::open(dir.path().to_path_buf())
            .unwrap()
            .unwrap();
        fs::write(
            dir.path().join(SESSION_FILE),
            r#"{"version":1,"active":0,"sidebar_open":false,"tabs":[]}"#,
        )
        .unwrap();
        let loaded = store.load().unwrap().unwrap();
        assert!(!loaded.sidebar_open);
        assert!(loaded.vault_sidebar_open);
    }

    #[test]
    fn a_version_1_session_keeps_its_byte_order_marks() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::open(dir.path().to_path_buf())
            .unwrap()
            .unwrap();
        let tab = |id: &str, bom: bool| {
            format!(
                r#"{{"id":"{id}","path":null,"dirty":false,"has_buffer":true,"bom":{bom},"line_ending":"lf","cursor":0}}"#
            )
        };
        fs::write(
            dir.path().join(SESSION_FILE),
            format!(
                r#"{{"version":1,"active":0,"sidebar_open":false,"tabs":[{},{}]}}"#,
                tab("a", true),
                tab("b", false)
            ),
        )
        .unwrap();
        let loaded = store.load().unwrap().unwrap();
        let encodings: Vec<_> = loaded.tabs.iter().map(|t| t.encoding).collect();
        assert_eq!(encodings, [Encoding::Utf8Bom, Encoding::Utf8]);
        assert!(loaded.tabs.iter().all(|t| !t.encoding_picked && !t.lossy));
        // Nor did it record wrapping, zoom and the sidebar's width, so config.toml, 100% and
        // the default width decide.
        assert_eq!((loaded.soft_wrap, loaded.zoom), (None, None));
        assert_eq!(loaded.sidebar_width, None);
    }

    #[test]
    fn rejects_ids_that_could_escape_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::open(dir.path().to_path_buf())
            .unwrap()
            .unwrap();
        for id in ["", "..\\x", "a/b", "a.b", "ａ"] {
            let error = store.read_buffer(id).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{id:?}");
        }
        let result = store.save(snapshot(
            1,
            vec![record("ok", true)],
            vec![("../x", text("x"))],
        ));
        assert!(result.is_err());
    }

    #[test]
    fn a_mode_of_a_later_version_comes_back_as_the_text() {
        let view = |json| serde_json::from_str::<TabView>(json).unwrap();
        assert_eq!(view("{}").mode, ViewMode::Edit);
        assert_eq!(view(r#"{"mode":"preview"}"#).mode, ViewMode::Preview);
        assert_eq!(
            view(r#"{"mode":"split","locked":true}"#).mode,
            ViewMode::Edit
        );
    }
}
