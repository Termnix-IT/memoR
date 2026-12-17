//! Opening and saving files, and the dialog that asks whether to save.

use std::sync::PoisonError;

use gpui::{PathPromptOptions, PromptButton, PromptLevel};

use super::*;
use crate::document::{self, Encoding, Unencodable};
use crate::markdown;

impl MemorWindow {
    pub(super) fn open_file(&mut self, _: &OpenFile, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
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
    /// encoding cannot hold some of the text.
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
                (None, Some(picked)) => match picked.await {
                    Ok(Ok(Some(path))) => path,
                    _ => return false,
                },
                (None, None) => return false,
            };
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
            let outcome = loop {
                // Take the text only now, so that it includes anything typed before a dialog.
                let Ok(Some((text, version, serial, format, writing))) =
                    this.update(cx, |this, cx| {
                        let index = this.current_tab(&id, generation)?;
                        let text = this.tabs[index].editor()?.read(cx).text(cx);
                        this.save_serial += 1;
                        let tab = &mut this.tabs[index];
                        tab.last_save = this.save_serial;
                        Some((
                            text,
                            tab.version,
                            this.save_serial,
                            (target.unwrap_or(tab.encoding), tab.line_ending),
                            Writing::start(&tab.writing),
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
                        let mut written =
                            written_files.lock().unwrap_or_else(PoisonError::into_inner);
                        if written.get(&key).is_some_and(|&last| last > serial) {
                            // Text taken later has been written to this file already.
                            return Ok(false);
                        }
                        document::write_atomic(&write_path, &bytes).map_err(SaveError::Io)?;
                        written.insert(key, serial);
                        Ok(true)
                    })
                    .await;
                drop(writing);
                let missing = match result {
                    Err(SaveError::Unencodable(missing)) => missing,
                    Ok(written) => break Ok((version, serial, written, format.0)),
                    Err(SaveError::Io(error)) => break Err(error),
                };
                let Ok(Some(ask)) = this.update_in(cx, |this, window, cx| {
                    let tab = &this.tabs[this.current_tab(&id, generation)?];
                    Some(ask_to_save_as_utf8(tab, format.0, &missing, window, cx))
                }) else {
                    return false;
                };
                if !ask.await {
                    return false;
                }
                target = Some(Encoding::Utf8);
            };
            this.update_in(cx, |this, window, cx| match outcome {
                Ok((version, serial, written, encoding)) => {
                    this.last_dir = path.parent().map(Path::to_path_buf);
                    // A later save of this tab owns its state, and text read from the file
                    // since is not what was written.
                    let Some(index) = this
                        .current_tab(&id, generation)
                        .filter(|&index| this.tabs[index].last_save == serial)
                    else {
                        return written;
                    };
                    if !written {
                        // Another tab wrote newer text to this file first. This tab's text is
                        // not in the file, so it keeps its changes.
                        return false;
                    }
                    let tab = &mut this.tabs[index];
                    tab.path = Some(path.clone());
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
    Io(std::io::Error),
}

/// Counts a save as writing a tab's file for as long as it lives.
struct Writing(Rc<Cell<usize>>);

impl Writing {
    fn start(count: &Rc<Cell<usize>>) -> Self {
        count.set(count.get() + 1);
        Self(count.clone())
    }
}

impl Drop for Writing {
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
