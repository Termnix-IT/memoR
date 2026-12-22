//! Opening and saving files, and the dialog that asks whether to save.

use std::future::Future;
use std::pin::Pin;
use std::sync::PoisonError;

use gpui::{PathPromptOptions, PromptButton, PromptLevel};

use super::*;
use crate::config::config_path;
use crate::document::{self, DiskState, Encoding, GuardedWriteError, Unencodable};
use crate::markdown;

/// For each file (by [`path_key`]), the last write of it by this memoR.
pub(super) type WrittenFiles = Arc<Mutex<HashMap<String, Arc<Mutex<Option<LastWrite>>>>>>;

/// A write of a file by this memoR.
#[derive(Clone)]
pub(super) struct LastWrite {
    /// The number of the save that wrote it.
    serial: u64,
    /// The tab that saved it.
    tab: String,
    /// The file as the write left it.
    stamp: FileStamp,
}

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
        // Once something else is picked while a file is read, the user is typing there, so the
        // rest open without taking the keys.
        self.pick_serial += 1;
        let mut pick = self.pick_serial;
        cx.spawn_in(window, async move |this, cx| {
            // The session changes only when a tab opens or another one is selected.
            let mut changed = false;
            for path in paths {
                let Ok(already_open) = this.update_in(cx, |this, window, cx| {
                    let index = this.index_of_path(&path)?;
                    let switched = index != this.active && this.pick_serial == pick;
                    if this.pick_serial == pick {
                        this.activate(index, window, cx);
                        pick = this.pick_serial;
                    }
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
                    let behind = this.pick_serial != pick;
                    match result {
                        Ok(decoded) => {
                            this.add_file_tab(path, decoded, behind, window, cx);
                            changed = true;
                        }
                        Err(error) => this.show_open_error(&path, &error, cx),
                    }
                    if behind {
                        cx.notify();
                    } else {
                        this.activate(this.active, window, cx);
                        pick = this.pick_serial;
                    }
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
        self.save_and_tell(false, window, cx);
    }

    pub(super) fn save_as(&mut self, _: &SaveAs, window: &mut Window, cx: &mut Context<Self>) {
        self.save_and_tell(true, window, cx);
    }

    /// Saves the selected tab and says so: the unsaved dot going is easy to miss, and there is
    /// no dot to go when Ctrl+S is pressed again to be sure.
    fn save_and_tell(&mut self, save_as: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.tabs.get(self.active).map(|tab| tab.id.clone()) else {
            return;
        };
        let notices = self.notice_serial;
        let saving = self.save_tab(&id, save_as, window, cx);
        cx.spawn(async move |this, cx| {
            if !saving.await {
                return;
            }
            this.update(cx, |this, cx| {
                // What failed while this was being saved matters more.
                let failed = this.notice.as_ref().is_some_and(Notice::is_error);
                if failed && this.notice_serial != notices {
                    return;
                }
                let index = this.index_of(&id);
                let path = index.and_then(|index| this.tabs[index].path.as_deref());
                let config = config_path().map(|config| path_key(&config));
                if path.is_some() && path.map(path_key) == config {
                    this.show_notice(
                        Notice::done("保存しました。設定は、memoRを起動し直すと反映されます。"),
                        cx,
                    );
                } else if let Some(path) = path.filter(|_| index != Some(this.active)) {
                    let text = format!("「{}」を保存しました。", file_label(path));
                    this.show_brief_notice(text, cx);
                } else {
                    this.show_brief_notice("保存しました。", cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Ctrl+,: opens config.toml in a tab, as memoR has no settings screen.
    pub(super) fn open_config(
        &mut self,
        _: &OpenConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = config_path() {
            self.open_paths(vec![path], window, cx);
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
        if let Some(path) = known_path.as_deref()
            && self.file_op_covers(path)
        {
            self.show_notice(file_op_notice(path), cx);
            return Task::ready(false);
        }
        // Saving to the tab's own file: if a rename from the tree moves the file meanwhile
        // (while a question is up), the save stops rather than make the old name again.
        let own_at_start = known_path.is_some();
        // Held until the save ends, so that a question about it does not let the tree
        // rename an item to the name being saved to.
        let running = Busy::start(&self.saves_running);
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
            let _running = running;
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
                // Nothing is written to a file being renamed or moved to the Recycle Bin, or
                // to the old name of the tab's file.
                let Ok(stopped) = this.update(cx, |this, _| {
                    let tab = &this.tabs[this.current_tab(&id, generation)?];
                    let moved = tab.path.as_deref().map(path_key) != Some(path_key(&path));
                    if own_at_start && moved {
                        Some(Notice::error(format!(
                            "保存中に「{}」の名前が変わったため中止しました。再度保存してください。",
                            file_label(&path)
                        )))
                    } else {
                        this.file_op_covers(&path).then(|| file_op_notice(&path))
                    }
                }) else {
                    return false;
                };
                if let Some(notice) = stopped {
                    this.update(cx, |this, cx| {
                        this.unsaved_unless_written(&id, generation, cx);
                        this.show_notice(notice, cx);
                    })
                    .ok();
                    return false;
                }
                // Take the text only now, so that it includes anything typed before a dialog.
                let Ok(Some((text, snapshot, serial, format, expect, make_dir, writing))) =
                    this.update(cx, |this, cx| {
                        let index = this.current_tab(&id, generation)?;
                        let editor = this.tabs[index].editor()?.clone();
                        let (text, snapshot) = editor.update(cx, |editor, cx| {
                            // Until this save is done, what the file holds is not known (it
                            // may yet be written, or be called off after another program's
                            // change), so undoing back to the old text must not make the tab
                            // look clean.
                            editor.forget_saved();
                            (editor.text(cx), editor.snapshot(cx))
                        });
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
                        // A file found gone is made again where it was, and so is its folder
                        // if that went too (to the Recycle Bin with it, say).
                        let make_dir = own_file;
                        Some((
                            text,
                            snapshot,
                            this.save_serial,
                            (target.unwrap_or(tab.encoding), tab.line_ending),
                            expect,
                            make_dir,
                            Busy::start(&tab.writing),
                        ))
                    })
                else {
                    return false;
                };
                let key = path_key(&path);
                let write_path = path.clone();
                let written_files = written_files.clone();
                let writer = id.clone();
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
                        if last_write.as_ref().is_some_and(|last| last.serial > serial) {
                            // Text taken later has been written to this file already.
                            return Ok(None);
                        }
                        if make_dir
                            && let Some(dir) = write_path.parent()
                            && !dir.is_dir()
                        {
                            // A failure shows as the write's own.
                            let _ = std::fs::create_dir_all(dir);
                        }
                        let stamp = document::write_atomic_guarded(&write_path, &bytes, || {
                            may_replace(&write_path, expect, &writer, last_write.as_ref())
                        })
                        .map_err(|error| match error {
                            GuardedWriteError::Io(error) => SaveError::Io(error),
                            GuardedWriteError::Refused(problem) => problem,
                        })?;
                        *last_write = Some(LastWrite {
                            serial,
                            tab: writer,
                            stamp,
                        });
                        Ok(Some(stamp))
                    })
                    .await;
                drop(writing);
                let problem = match result {
                    Ok(stamp) => break Ok((serial, stamp, format.0, snapshot)),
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
                    this.update(cx, |this, cx| {
                        this.unsaved_unless_written(&id, generation, cx)
                    })
                    .ok();
                    return false;
                }
                match problem {
                    SaveError::Changed(now) | SaveError::Unknown(now) => approved = Some(now),
                    SaveError::Unencodable(_) => target = Some(Encoding::Utf8),
                    SaveError::Io(_) => return false,
                }
            };
            this.update_in(cx, |this, window, cx| match outcome {
                Ok((serial, stamp, encoding, snapshot)) => {
                    this.last_dir = path.parent().map(Path::to_path_buf);
                    let Some(stamp) = stamp else {
                        // Another tab wrote newer text to this file first. This tab's text is
                        // not in the file, so it keeps its changes.
                        this.unsaved_unless_written(&id, generation, cx);
                        return false;
                    };
                    // The file holds this save's bytes now, even when this tab is gone or a
                    // later save of it was called off.
                    this.settle_other_tabs_of(&id, &path, window, cx);
                    // Text read from the file since is not what was written.
                    let Some(index) = this.current_tab(&id, generation) else {
                        return true;
                    };
                    let tab = &mut this.tabs[index];
                    // A later save of this tab owns its state.
                    let latest = tab.last_save == serial;
                    if latest {
                        tab.path = Some(path.clone());
                    }
                    // A check must not take this save's bytes for another program's.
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
                    if let Some(editor) = tab.editor().cloned() {
                        let markdown = markdown::is_markdown(&path);
                        editor.update(cx, |editor, cx| {
                            editor.set_saved(snapshot);
                            editor.set_markdown(markdown, cx);
                        });
                    }
                    // Compared even when nothing was typed since the text was taken: the IME
                    // puts the text it is converting into the editor without telling.
                    // Typing since may also have been undone back to the text written.
                    tab.dirty = tab
                        .editor()
                        .is_none_or(|editor| editor.read(cx).differs_from_saved(cx));
                    // A new file appears in the tree, which may also move to its folder.
                    this.refresh_tree_folder_of(&path, cx);
                    this.sync_tree(cx);
                    this.save_session_now(cx);
                    cx.notify();
                    true
                }
                Err(_) => {
                    this.unsaved_unless_written(&id, generation, cx);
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

    /// After a save of the tab `id` was called off or failed, or another tab got its text
    /// into the file first: the file may no longer hold the tab's text (another program may
    /// have changed it), so the tab is unsaved, unless a later save has written its text.
    fn unsaved_unless_written(&mut self, id: &str, generation: u64, cx: &mut Context<Self>) {
        let Some(index) = self.current_tab(id, generation) else {
            return;
        };
        let tab = &mut self.tabs[index];
        let differs = tab
            .editor()
            .is_none_or(|editor| editor.read(cx).differs_from_saved(cx));
        if differs && !tab.dirty {
            tab.dirty = true;
            self.save_session_now(cx);
            cx.notify();
        }
    }

    /// After the tab `id` wrote `path`, other tabs of the file show text it no longer holds.
    /// One with nothing unsaved would invite saving its old text over the new, so it closes,
    /// which loses nothing. It stays while it is saving itself or a file dialog is open (it
    /// may be saving under another name), and when the tab that wrote is gone (closing it
    /// could leave no tab); saving it asks first, as another tab wrote the file. Whatever
    /// stays, undoing back to its old text no longer makes it clean.
    fn settle_other_tabs_of(
        &mut self,
        id: &str,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = path_key(path);
        let may_close = self.index_of(id).is_some() && self.native_dialogs.get() == 0;
        let mut stale = Vec::new();
        for index in 0..self.tabs.len() {
            let tab = &self.tabs[index];
            if tab.id == id || tab.path.as_deref().map(path_key).as_deref() != Some(&key) {
                continue;
            }
            // Text the IME is still converting does not make the tab unsaved by itself.
            self.finish_composing(index, window, cx);
            let tab = &self.tabs[index];
            if may_close && !tab.dirty && tab.writing.get() == 0 {
                stale.push(tab.id.clone());
            } else {
                tab.body.forget_saved(cx);
            }
        }
        for stale in stale {
            self.remove_tab(&stale, window, cx);
        }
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

/// Whether the tab `tab` may replace the file at `path` now. `last_write` is the last write
/// of this file by this memoR.
fn may_replace(
    path: &Path,
    expect: Expect,
    tab: &str,
    last_write: Option<&LastWrite>,
) -> Result<(), SaveError> {
    match expect {
        Expect::Anything => Ok(()),
        Expect::Stamp { stamp, since } => match document::verify(path, &stamp) {
            Ok(DiskState::Same(_) | DiskState::Missing) => Ok(()),
            // A save of this tab numbered after its stamp was taken (one queued before this
            // one) is not another program's doing. A save of another tab is asked about like
            // one: it holds that tab's text, which replacing it would lose.
            Ok(DiskState::Changed(now, _))
                if last_write.is_some_and(|last| {
                    last.serial > since && last.tab == tab && last.stamp.same_bytes(&now)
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

/// Why a save did not happen: the file is being renamed or moved to the Recycle Bin.
fn file_op_notice(path: &Path) -> Notice {
    Notice::error(format!(
        "「{}」は名前を変更中か、ごみ箱へ移動中のため、保存しませんでした。",
        file_label(path)
    ))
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

/// Whether `path` is `ancestor` or lies inside it, compared as Windows compares paths.
pub(super) fn is_within(path: &Path, ancestor: &Path) -> bool {
    is_within_key(&path_key(path), ancestor)
}

/// [`is_within`] for a path already made into a [`path_key`].
pub(super) fn is_within_key(key: &str, ancestor: &Path) -> bool {
    let ancestor = path_key(ancestor);
    let ancestor = ancestor.trim_end_matches('\\');
    key.strip_prefix(ancestor)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
}

/// Where `path` is once `old` has been renamed to `new`: `new` itself, or the same place
/// inside it. `None` when `path` is not within `old`.
pub(super) fn rebase(path: &Path, old: &Path, new: &Path) -> Option<PathBuf> {
    let key = path_key(path);
    if !is_within_key(&key, old) {
        return None;
    }
    let old_key = path_key(old);
    let below = key[old_key.trim_end_matches('\\').len()..]
        .split('\\')
        .filter(|part| !part.is_empty())
        .count();
    let components: Vec<_> = path.components().collect();
    let tail: PathBuf = components[components.len() - below..].iter().collect();
    Some(if below == 0 {
        new.to_path_buf()
    } else {
        new.join(tail)
    })
}

/// [`rebase`] for a [`path_key`], giving the key of where it is now.
pub(super) fn rebase_key(key: &str, old: &Path, new: &Path) -> Option<String> {
    if !is_within_key(key, old) {
        return None;
    }
    let old_key = path_key(old);
    let rest = &key[old_key.trim_end_matches('\\').len()..];
    Some(format!("{}{rest}", path_key(new).trim_end_matches('\\')))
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

    fn written(serial: u64, tab: &str, stamp: FileStamp) -> LastWrite {
        LastWrite {
            serial,
            tab: tab.to_string(),
            stamp,
        }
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
        assert!(may_replace(&path, expect, "t", None).is_ok());
        std::fs::write(&path, b"theirs").unwrap();
        let theirs = stamp_of(&path);
        assert!(matches!(
            may_replace(&path, expect, "t", None),
            Err(SaveError::Changed(now)) if now.same_bytes(&theirs)
        ));
        // Agreeing to overwrite one version does not cover the next one.
        let approved = Expect::Stamp {
            stamp: theirs,
            since: 0,
        };
        assert!(may_replace(&path, approved, "t", None).is_ok());
        std::fs::write(&path, b"theirs again").unwrap();
        assert!(matches!(
            may_replace(&path, approved, "t", None),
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
        assert!(may_replace(&path, queued, "t", Some(&written(1, "t", a))).is_ok());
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
            may_replace(&path, b, "t", Some(&written(1, "t", a))),
            Err(SaveError::Changed(_))
        ));
    }

    #[test]
    fn a_write_of_another_tab_is_asked_about() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        // Tab y read the file; tab x then saved its own text over it ("Save As").
        let y = Expect::Stamp {
            stamp: document::write_atomic(&path, b"y's text").unwrap(),
            since: 0,
        };
        let x = document::write_atomic(&path, b"x's text").unwrap();
        assert!(matches!(
            may_replace(&path, y, "y", Some(&written(1, "x", x))),
            Err(SaveError::Changed(_))
        ));
        assert!(may_replace(&path, y, "y", Some(&written(1, "y", x))).is_ok());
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
        assert!(may_replace(&path, expect, "t", None).is_ok());
        std::fs::write(&path, b"restored by a sync client").unwrap();
        assert!(matches!(
            may_replace(&path, expect, "t", None),
            Err(SaveError::Changed(_))
        ));
    }

    #[test]
    fn a_tab_that_does_not_know_its_file_asks_before_replacing_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        assert!(may_replace(&path, Expect::Unknown, "t", None).is_ok());
        std::fs::write(&path, b"there").unwrap();
        assert!(matches!(
            may_replace(&path, Expect::Unknown, "t", None),
            Err(SaveError::Unknown(_))
        ));
        assert!(may_replace(&path, Expect::Anything, "t", None).is_ok());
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
            may_replace(&path, expect, "t", None),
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
    fn items_inside_a_renamed_folder_follow_it() {
        let old = Path::new(r"C:\v\Notes");
        let new = Path::new(r"C:\v\メモ");
        assert!(is_within(Path::new(r"c:\V\notes\a.md"), old));
        assert!(is_within(old, old));
        assert!(!is_within(Path::new(r"C:\v\Notes2\a.md"), old));
        assert_eq!(
            rebase(Path::new(r"C:\v\notes\2026\a.md"), old, new),
            Some(PathBuf::from(r"C:\v\メモ\2026\a.md"))
        );
        assert_eq!(rebase(old, old, new), Some(new.to_path_buf()));
        assert_eq!(rebase(Path::new(r"C:\v\Notes2"), old, new), None);
        assert_eq!(
            rebase_key(r"c:\v\notes\2026", old, new).as_deref(),
            Some(r"c:\v\メモ\2026")
        );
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
