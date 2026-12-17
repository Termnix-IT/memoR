//! Opening and saving files, and the dialog that asks whether to save.

use std::sync::PoisonError;

use gpui::{PathPromptOptions, PromptButton, PromptLevel};

use super::*;
use crate::{document, markdown};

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
                        document::read_file(&read_path, default_line_ending)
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
    pub(super) fn save_tab(
        &mut self,
        id: &str,
        save_as: bool,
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
        cx.spawn_in(window, async move |this, cx| {
            let path = match (known_path, new_path) {
                (Some(path), _) => path,
                (None, Some(picked)) => match picked.await {
                    Ok(Ok(Some(path))) => path,
                    _ => return false,
                },
                (None, None) => return false,
            };
            // Take the text only now, so that it includes anything typed before the dialog.
            let Ok(Some((text, version, request, bom, line_ending, last_write))) =
                this.update(cx, |this, cx| {
                    let index = this.index_of(&id)?;
                    let text = this.tabs[index].editor()?.read(cx).text(cx);
                    let tab = &mut this.tabs[index];
                    tab.save_requests += 1;
                    Some((
                        text,
                        tab.version,
                        tab.save_requests,
                        tab.bom,
                        tab.line_ending,
                        tab.last_write.clone(),
                    ))
                })
            else {
                return false;
            };
            let key = path_key(&path);
            let write_path = path.clone();
            let written: std::io::Result<()> = cx
                .background_spawn(async move {
                    let mut last = last_write.lock().unwrap_or_else(PoisonError::into_inner);
                    if last.as_ref().is_some_and(|(last_key, last_request)| {
                        *last_key == key && *last_request > request
                    }) {
                        // A later save of this tab to the same file finished first.
                        return Ok(());
                    }
                    document::write_atomic(
                        &write_path,
                        &document::encode(&text, bom, line_ending),
                    )?;
                    *last = Some((key, request));
                    Ok(())
                })
                .await;
            this.update_in(cx, |this, window, cx| match written {
                Ok(()) => {
                    this.last_dir = path.parent().map(Path::to_path_buf);
                    // A later save that has started owns the tab's path and state.
                    let Some(index) = this
                        .index_of(&id)
                        .filter(|&index| this.tabs[index].save_requests == request)
                    else {
                        return true;
                    };
                    let tab = &mut this.tabs[index];
                    tab.path = Some(path.clone());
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
