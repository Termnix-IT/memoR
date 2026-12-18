//! Opening and saving files, and the dialog that asks whether to save.

use std::future::Future;
use std::pin::Pin;
use std::sync::PoisonError;

use gpui::{PathPromptOptions, PromptButton, PromptLevel};

use super::*;
use crate::document::{self, DiskState, Encoding, GuardedWriteError, Unencodable};
use crate::markdown;

/// For each file (by [`path_key`]), the number of the save that last wrote it and the stamp
/// it left.
pub(super) type WrittenFiles = Arc<Mutex<HashMap<String, Arc<Mutex<Option<LastWrite>>>>>>;
type LastWrite = (u64, FileStamp);

impl MemorWindow {
    pub(super) fn open_file(&mut self, _: &OpenFile, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = Busy::start(&self.native_dialogs);
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            drop(dialog);
            if let Ok(Ok(Some(paths))) = picked {
                this.update_in(cx, |this, window, cx| this.open_paths(paths, window, cx))
                    .ok();
            }
        })
        .detach();
    }

    /// Opens files in order, each in a new tab; a file that is already open is selected
    /// instead of read again. Every way of opening a file goes through here.
    pub(super) fn open_paths(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        let default_line_ending = self.default_line_ending;
        cx.spawn_in(window, async move |this, cx| {
            // The session changes only when a tab opens or another one is selected.
            let mut changed = false;
            for path in paths {
                let Ok(already_open) = this.update_in(cx, |this, window, cx| {
                    let index = this.index_of_path(&path)?;
                    let switched = index != this.active;
                    this.activate(index, window, cx);
                    Some(switched)
                }) else {
                    return;
                };
                if let Some(switched) = already_open {
                    changed |= switched;
                    continue;
                }
                let read_path = path.clone();
                let result = cx
                    .background_spawn(async move {
                        document::read_file(&read_path, None, default_line_ending)
                    })
                    .await;
                let opened = this.update_in(cx, |this, window, cx| {
                    match result {
                        Ok(decoded) => {
                            this.add_file_tab(path, decoded, window, cx);
                            changed = true;
                        }
                        Err(error) => this.show_open_error(&path, &error, cx),
                    }
                    this.activate(this.active, window, cx);
                });
                if opened.is_err() {
                    return;
                }
            }
            if changed {
                this.update(cx, |this, cx| this.save_session_now(cx)).ok();
            }
        })
        .detach();
    }

    pub(super) fn save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.tabs.get(self.active).map(|tab| tab.id.clone()) {
            self.save_tab(&id, false, window, cx).detach();
        }
    }

    pub(super) fn save_as(&mut self, _: &SaveAs, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.tabs.get(self.active).map(|tab| tab.id.clone()) {
            self.save_tab(&id, true, window, cx).detach();
        }
    }

    /// Writes a tab to its file, asking for a path first when it has none (or for
    /// "save as"). Resolves to `true` once the file is written; the tab may have been edited
    /// meanwhile, so callers that close it check `dirty` again.
    ///
    /// Before anything is written, it asks whether to go on when the file would lose bytes
    /// that did not decode when it was opened, and whether to save as UTF-8 when the tab's
    /// encoding cannot hold some of the text. Right before the new file takes the old one's
    /// place, it compares the old one with how the tab left it, and asks before overwriting
    /// what another program has changed since.
    pub(super) fn save_tab(
        &mut self,
        id: &str,
        save_as: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        self.save_tab_in(id, save_as, None, window, cx)
    }

    /// [`Self::save_tab`], in `encoding` instead of the tab's own when one is given. The tab
    /// takes on the encoding only once the file is written in it, so a save that does not
    /// happen leaves the tab as it was.
    pub(super) fn save_tab_in(
        &mut self,
        id: &str,
        save_as: bool,
        encoding: Option<Encoding>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        let Some(index) = self.index_of(id) else {
            return Task::ready(false);
        };
        let tab = &self.tabs[index];
        if tab.editor().is_none() {
            return Task::ready(false);
        }
        // Once the file is read again in place of the text, this save is no longer wanted.
        let generation = tab.generation;
        let known_path = tab.path.clone().filter(|_| !save_as);
        let dialog = known_path
            .is_none()
            .then(|| Busy::start(&self.native_dialogs));
        let new_path = known_path.is_none().then(|| {
            let directory = tab
                .path
                .as_deref()
                .and_then(Path::parent)
                .map(Path::to_path_buf)
                .or_else(|| self.last_dir.clone())
                .or_else(|| self.vault_root.clone())
                .or_else(documents_dir)
                .unwrap_or_default();
            let name = match &tab.path {
                Some(path) => path.file_name().map(|n| n.to_string_lossy().into_owned()),
                None => Some(format!("{UNTITLED}.txt")),
            };
            cx.prompt_for_new_path(&directory, name.as_deref())
        });
        let id = id.to_string();
        let written_files = self.written.clone();
        cx.spawn_in(window, async move |this, cx| {
            let path = match (known_path, new_path) {
                (Some(path), _) => path,
                (None, Some(picked)) => {
                    let picked = picked.await;
                    drop(dialog);
                    match picked {
                        Ok(Ok(Some(path))) => path,
                        _ => return false,
                    }
                }
                (None, None) => return false,
            };
            // Two tabs with unsaved text for one file would each overwrite the other's.
            let Ok(other_tab) = this.update(cx, |this, _| {
                let key = path_key(&path);
                this.tabs
                    .iter()
                    .find(|tab| {
                        tab.id != id
                            && tab.dirty
                            && tab.path.as_deref().map(path_key).as_deref() == Some(&key)
                    })
                    .map(Tab::title)
            }) else {
                return false;
            };
            if let Some(title) = other_tab {
                this.update(cx, |this, cx| {
                    this.show_notice(
                        Notice::error(format!(
                            "「{title}」はほかのタブで編集中のため、保存できませんでした。"
                        )),
                        cx,
                    )
                })
                .ok();
                return false;
            }
            let ask_lossy = this.update_in(cx, |this, window, cx| {
                let tab = &this.tabs[this.current_tab(&id, generation)?];
                let overwrites = tab.path.as_deref().map(path_key) == Some(path_key(&path));
                (tab.lossy && overwrites).then(|| ask_to_overwrite_lossy(tab, window, cx))
            });
            if let Ok(Some(ask)) = ask_lossy
                && !ask.await
            {
                return false;
            }
            let mut target = encoding;
            // The file as the user agreed to overwrite it. If it changes again before it is
            // replaced, the user is asked again.
            let mut approved: Option<FileStamp> = None;
            let outcome = loop {
                // Take the text only now, so that it includes anything typed before a dialog.
                let Ok(Some((text, version, serial, format, expect, writing))) =
                    this.update(cx, |this, cx| {
                        let index = this.current_tab(&id, generation)?;
                        let text = this.tabs[index].editor()?.read(cx).text(cx);
                        this.save_serial += 1;
                        let tab = &mut this.tabs[index];
                        tab.last_save = this.save_serial;
                        // Only the tab's own file is compared with how the tab left it; the
                        // save dialog has already asked about overwriting any other file.
                        let own_file = tab.path.as_deref().map(path_key) == Some(path_key(&path));
                        let expect = match approved.or(tab.disk) {
                            _ if !own_file => Expect::Anything,
                            Some(stamp) => Expect::Stamp {
                                stamp,
                                since: tab.disk_since,
                            },
                            None => Expect::Unknown,
                        };
                        Some((
                            text,
                            tab.version,
                            this.save_serial,
                            (target.unwrap_or(tab.encoding), tab.line_ending),
                            expect,
                            Busy::start(&tab.writing),
                        ))
                    })
                else {
                    return false;
                };
                let key = path_key(&path);
                let write_path = path.clone();
                let written_files = written_files.clone();
                let result = cx
                    .background_spawn(async move {
                        let (encoding, line_ending) = format;
                        let bytes = document::encode(&text, encoding, line_ending)
                            .map_err(SaveError::Unencodable)?;
                        // Only saves of the same file wait for each other.
                        let entry = written_files
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .entry(key)
                            .or_default()
                            .clone();
                        let mut last_write = entry.lock().unwrap_or_else(PoisonError::into_inner);
                        let previous = *last_write;
                        if previous.is_some_and(|(last, _)| last > serial) {
                            // Text taken later has been written to this file already.
                            return Ok(None);
                        }
                        let stamp = document::write_atomic_guarded(&write_path, &bytes, || {
                            may_replace(&write_path, expect, previous)
                        })
                        .map_err(|error| match error {
                            GuardedWriteError::Io(error) => SaveError::Io(error),
                            GuardedWriteError::Refused(problem) => problem,
                        })?;
                        *last_write = Some((serial, stamp));
                        Ok(Some(stamp))
                    })
                    .await;
                drop(writing);
                let problem = match result {
                    Ok(stamp) => break Ok((version, serial, stamp, format.0)),
                    Err(SaveError::Io(error)) => break Err(error),
                    Err(problem) => problem,
                };
                let Ok(Some(ask)) = this.update_in(cx, |this, window, cx| {
                    let tab = &this.tabs[this.current_tab(&id, generation)?];
                    let ask: Pin<Box<dyn Future<Output = bool>>> = match &problem {
                        SaveError::Unencodable(missing) => {
                            Box::pin(ask_to_save_as_utf8(tab, format.0, missing, window, cx))
                        }
                        SaveError::Changed(_) => {
                            Box::pin(ask_to_overwrite_changed(tab, window, cx))
                        }
                        SaveError::Unknown(_) => {
                            Box::pin(ask_to_overwrite_unknown(tab, window, cx))
                        }
                        SaveError::Io(_) => return None,
                    };
                    Some(ask)
                }) else {
                    return false;
                };
                if !ask.await {
                    return false;
                }
                match problem {
                    SaveError::Changed(now) | SaveError::Unknown(now) => approved = Some(now),
                    SaveError::Unencodable(_) => target = Some(Encoding::Utf8),
                    SaveError::Io(_) => return false,
                }
            };
            this.update_in(cx, |this, window, cx| match outcome {
                Ok((version, serial, stamp, encoding)) => {
                    this.last_dir = path.parent().map(Path::to_path_buf);
                    // Text read from the file since is not what was written.
                    let Some(index) = this.current_tab(&id, generation) else {
                        return stamp.is_some();
                    };
                    let Some(stamp) = stamp else {
                        // Another tab wrote newer text to this file first. This tab's text is
                        // not in the file, so it keeps its changes.
                        return false;
                    };
                    let tab = &mut this.tabs[index];
                    // A later save of this tab owns its state.
                    let latest = tab.last_save == serial;
                    if latest {
                        tab.path = Some(path.clone());
                    }
                    // The file holds this save's bytes now, even when a later save of the tab
                    // was called off: a check must not take them for another program's.
                    let own_file = tab.path.as_deref().map(path_key) == Some(path_key(&path));
                    if own_file && serial > tab.disk_since {
                        tab.disk = Some(stamp);
                        tab.disk_since = serial;
                        tab.external = None;
                    }
                    if !latest {
                        return true;
                    }
                    if target.is_some() {
                        tab.encoding = encoding;
                        tab.encoding_picked = true;
                    }
                    // The bytes that did not decode are gone from the file now too.
                    tab.lossy = false;
                    if tab.version == version {
                        tab.dirty = false;
                    }
                    if let Some(editor) = tab.editor().cloned() {
                        let markdown = markdown::is_markdown(&path);
                        editor.update(cx, |editor, cx| editor.set_markdown(markdown, cx));
                    }
                    // A new file appears in the tree, which may also move to its folder.
                    this.refresh_tree_folder_of(&path, cx);
                    this.sync_tree(cx);
                    // Another tab still showing the overwritten file's old text would invite
                    // saving over the new one. Close it if that loses nothing.
                    let key = path_key(&path);
                    let stale: Vec<String> = this
                        .tabs
                        .iter()
                        .filter(|tab| tab.id != id && !tab.dirty)
                        .filter(|tab| tab.path.as_deref().map(path_key).as_deref() == Some(&key))
                        .map(|tab| tab.id.clone())
                        .collect();
                    for stale in stale {
                        this.remove_tab(&stale, window, cx);
                    }
                    this.save_session_now(cx);
                    cx.notify();
                    true
                }
                Err(_) => {
                    this.show_notice(
                        Notice::error(format!("「{}」を保存できませんでした。", file_label(&path))),
                        cx,
                    );
                    false
                }
            })
            .unwrap_or(false)
        })
    }

    /// The tab `id`, unless its file has been read again in place of the text since
    /// `generation`.
    fn current_tab(&self, id: &str, generation: u64) -> Option<usize> {
        self.index_of(id)
            .filter(|&index| self.tabs[index].generation == generation)
    }
}

enum SaveError {
    Unencodable(Unencodable),
    /// Another program has changed the file since the tab read or wrote it; it is now as
    /// the stamp says.
    Changed(FileStamp),
    /// There is a file, but how the tab left it is not known.
    Unknown(FileStamp),
    Io(std::io::Error),
}

/// What a save may find in the file it replaces without asking first.
#[derive(Clone, Copy)]
enum Expect {
    /// Not the tab's own file: the save dialog has asked about replacing it already.
    Anything,
    /// The tab's file as the tab last read or wrote it (or as the user agreed to overwrite
    /// it), taken when saves up to `since` had been numbered. No file is fine too: one
    /// deleted or moved away is made again.
    Stamp { stamp: FileStamp, since: u64 },
    /// The tab's file, but how the tab left it is not known (unsaved text restored from a
    /// session that did not record it), so any file there may hold another program's changes.
    Unknown,
}

/// Whether the file at `path` may be replaced now. `last_write` is the last write of this
/// file by this memoR.
fn may_replace(
    path: &Path,
    expect: Expect,
    last_write: Option<LastWrite>,
) -> Result<(), SaveError> {
    match expect {
        Expect::Anything => Ok(()),
        Expect::Stamp { stamp, since } => match document::verify(path, &stamp) {
            Ok(DiskState::Same(_) | DiskState::Missing) => Ok(()),
            // A save of this file numbered after the tab's stamp was taken, from this tab or
            // another, is not another program's doing.
            Ok(DiskState::Changed(now, _))
                if last_write.is_some_and(|(serial, written)| {
                    serial > since && written.same_bytes(&now)
                }) =>
            {
                Ok(())
            }
            Ok(DiskState::Changed(now, _)) => Err(SaveError::Changed(now)),
            // Not knowing what is there is no reason to overwrite it.
            Err(error) => Err(SaveError::Io(error)),
        },
        Expect::Unknown => match document::stamp_of(path) {
            Ok(None) => Ok(()),
            Ok(Some(now)) => Err(SaveError::Unknown(now)),
            Err(error) => Err(SaveError::Io(error)),
        },
    }
}

/// Counts something as going on (a save writing a tab's file, a file dialog) for as long as
/// it lives.
pub(super) struct Busy(Rc<Cell<usize>>);

impl Busy {
    pub(super) fn start(count: &Rc<Cell<usize>>) -> Self {
        count.set(count.get() + 1);
        Self(count.clone())
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

/// Asks before overwriting a file that had bytes which did not decode.
fn ask_to_overwrite_lossy(
    tab: &Tab,
    window: &mut Window,
    cx: &mut App,
) -> impl std::future::Future<Output = bool> + use<> {
    let answer = window.prompt(
        PromptLevel::Warning,
        &format!(
            "「{}」には、開いたときに{}として読めなかった部分があります。",
            tab.title(),
            tab.encoding.label()
        ),
        Some("上書き保存すると、その部分は元に戻せなくなります。"),
        &[
            // Not the recommended answer: it loses the bytes for good.
            PromptButton::Other("上書き保存".into()),
            PromptButton::Cancel("キャンセル".into()),
        ],
        cx,
    );
    async move { matches!(answer.await, Ok(0)) }
}

/// Asks before overwriting a file that another program has changed since the tab read or
/// wrote it.
fn ask_to_overwrite_changed(
    tab: &Tab,
    window: &mut Window,
    cx: &mut App,
) -> impl std::future::Future<Output = bool> + use<> {
    let answer = window.prompt(
        PromptLevel::Warning,
        &format!("「{}」は、ほかのアプリで変更されています。", tab.title()),
        Some("上書き保存すると、ほかのアプリでの変更は失われます。"),
        &[
            // Not the recommended answer: it loses the other program's changes for good.
            PromptButton::Other("上書き保存".into()),
            PromptButton::Cancel("キャンセル".into()),
        ],
        cx,
    );
    async move { matches!(answer.await, Ok(0)) }
}

/// Asks before overwriting a file when the tab does not know how it left it, so that another
/// program may have changed it.
fn ask_to_overwrite_unknown(
    tab: &Tab,
    window: &mut Window,
    cx: &mut App,
) -> impl std::future::Future<Output = bool> + use<> {
    let answer = window.prompt(
        PromptLevel::Warning,
        &format!(
            "「{}」がほかのアプリで変更されたかどうかを確かめられません。",
            tab.title()
        ),
        Some("ほかのアプリで変更されていた場合、上書き保存するとその変更は失われます。"),
        &[
            // Not the recommended answer: it may lose another program's changes for good.
            PromptButton::Other("上書き保存".into()),
            PromptButton::Cancel("キャンセル".into()),
        ],
        cx,
    );
    async move { matches!(answer.await, Ok(0)) }
}

/// Asks whether to save as UTF-8 because `encoding` lacks some of the tab's characters.
fn ask_to_save_as_utf8(
    tab: &Tab,
    encoding: Encoding,
    missing: &Unencodable,
    window: &mut Window,
    cx: &mut App,
) -> impl std::future::Future<Output = bool> + use<> {
    let chars: Vec<String> = missing.chars.iter().map(|&ch| describe_char(ch)).collect();
    let answer = window.prompt(
        PromptLevel::Warning,
        &format!(
            "「{}」には、{}で保存できない文字があります。",
            tab.title(),
            encoding.label()
        ),
        Some(&format!(
            "保存できない文字：{}。UTF-8で保存すると、すべての文字を残せます。",
            chars.join("")
        )),
        &[
            PromptButton::Ok("UTF-8で保存".into()),
            PromptButton::Cancel("キャンセル".into()),
        ],
        cx,
    );
    async move { matches!(answer.await, Ok(0)) }
}

/// Shows a character in a message: in brackets, or as its code point when it would not be
/// seen, such as a space or a variation selector.
fn describe_char(ch: char) -> String {
    let invisible = ch.is_control()
        || ch.is_whitespace()
        || matches!(
            ch,
            '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}'
                | '\u{FE00}'..='\u{FE0F}'
                | '\u{FEFF}'
                | '\u{E0000}'..='\u{E0FFF}'
        );
    if invisible {
        format!("「U+{:04X}」", u32::from(ch))
    } else {
        format!("「{ch}」")
    }
}

pub(super) enum SaveAnswer {
    Save,
    Discard,
    Cancel,
}

/// Asks whether to save a tab's changes before it goes away.
pub(super) fn ask_to_save(
    title: &str,
    window: &mut Window,
    cx: &mut App,
) -> impl std::future::Future<Output = Result<SaveAnswer, ()>> + use<> {
    let answer = window.prompt(
        PromptLevel::Warning,
        &format!("「{title}」への変更を保存しますか？"),
        None,
        &[
            PromptButton::Ok("保存する".into()),
            PromptButton::Other("保存しない".into()),
            PromptButton::Cancel("キャンセル".into()),
        ],
        cx,
    );
    async move {
        match answer.await {
            Ok(0) => Ok(SaveAnswer::Save),
            Ok(1) => Ok(SaveAnswer::Discard),
            Ok(_) => Ok(SaveAnswer::Cancel),
            Err(_) => Err(()),
        }
    }
}

/// Compares paths the way Windows does: ignoring case, with either slash, and with or
/// without the `\\?\` prefix that `canonicalize` adds.
pub(super) fn path_key(path: &Path) -> String {
    let text = path.to_string_lossy().replace('/', "\\").to_lowercase();
    if let Some(rest) = text.strip_prefix(r"\\?\unc\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        text
    }
}

pub(super) fn file_label(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn documents_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join("Documents"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamp_of(path: &Path) -> FileStamp {
        document::stamp_of(path).unwrap().unwrap()
    }

    #[test]
    fn a_file_changed_by_another_program_is_not_replaced_without_asking() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        let read = document::write_atomic(&path, b"as read").unwrap();
        let expect = Expect::Stamp {
            stamp: read,
            since: 0,
        };
        assert!(may_replace(&path, expect, None).is_ok());
        std::fs::write(&path, b"theirs").unwrap();
        let theirs = stamp_of(&path);
        assert!(matches!(
            may_replace(&path, expect, None),
            Err(SaveError::Changed(now)) if now.same_bytes(&theirs)
        ));
        // Agreeing to overwrite one version does not cover the next one.
        let approved = Expect::Stamp {
            stamp: theirs,
            since: 0,
        };
        assert!(may_replace(&path, approved, None).is_ok());
        std::fs::write(&path, b"theirs again").unwrap();
        assert!(matches!(
            may_replace(&path, approved, None),
            Err(SaveError::Changed(_))
        ));
    }

    #[test]
    fn only_a_write_of_this_memor_after_the_tab_read_the_file_explains_a_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        let first = document::write_atomic(&path, b"A").unwrap();
        // Two saves queued with the same stamp: the first one's write is no surprise to the
        // second.
        let queued = Expect::Stamp {
            stamp: document::write_atomic(&path, b"before").unwrap(),
            since: 0,
        };
        let a = document::write_atomic(&path, b"A").unwrap();
        assert!(may_replace(&path, queued, Some((1, a))).is_ok());
        // Save A (1), another program writes B, the tab reads B, another program puts A
        // back: that A is not this memoR's write any more.
        std::fs::write(&path, b"B").unwrap();
        let b = Expect::Stamp {
            stamp: stamp_of(&path),
            since: 1,
        };
        std::fs::write(&path, b"A").unwrap();
        assert!(first.same_bytes(&stamp_of(&path)));
        assert!(matches!(
            may_replace(&path, b, Some((1, a))),
            Err(SaveError::Changed(_))
        ));
    }

    #[test]
    fn a_missing_file_is_made_again_unless_another_one_has_appeared() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        let expect = Expect::Stamp {
            stamp: document::write_atomic(&path, b"mine").unwrap(),
            since: 0,
        };
        std::fs::remove_file(&path).unwrap();
        assert!(may_replace(&path, expect, None).is_ok());
        std::fs::write(&path, b"restored by a sync client").unwrap();
        assert!(matches!(
            may_replace(&path, expect, None),
            Err(SaveError::Changed(_))
        ));
    }

    #[test]
    fn a_tab_that_does_not_know_its_file_asks_before_replacing_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        assert!(may_replace(&path, Expect::Unknown, None).is_ok());
        std::fs::write(&path, b"there").unwrap();
        assert!(matches!(
            may_replace(&path, Expect::Unknown, None),
            Err(SaveError::Unknown(_))
        ));
        assert!(may_replace(&path, Expect::Anything, None).is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn a_file_that_cannot_be_read_is_not_replaced() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        let expect = Expect::Stamp {
            stamp: document::write_atomic(&path, b"mine").unwrap(),
            since: 0,
        };
        // Another program holds the file and lets nobody else open it.
        let _held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        assert!(matches!(
            may_replace(&path, expect, None),
            Err(SaveError::Io(_))
        ));
    }

    #[test]
    fn describes_characters_that_would_not_be_seen_by_code_point() {
        assert_eq!(describe_char('🍣'), "「🍣」");
        assert_eq!(describe_char('\u{3000}'), "「U+3000」");
        assert_eq!(describe_char('\u{200B}'), "「U+200B」");
        assert_eq!(describe_char('\u{E0100}'), "「U+E0100」");
    }

    #[test]
    fn path_keys_match_the_way_windows_compares_paths() {
        let key = path_key(Path::new(r"C:\Notes\メモ.txt"));
        assert_eq!(key, path_key(Path::new(r"c:\notes\メモ.TXT")));
        assert_eq!(key, path_key(Path::new("C:/Notes/メモ.txt")));
        assert_eq!(key, path_key(Path::new(r"\\?\C:\Notes\メモ.txt")));
        assert_ne!(key, path_key(Path::new(r"C:\Notes\メモ2.txt")));
        assert_eq!(
            path_key(Path::new(r"\\?\UNC\server\share\a.txt")),
            path_key(Path::new(r"\\server\share\a.txt"))
        );
        assert_eq!(
            path_key(Path::new(r"\\?\unc\Server\share\a.txt")),
            path_key(Path::new(r"\\server\share\a.txt"))
        );
    }
}
