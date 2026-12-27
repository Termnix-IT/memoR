//! Opening, switching, loading and closing tabs.

use super::files::{SaveAnswer, ask_to_save};
use super::*;
use crate::TabBody as BootBody;
use crate::document::{self, Decoded};
use crate::session::SessionFile;
use editor::EditorEvent;
use files::path_key;
use preview::PreviewEvent;

/// How often a tab waiting to close looks whether its file has been written.
const WRITING_POLL: Duration = Duration::from_millis(30);

impl MemorWindow {
    fn new_tab_id(&mut self) -> String {
        let millis = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or_default();
        // A clock set back could repeat a restored tab's id.
        loop {
            self.next_tab_serial += 1;
            let id = format!("{millis:x}-{:x}", self.next_tab_serial);
            if self.index_of(&id).is_none() {
                return id;
            }
        }
    }

    pub(super) fn index_of(&self, id: &str) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    pub(super) fn index_of_path(&self, path: &Path) -> Option<usize> {
        let wanted = path_key(path);
        self.tabs
            .iter()
            .position(|tab| tab.path.as_deref().map(path_key).as_deref() == Some(&wanted))
    }

    /// `path` is the tab's file, if it has one. `text` is taken to be what the file holds (or,
    /// for an untitled tab, the text of a clean tab); see [`Body::forget_saved`].
    pub(super) fn ready_body(
        &mut self,
        id: &str,
        path: Option<&Path>,
        text: &str,
        cursor: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Body {
        let soft_wrap = self.config.editor.soft_wrap;
        let markdown = path.is_some_and(markdown::is_markdown);
        let editor = cx.new(|cx| Editor::new(text, cursor, soft_wrap, markdown, window, cx));
        let id = id.to_string();
        let subscription = cx.subscribe(
            &editor,
            move |this, _, event: &EditorEvent, cx| match event {
                EditorEvent::Changed => this.on_edited(&id, cx),
                EditorEvent::Escaped => this.hide_find(cx),
                EditorEvent::Refused => this.tell_edit_locked(cx),
            },
        );
        let preview = cx.new(|cx| Preview::new(editor.clone(), cx));
        let on_preview = cx.subscribe(&preview, |this, _, event, cx| match event {
            PreviewEvent::Typed => this.tell_previewing(cx),
            PreviewEvent::LinkRefused => this.tell_link_refused(cx),
            PreviewEvent::LinkUnknown => this.tell_link_unknown(cx),
        });
        Body::Ready {
            editor,
            preview,
            _subscriptions: [subscription, on_preview],
        }
    }

    fn on_edited(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(index) = self.index_of(id) {
            let tab = &mut self.tabs[index];
            tab.version += 1;
            // Undoing back to the text in the file makes the tab clean again.
            tab.dirty = tab
                .editor()
                .is_none_or(|editor| editor.read(cx).differs_from_saved(cx));
            self.schedule_session_save(cx);
            cx.notify();
        }
    }

    pub(super) fn restore(
        &mut self,
        file: SessionFile,
        active_body: Option<BootBody>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        (self.sidebar_open, self.other_sidebar_open) = if self.vault_root.is_some() {
            (file.vault_sidebar_open, file.sidebar_open)
        } else {
            (file.sidebar_open, file.vault_sidebar_open)
        };
        // Before any editor is made below, so each takes the recorded wrapping.
        if let Some(soft_wrap) = file.soft_wrap {
            // Earlier versions kept what Alt+Z chose here: it moves to config.toml. If that
            // could not be read, it stays until the next change is saved and goes along with
            // it, as saving now would set the file aside unasked.
            self.wrap_in_session = true;
            if self.config_broken {
                self.config.editor.soft_wrap = soft_wrap;
                self.unsaved_config.push(Change::SoftWrap(soft_wrap));
            } else if soft_wrap == self.config.editor.soft_wrap {
                self.wrap_in_session = false;
            } else {
                self.change_config(Change::SoftWrap(soft_wrap), window, cx);
            }
        }
        if let Some(zoom) = file.zoom {
            Theme::global_mut(cx).zoom = crate::theme::zoom::clamp(zoom);
        }
        if let Some(width) = file.sidebar_width {
            self.sidebar_width = super::sidebar::restored_width(width);
        }
        let active = file.active.min(file.tabs.len().saturating_sub(1));
        let mut active_body = active_body;
        let mut dropped = Vec::new();
        let mut lossy = Vec::new();
        for (index, record) in file.tabs.into_iter().enumerate() {
            let mut tab = Tab::new(
                record.id,
                record.path,
                record.encoding,
                record.line_ending,
                Body::Unloaded {
                    from_buffer: record.has_buffer,
                    cursor: record.cursor,
                },
            );
            tab.dirty = record.dirty;
            tab.encoding_picked = record.encoding_picked;
            tab.lossy = record.lossy;
            tab.view = record.view;
            // Only unsaved text keeps the recorded stamp; a clean tab reads its file anew.
            tab.disk = record.disk.filter(|_| record.has_buffer);
            if index == active {
                match active_body.take() {
                    Some(BootBody::Buffer(Ok(text))) => {
                        let body = self.ready_body(
                            &tab.id,
                            tab.path.as_deref(),
                            &text,
                            record.cursor,
                            window,
                            cx,
                        );
                        tab.set_body(body, cx);
                        // Unsaved text is not what the file holds. An untitled tab with text
                        // has it to lose, even if the session was cut off before recording
                        // that it changed.
                        tab.dirty |= tab.path.is_none() && !text.is_empty();
                        if tab.dirty {
                            tab.body.forget_saved(cx);
                        }
                    }
                    Some(BootBody::Buffer(Err(_))) => tab.body = Body::Unreadable,
                    Some(BootBody::File(Ok(decoded))) => {
                        tab.take_format(&decoded, self.save_serial);
                        if decoded.lossy {
                            lossy.push((tab.path.clone().unwrap_or_default(), tab.encoding));
                        }
                        let body = self.ready_body(
                            &tab.id,
                            tab.path.as_deref(),
                            &decoded.text,
                            record.cursor,
                            window,
                            cx,
                        );
                        tab.set_body(body, cx);
                    }
                    Some(BootBody::File(Err(error))) => {
                        // A clean file tab whose file is gone or changed into something
                        // unreadable: nothing unsaved is lost by dropping it.
                        dropped.push((tab.path.clone().unwrap_or_default(), error));
                        continue;
                    }
                    None => {}
                }
            }
            self.tabs.push(tab);
        }
        self.active = active.min(self.tabs.len().saturating_sub(1));
        for (path, error) in dropped {
            self.show_open_error(&path, &error, cx);
        }
        for (path, encoding) in lossy {
            self.show_lossy_notice(&path, encoding, cx);
        }
    }

    pub(super) fn push_untitled(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.new_tab_id();
        let body = self.ready_body(&id, None, "", 0, window, cx);
        let insert_at = if self.tabs.is_empty() {
            0
        } else {
            self.active + 1
        };
        let line_ending = self.config.editor.default_line_ending;
        self.tabs.insert(
            insert_at,
            Tab::new(id, None, Encoding::Utf8, line_ending, body),
        );
        self.active = insert_at;
    }

    /// Opens a file that was just read. Reuses the active tab if it is an empty untitled one,
    /// the way Notepad replaces its blank document.
    /// `behind` adds the tab last and leaves the selected one selected.
    pub(super) fn add_file_tab(
        &mut self,
        path: PathBuf,
        decoded: Decoded,
        behind: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(index) = self.index_of_path(&path) {
            if !behind {
                self.active = index;
            }
            return;
        }
        self.last_dir = path.parent().map(Path::to_path_buf);
        if decoded.lossy {
            self.show_lossy_notice(&path, decoded.encoding, cx);
        }
        let id = self.new_tab_id();
        let body = self.ready_body(&id, Some(&path), &decoded.text, 0, window, cx);
        let mut tab = Tab::new(id, Some(path), decoded.encoding, decoded.line_ending, body);
        tab.take_format(&decoded, self.save_serial);
        if behind {
            self.tabs.push(tab);
            return;
        }
        let reuse = self.tabs.get(self.active).is_some_and(|tab| {
            tab.path.is_none()
                && !tab.dirty
                && tab
                    .editor()
                    .is_some_and(|editor| editor.read(cx).is_empty(cx))
        });
        if reuse {
            self.tabs[self.active] = tab;
        } else {
            let insert_at = if self.tabs.is_empty() {
                0
            } else {
                self.active + 1
            };
            self.tabs.insert(insert_at, tab);
            self.active = insert_at;
        }
    }

    pub(super) fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        self.active = index;
        self.drop_view_notice();
        self.pick_serial += 1;
        self.tab_scroll.scroll_to_item(index);
        self.start_loading(index, window, cx);
        self.focus_active(window, cx);
        self.reveal_pending_spot(window, cx);
        self.sync_tree(cx);
        cx.notify();
    }

    pub(super) fn focus_active(&self, window: &mut Window, cx: &mut App) {
        // A confirmation dialog keeps the keys until it is answered, when GPUI hands them
        // back. A file that finishes loading meanwhile must not take them from it.
        if window.has_active_prompt() {
            return;
        }
        let tab = self.tabs.get(self.active);
        if let Some(preview) = tab.and_then(Tab::previewed).cloned() {
            preview.update(cx, |preview, cx| preview.focus(window, cx));
            return;
        }
        match tab.and_then(Tab::editor).cloned() {
            Some(editor) => editor.update(cx, |editor, cx| editor.focus(window, cx)),
            // Keep key bindings working while the tab loads.
            None => self.focus_handle.focus(window, cx),
        }
    }

    /// Starts reading a restored tab's text, unless it is read already or being read.
    fn start_loading(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        if let Body::Unloaded {
            from_buffer,
            cursor,
        } = tab.body
        {
            tab.body = Body::Loading {
                from_buffer,
                cursor,
            };
            let id = tab.id.clone();
            self.load_tab(id, window, cx);
        }
    }

    /// Reads a restored tab's text on a background thread, the first time it is shown.
    fn load_tab(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.index_of(&id) else {
            return;
        };
        let tab = &self.tabs[index];
        let Body::Loading {
            from_buffer,
            cursor,
        } = tab.body
        else {
            return;
        };
        let store = self.store.clone();
        let path = tab.path.clone();
        let encoding = tab.read_encoding();
        let default_line_ending = self.config.editor.default_line_ending;
        let buffer_id = id.clone();
        let read = cx.background_spawn(async move {
            match (from_buffer, path) {
                (true, _) => BootBody::Buffer(match store {
                    Some(store) => store.read_buffer(&buffer_id),
                    None => Err(std::io::Error::other("no session")),
                }),
                (false, Some(path)) => {
                    BootBody::File(document::read_file(&path, encoding, default_line_ending))
                }
                (false, None) => BootBody::Buffer(Ok(String::new())),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let body = read.await;
            this.update_in(cx, |this, window, cx| {
                this.finish_load(&id, body, cursor, window, cx)
            })
            .ok();
        })
        .detach();
    }

    fn finish_load(
        &mut self,
        id: &str,
        body: BootBody,
        cursor: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.index_of(id) else {
            return;
        };
        if !matches!(self.tabs[index].body, Body::Loading { .. }) {
            return;
        }
        let path = self.tabs[index].path.clone();
        match body {
            BootBody::Buffer(Ok(text)) => {
                let body = self.ready_body(id, path.as_deref(), &text, cursor, window, cx);
                let tab = &mut self.tabs[index];
                tab.set_body(body, cx);
                // Unsaved text is not what the file holds. An untitled tab with text has it to
                // lose, even if the session was cut off before recording that it changed.
                tab.dirty |= tab.path.is_none() && !text.is_empty();
                if tab.dirty {
                    tab.body.forget_saved(cx);
                }
            }
            BootBody::Buffer(Err(_)) => self.tabs[index].body = Body::Unreadable,
            BootBody::File(Ok(decoded)) => {
                let body = self.ready_body(id, path.as_deref(), &decoded.text, cursor, window, cx);
                let tab = &mut self.tabs[index];
                tab.take_format(&decoded, self.save_serial);
                tab.set_body(body, cx);
                if decoded.lossy {
                    let encoding = tab.encoding;
                    self.show_lossy_notice(path.as_deref().unwrap_or(Path::new("")), encoding, cx);
                }
            }
            BootBody::File(Err(error)) => {
                // A clean file tab whose file is gone: nothing unsaved is lost by closing it.
                // Selecting the next tab focuses its text; give the focus back if the user had
                // put it somewhere, such as in the tree, while the file was being read.
                let focused = window
                    .focused(cx)
                    .filter(|focused| *focused != self.focus_handle);
                let tab = self.tabs.remove(index);
                self.show_open_error(tab.path.as_deref().unwrap_or(Path::new("")), &error, cx);
                if self.tabs.is_empty() {
                    self.push_untitled(window, cx);
                    self.activate(self.active, window, cx);
                    self.save_session_now(cx);
                } else {
                    self.after_tab_removed(index, window, cx);
                }
                if let Some(focused) = focused {
                    focused.focus(window, cx);
                }
                return;
            }
        }
        // The window held the keys while the tab loaded; leave them where the user has put
        // them since, such as in the tree. Moving to a search result takes the keys, so a
        // line found earlier is let go then.
        if index == self.active {
            if self.focus_handle.is_focused(window) || window.focused(cx).is_none() {
                self.focus_active(window, cx);
                self.reveal_pending_spot(window, cx);
            } else {
                self.pending_spot = None;
            }
        }
        if std::mem::take(&mut self.tabs[index].close_requested) {
            self.request_close_tab(index, window, cx);
        }
        cx.notify();
    }

    /// Moves the tab `id` into the gap `slot` of the tab bar, where it was dropped. The selected
    /// tab stays selected. Nothing moves if the tab was closed during the drag.
    pub(super) fn move_tab(&mut self, id: &str, slot: usize, cx: &mut Context<Self>) {
        self.tab_drop = None;
        cx.notify();
        let Some(from) = self.index_of(id) else {
            return;
        };
        let slot = slot.min(self.tabs.len());
        let Some(to) = (TabDrop { from, slot }).destination() else {
            return;
        };
        let active = self.tabs[self.active].id.clone();
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = self.index_of(&active).unwrap_or(0);
        self.tab_scroll.scroll_to_item(to);
        self.schedule_session_save(cx);
    }

    pub(super) fn select_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index != self.active {
            self.activate(index, window, cx);
            self.schedule_session_save(cx);
        }
    }

    pub(super) fn new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        self.push_untitled(window, cx);
        self.activate(self.active, window, cx);
        self.save_session_now(cx);
    }

    pub(super) fn next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.tabs.len();
        if count > 1 {
            self.select_tab((self.active + 1) % count, window, cx);
        }
    }

    pub(super) fn previous_tab(
        &mut self,
        _: &PreviousTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = self.tabs.len();
        if count > 1 {
            self.select_tab((self.active + count - 1) % count, window, cx);
        }
    }

    pub(super) fn select_tab_at(
        &mut self,
        action: &SelectTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let last = self.tabs.len().saturating_sub(1);
        // Ctrl+9 is the last tab; a number past the last one selects nothing.
        let index = if action.0 == usize::MAX {
            last
        } else {
            action.0
        };
        if index <= last {
            self.select_tab(index, window, cx);
        }
    }

    /// Ctrl+Shift+T: opens the file whose tab was closed last. One opened again since is
    /// passed over.
    pub(super) fn reopen_tab(
        &mut self,
        _: &ReopenTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        while let Some(path) = self.closed_tabs.pop() {
            if self.index_of_path(&path).is_none() {
                self.open_paths(vec![path], window, cx);
                return;
            }
        }
    }

    pub(super) fn close_active_tab(
        &mut self,
        _: &CloseTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_close_tab(self.active, window, cx);
    }

    /// Closes the tabs whose index `which` picks, leaving those with unsaved text open: one
    /// question after another about tabs out of view would be easy to answer wrongly.
    pub(super) fn close_tabs(
        &mut self,
        which: impl Fn(usize) -> bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picked = (self.tabs.iter().enumerate()).filter(|(index, _)| which(*index));
        let picked: Vec<String> = picked.map(|(_, tab)| tab.id.clone()).collect();
        for id in picked {
            self.close_clean_tab(id, window, cx);
        }
    }

    /// Closes one of several tabs closed at once. A check or a save still running may leave it
    /// unsaved, so what becomes of it is decided when that ends.
    pub(super) fn close_clean_tab(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.index_of(&id) else {
            return;
        };
        // A tab stays marked unsaved until its text is written.
        if self.tabs[index].writing.get() > 0 {
            self.once_written(index, window, cx, move |this, window, cx| {
                this.close_clean_tab(id, window, cx);
            });
            return;
        }
        self.finish_composing(index, window, cx);
        let tab = &self.tabs[index];
        if tab.dirty || matches!(tab.body, Body::Unreadable) {
            // A failure, such as of the save waited for, says why the tab is still there.
            if !self.notice.as_ref().is_some_and(Notice::is_error) {
                self.show_notice(
                    Notice::info("未保存の変更があるタブは、閉じずに残しました。"),
                    cx,
                );
            }
        } else if self.waits_for_check(tab) {
            self.after_check.push(AfterCheck::SettleTab(id));
        } else {
            self.request_close_tab(index, window, cx);
        }
    }

    /// Calls `then` once the saves writing the tab's file are done, and any question they or
    /// another tab ask is answered. A tab already waiting is left to wait as it was asked to.
    fn once_written(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let tab = &mut self.tabs[index];
        if std::mem::replace(&mut tab.close_waits, true) {
            return;
        }
        let (id, writing) = (tab.id.clone(), tab.writing.clone());
        cx.spawn_in(window, async move |this, cx| {
            // Twice in a row, as an answer may set the save writing again a moment later.
            let mut quiet = 0;
            while quiet < 2 {
                cx.background_executor().timer(WRITING_POLL).await;
                let Ok(asking) = cx.update(|window, _| window.has_active_prompt()) else {
                    return;
                };
                quiet = if asking || writing.get() > 0 {
                    0
                } else {
                    quiet + 1
                };
            }
            this.update_in(cx, |this, window, cx| {
                if let Some(index) = this.index_of(&id) {
                    this.tabs[index].close_waits = false;
                    then(this, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Closes a tab, asking first if it has unsaved changes.
    pub(super) fn request_close_tab(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        let (id, title) = (tab.id.clone(), tab.title());
        if matches!(tab.body, Body::Unreadable) {
            self.close_unreadable_tab(id, window, cx);
            return;
        }
        if tab.writing.get() > 0 {
            // The save may find the file changed by another program, which would leave this
            // text only in the tab. The tab may also be on its way to another file, and
            // saving it again now would write to the old one.
            self.once_written(index, window, cx, move |this, window, cx| {
                if let Some(index) = this.index_of(&id) {
                    this.request_close_tab(index, window, cx);
                }
            });
            return;
        }
        if self.waits_for_check(tab) {
            // Closed when the check ends, by then knowing whether the file is still there:
            // if not, the tab has become unsaved and closing it asks first.
            let waiting =
                |after: &AfterCheck| matches!(after, AfterCheck::CloseTab(other) if *other == id);
            if !self.after_check.iter().any(waiting) {
                self.after_check.push(AfterCheck::CloseTab(id));
            }
            return;
        }
        self.finish_composing(index, window, cx);
        let tab = &mut self.tabs[index];
        let loaded = !matches!(tab.body, Body::Unloaded { .. } | Body::Loading { .. });
        // An untitled tab's text may turn out not to be empty once loaded, which makes it
        // unsaved, so it is not closed unseen.
        if !tab.dirty && (loaded || tab.path.is_some()) {
            self.remove_tab(&id, window, cx);
            return;
        }
        if !loaded {
            // Ask once the text is loaded, so that "save" has something to write. An untitled
            // tab recorded clean is read where it is: it is shown only if it has text to ask
            // about.
            tab.close_requested = true;
            if tab.dirty {
                self.activate(index, window, cx);
            } else {
                self.start_loading(index, window, cx);
            }
            return;
        }
        if index != self.active {
            self.activate(index, window, cx);
        }
        let ask = ask_to_save(&title, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(answer) = ask.await else {
                return;
            };
            let close = match answer {
                SaveAnswer::Save => {
                    let Ok(saving) = this
                        .update_in(cx, |this, window, cx| this.save_tab(&id, false, window, cx))
                    else {
                        return;
                    };
                    saving.await
                }
                SaveAnswer::Discard => true,
                SaveAnswer::Cancel => false,
            };
            if close {
                this.update_in(cx, |this, window, cx| {
                    // Text typed while the file was being written is not in it; keep the tab.
                    let edited = this
                        .index_of(&id)
                        .is_some_and(|index| this.tabs[index].dirty);
                    if matches!(answer, SaveAnswer::Discard) || !edited {
                        this.remove_tab(&id, window, cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    /// A tab whose saved text could not be read has nothing to save. Its buffer file is
    /// renamed first so that closing the tab does not delete it.
    fn close_unreadable_tab(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let title = self
            .index_of(&id)
            .map(|index| self.tabs[index].title())
            .unwrap_or_default();
        let Some(store) = self.store.clone() else {
            self.remove_tab(&id, window, cx);
            return;
        };
        let buffer_id = id.clone();
        let kept = cx.background_spawn(async move { store.keep_unreadable_buffer(&buffer_id) });
        cx.spawn_in(window, async move |this, cx| {
            let kept = kept.await;
            this.update_in(cx, |this, window, cx| match kept {
                Ok(()) => this.remove_tab(&id, window, cx),
                Err(_) => this.show_notice(
                    Notice::error(format!("「{title}」を閉じられませんでした。")),
                    cx,
                ),
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn remove_tab(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.index_of(id) else {
            return;
        };
        if let Some(path) = self.tabs.remove(index).path {
            self.closed_tabs.push(path);
            if self.closed_tabs.len() > CLOSED_TABS_KEPT {
                self.closed_tabs.remove(0);
            }
        }
        if self.tabs.is_empty() {
            // Closing the last tab closes the window, as in browsers. The blank tab keeps the
            // window usable if closing is cancelled, and is what the next launch restores.
            self.push_untitled(window, cx);
            self.activate(self.active, window, cx);
            self.close_window(window, cx);
            return;
        }
        self.after_tab_removed(index, window, cx);
    }

    /// Types in what the IME is still converting in the tab, so that closing it does not
    /// drop that text unasked. `dirty` is brought up to date at once: the edit's `Changed`
    /// comes only after the caller has decided.
    pub(super) fn finish_composing(&mut self, index: usize, window: &mut Window, cx: &mut App) {
        let Some(editor) = self.tabs.get(index).and_then(Tab::editor).cloned() else {
            return;
        };
        if editor.update(cx, |editor, cx| editor.finish_composing(window, cx)) {
            self.tabs[index].dirty = editor.read(cx).differs_from_saved(cx);
        }
    }

    /// Selects the tab that took the removed one's place (or the new last tab).
    fn after_tab_removed(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index < self.active || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.activate(self.active, window, cx);
        self.save_session_now(cx);
    }
}
