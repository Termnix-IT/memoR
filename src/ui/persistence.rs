//! Saving the session in the background, and closing the window without losing text.

use std::collections::HashMap;

use gpui::{PromptButton, PromptLevel};

use super::files::{SaveAnswer, ask_to_save};
use super::*;
use crate::session::{BufferContent, SESSION_VERSION, SessionFile, Snapshot, TabRecord};

impl MemorWindow {
    fn snapshot(&mut self, cx: &App) -> Snapshot {
        self.session_seq += 1;
        let vault = self.vault_root.is_some();
        let mut buffers = Vec::new();
        let tabs = self
            .tabs
            .iter()
            .map(|tab| {
                let (cursor, content) = match &tab.body {
                    Body::Ready { editor, .. } => {
                        let editor = editor.read(cx);
                        let content = tab
                            .has_buffer()
                            .then(|| BufferContent::Text(editor.text(cx)));
                        (editor.cursor(cx), content)
                    }
                    Body::Unloaded { cursor, .. } | Body::Loading { cursor, .. } => {
                        (*cursor, tab.has_buffer().then_some(BufferContent::Keep))
                    }
                    Body::Unreadable => (0, Some(BufferContent::Keep)),
                };
                if let Some(content) = content {
                    buffers.push((tab.id.clone(), content));
                }
                TabRecord {
                    id: tab.id.clone(),
                    path: tab.path.clone(),
                    dirty: tab.dirty,
                    has_buffer: tab.has_buffer() || matches!(tab.body, Body::Unreadable),
                    encoding: tab.encoding,
                    encoding_picked: tab.encoding_picked,
                    lossy: tab.lossy,
                    line_ending: tab.line_ending,
                    cursor,
                    disk: tab.disk,
                    view: tab.view,
                }
            })
            .collect();
        Snapshot {
            seq: self.session_seq,
            file: SessionFile {
                version: SESSION_VERSION,
                active: self.active,
                sidebar_open: if vault {
                    self.other_sidebar_open
                } else {
                    self.sidebar_open
                },
                vault_sidebar_open: if vault {
                    self.sidebar_open
                } else {
                    self.other_sidebar_open
                },
                soft_wrap: (self.wrap_in_session).then_some(self.config.editor.soft_wrap),
                zoom: Some(Theme::global(cx).zoom),
                // Whole pixels within the drag's bounds, so the cast loses nothing.
                sidebar_width: Some(f32::from(self.sidebar_width).round() as u16),
                tabs,
            },
            buffers,
        }
    }

    pub(super) fn schedule_session_save(&mut self, cx: &mut Context<Self>) {
        self.session_changes += 1;
        if self.store.is_none() || self.closing {
            return;
        }
        self.pending_session_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SESSION_SAVE_DELAY).await;
            this.update(cx, |this, cx| this.save_session_now(cx)).ok();
        }));
    }

    pub(super) fn save_session_now(&mut self, cx: &mut Context<Self>) {
        self.session_changes += 1;
        if self.closing {
            return;
        }
        let saving = self.write_session(cx);
        cx.spawn(async move |this, cx| {
            if let Some(Err(_)) = saving.await {
                this.update(cx, |this, cx| {
                    this.show_notice(
                        Notice::error("書きかけの内容を一時保存できませんでした。"),
                        cx,
                    )
                })
                .ok();
            }
        })
        .detach();
    }

    /// Writes a snapshot on a background thread. Resolves to `None` without a session.
    fn write_session(&mut self, cx: &mut Context<Self>) -> Task<Option<std::io::Result<()>>> {
        self.pending_session_save = None;
        let Some(store) = self.store.clone() else {
            return Task::ready(None);
        };
        let snapshot = self.snapshot(cx);
        cx.background_spawn(async move { Some(store.save(snapshot)) })
    }

    pub(super) fn should_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.closed {
            return true;
        }
        self.close_window(window, cx);
        false
    }

    /// Saves the session (or, without one, asks about each unsaved tab), then closes.
    pub(super) fn close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        // What is still being typed in the settings counts, and has to reach the disk.
        self.close_settings(window, cx);
        if self.saving_config {
            self.close_after_config = true;
            return;
        }
        // The tabs of an item being renamed or moved to the Recycle Bin are not settled yet.
        if self.renaming.is_some() || self.trashing.is_some() {
            self.close_after_file_op = true;
            return;
        }
        if self.checking {
            // A tab whose file the running check finds gone keeps its text in the session
            // only once the check has marked it unsaved.
            if !self
                .after_check
                .iter()
                .any(|after| matches!(after, AfterCheck::CloseWindow))
            {
                self.after_check.push(AfterCheck::CloseWindow);
            }
            return;
        }
        // Text the IME is still converting goes into the session, or the question to save.
        // Not while the check runs: the text keeps the keyboard then, so another conversion
        // could start before it ends.
        for index in 0..self.tabs.len() {
            self.finish_composing(index, window, cx);
        }
        if self.store.is_some() {
            self.closing = true;
            cx.spawn_in(window, async move |this, cx| {
                let close = loop {
                    let Ok((saving, changes)) = this.update(cx, |this, cx| {
                        (this.write_session(cx), this.session_changes)
                    }) else {
                        return;
                    };
                    if let Some(Err(_)) = saving.await {
                        let answer = cx.prompt(
                            PromptLevel::Critical,
                            "書きかけの内容を一時保存できませんでした。",
                            Some("このまま閉じると、保存していない変更が失われます。"),
                            &[
                                PromptButton::Cancel("閉じない".into()),
                                PromptButton::Other("閉じる".into()),
                            ],
                        );
                        break answer.await == Ok(1);
                    }
                    // Write again if anything changed while the session was being written. Text
                    // the IME has begun to convert since is a change that nothing tells of.
                    match this.update_in(cx, |this, window, cx| {
                        let composing = (this.tabs.iter().filter_map(Tab::editor))
                            .any(|editor| editor.read(cx).is_composing(cx));
                        for index in 0..this.tabs.len() {
                            this.finish_composing(index, window, cx);
                        }
                        !composing && this.session_changes == changes
                    }) {
                        Ok(true) => break true,
                        Ok(false) => continue,
                        Err(_) => return,
                    }
                };
                this.update_in(cx, |this, window, cx| {
                    this.closing = false;
                    if close && !this.open_late_handovers(window, cx) {
                        this.finish_close(window);
                    } else {
                        this.install_on_close = false;
                        this.schedule_session_save(cx);
                    }
                })
                .ok();
            })
            .detach();
        } else {
            self.closing = true;
            cx.spawn_in(window, async move |this, cx| {
                let close = Self::confirm_unsaved_tabs(this.clone(), cx).await;
                this.update_in(cx, |this, window, cx| {
                    this.closing = false;
                    if close && !this.open_late_handovers(window, cx) {
                        this.finish_close(window);
                    } else {
                        this.install_on_close = false;
                    }
                })
                .ok();
            })
            .detach();
        }
    }

    /// Stops taking files from later starts just before the window goes. Files handed over
    /// while it was closing are opened instead, calling the close off: the later start has
    /// exited, trusting them to this window. Returns whether it stays open.
    fn open_late_handovers(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(inbox) = &self.inbox {
            self.handed_over.extend(inbox.shut());
        }
        if self.handed_over.is_empty() {
            return false;
        }
        if let Some(inbox) = &self.inbox {
            inbox.reopen();
        }
        self.open_handed_over(window, cx);
        true
    }

    /// Asks about each tab with unsaved changes. Resolves to `false` if the user cancels.
    /// A tab edited after it was asked about (while saving, say) is asked about again.
    async fn confirm_unsaved_tabs(
        this: gpui::WeakEntity<Self>,
        cx: &mut gpui::AsyncWindowContext,
    ) -> bool {
        // Tabs the user chose not to save, with the version they were asked about.
        let mut discarded: HashMap<String, u64> = HashMap::new();
        loop {
            let Ok(next) = this.update(cx, |this, _| {
                this.tabs
                    .iter()
                    .find(|tab| tab.dirty && discarded.get(&tab.id) != Some(&tab.version))
                    .map(|tab| (tab.id.clone(), tab.version))
            }) else {
                return true;
            };
            let Some((id, version)) = next else {
                return true;
            };
            let Ok(ask) = this.update_in(cx, |this, window, cx| {
                let index = this.index_of(&id)?;
                this.activate(index, window, cx);
                Some(ask_to_save(&this.tabs[index].title(), window, cx))
            }) else {
                return true;
            };
            let Some(ask) = ask else {
                continue;
            };
            match ask.await {
                Ok(SaveAnswer::Save) => {
                    let Ok(saving) = this
                        .update_in(cx, |this, window, cx| this.save_tab(&id, false, window, cx))
                    else {
                        return true;
                    };
                    if !saving.await {
                        return false;
                    }
                }
                Ok(SaveAnswer::Discard) => {
                    discarded.insert(id, version);
                }
                Ok(SaveAnswer::Cancel) | Err(_) => return false,
            }
        }
    }
}
