//! The list that opens from the encoding in the status bar: reopen the file in another
//! encoding, or save it in one.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Pixels,
    PromptButton, PromptLevel, Render, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, prelude::FluentBuilder, px,
};

use super::files::path_key;
use super::title_bar;
use super::{MemorWindow, Notice, file_label, icon};
use crate::assets::icon::CHECK;
use crate::document::{self, Decoded, Encoding};
use crate::theme::{color, size, text};

/// How often reading a file again checks whether a save of it has finished writing.
const WRITE_POLL: Duration = Duration::from_millis(20);

impl MemorWindow {
    /// Opens the encoding list for the active tab, or closes it if it is open.
    pub(super) fn toggle_encoding_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.encoding_menu.is_some() {
            self.close_encoding_menu(window, cx);
            return;
        }
        let Some(tab) = self
            .tabs
            .get(self.active)
            .filter(|tab| tab.editor().is_some())
        else {
            return;
        };
        // The list acts on the tab it was opened for, even if another tab is selected later.
        let id = tab.id.clone();
        let (encoding, can_reopen) = (tab.encoding, tab.path.is_some());
        let anchor = self.encoding_anchor.clone();
        let view = cx.new(|cx| EncodingMenu::new(encoding, can_reopen, anchor, window, cx));
        let subscription =
            cx.subscribe_in(
                &view,
                window,
                move |this, _, event, window, cx| match *event {
                    EncodingMenuEvent::Picked(action, encoding) => {
                        this.close_encoding_menu(window, cx);
                        match action {
                            EncodingAction::Reopen => this.reopen_in(&id, encoding, window, cx),
                            EncodingAction::Save => this.save_in(&id, encoding, window, cx),
                        }
                    }
                    EncodingMenuEvent::Dismissed => this.close_encoding_menu(window, cx),
                },
            );
        self.encoding_menu = Some((view, subscription));
        cx.notify();
    }

    fn close_encoding_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((view, _)) = self.encoding_menu.take() else {
            return;
        };
        // Give focus back to the editor, unless something else has taken it.
        let moved_on = window.focused(cx).is_some() && !view.read(cx).focus.is_focused(window);
        if !moved_on {
            self.focus_active(window, cx);
        }
        cx.notify();
    }

    /// Reads a tab's file again in `encoding`, after asking if that discards changes.
    fn reopen_in(
        &mut self,
        id: &str,
        encoding: Encoding,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.index_of(id).map(|index| &self.tabs[index]) else {
            return;
        };
        let Some(path) = tab.path.clone() else {
            return;
        };
        let ask = tab.dirty.then(|| {
            window.prompt(
                PromptLevel::Warning,
                &format!(
                    "「{}」を{}で開き直しますか？",
                    tab.title(),
                    encoding.label()
                ),
                Some("保存していない変更は失われます。"),
                &[
                    // Not the recommended answer: it throws the changes away.
                    PromptButton::Other("開き直す".into()),
                    PromptButton::Cancel("キャンセル".into()),
                ],
                cx,
            )
        });
        // Typing or saving from here on would be lost, so the reload is then dropped. So it is
        // when a check finds the file gone or changed meanwhile, which may have made the text
        // the only copy. Taken now, with the decision whether to ask, which it stands for.
        let started = (tab.version, tab.last_save, tab.dirty, tab.external);
        let writing = tab.writing.clone();
        let id = id.to_string();
        let default_line_ending = self.config.editor.default_line_ending;
        cx.spawn_in(window, async move |this, cx| {
            if let Some(ask) = ask
                && !matches!(ask.await, Ok(0))
            {
                return;
            }
            // A save still writing the file would land after it is read, and the tab would
            // show the file as it was before.
            while writing.get() > 0 {
                cx.background_executor().timer(WRITE_POLL).await;
            }
            let read_path = path.clone();
            let result = cx
                .background_spawn(async move {
                    document::read_file(&read_path, Some(encoding), default_line_ending)
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                let Some(index) = this.index_of(&id) else {
                    return;
                };
                let tab = &this.tabs[index];
                // Saved, possibly under another name, or edited meanwhile: the read text is
                // not wanted.
                let same_file = tab.path.as_deref().map(path_key) == Some(path_key(&path));
                let now = (tab.version, tab.last_save, tab.dirty, tab.external);
                if !same_file || now != started {
                    return;
                }
                match result {
                    Ok(decoded) => {
                        this.tabs[index].encoding_picked = true;
                        this.reload_tab(index, decoded, true, window, cx);
                    }
                    Err(error) => this.show_open_error(&path, &error, cx),
                }
            })
            .ok();
        })
        .detach();
    }

    /// Replaces a tab's text with its file as just read, keeping the caret where it was. The
    /// new editor takes the focus if the old one had it, or always with `take_focus` (when
    /// the user asked for the reload).
    pub(super) fn reload_tab(
        &mut self,
        index: usize,
        decoded: Decoded,
        take_focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The Ctrl+G box shows the old line count, and would move in the new text.
        if index == self.active {
            self.close_go_to_line(window, cx);
        }
        let tab = &self.tabs[index];
        let (id, path) = (tab.id.clone(), tab.path.clone());
        let cursor = tab
            .editor()
            .map(|editor| editor.read(cx).cursor(cx))
            .unwrap_or(0);
        let had_focus = tab
            .editor()
            .is_some_and(|editor| editor.read(cx).is_focused(window, cx))
            || (tab.previewed()).is_some_and(|preview| preview.read(cx).is_focused(window, cx));
        let body = self.ready_body(&id, path.as_deref(), &decoded.text, cursor, window, cx);
        let tab = &mut self.tabs[index];
        tab.take_format(&decoded, self.save_serial);
        tab.dirty = false;
        tab.version += 1;
        tab.generation += 1;
        tab.set_body(body, cx);
        if decoded.lossy {
            let path = path.unwrap_or_default();
            self.show_lossy_notice(&path, decoded.encoding, cx);
        }
        if index == self.active && (take_focus || had_focus) {
            self.focus_active(window, cx);
        }
        self.save_session_now(cx);
        cx.notify();
    }

    /// Saves a tab in `encoding`, which the tab keeps from then on.
    fn save_in(
        &mut self,
        id: &str,
        encoding: Encoding,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.save_tab_in(id, false, Some(encoding), window, cx)
            .detach();
    }

    /// Says that part of a file did not decode, so it shows as U+FFFD.
    pub(super) fn show_lossy_notice(
        &mut self,
        path: &std::path::Path,
        encoding: Encoding,
        cx: &mut Context<Self>,
    ) {
        let message = format!(
            "「{}」の一部を{}として読めませんでした。",
            file_label(path),
            encoding.label()
        );
        self.show_notice(Notice::error(message), cx);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EncodingAction {
    /// Read the file again in the picked encoding.
    Reopen,
    /// Write the file in the picked encoding.
    Save,
}

impl EncodingAction {
    fn label(self) -> &'static str {
        match self {
            EncodingAction::Reopen => "開き直す",
            EncodingAction::Save => "変えて保存",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            EncodingAction::Reopen => "選んだ文字コードで読み直します。",
            EncodingAction::Save => "選んだ文字コードで保存します。",
        }
    }
}

pub(super) enum EncodingMenuEvent {
    Picked(EncodingAction, Encoding),
    Dismissed,
}

pub(super) struct EncodingMenu {
    focus: FocusHandle,
    /// The tab's encoding, marked with a check.
    current: Encoding,
    /// An untitled tab has no file to read again.
    can_reopen: bool,
    action: EncodingAction,
    /// The row Enter picks.
    selected: Encoding,
    /// Where the status bar drew the encoding; the list opens above it.
    anchor: Rc<Cell<Bounds<Pixels>>>,
    _blur: Subscription,
}

impl EventEmitter<EncodingMenuEvent> for EncodingMenu {}

impl Focusable for EncodingMenu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EncodingMenu {
    fn new(
        current: Encoding,
        can_reopen: bool,
        anchor: Rc<Cell<Bounds<Pixels>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        // Focus moving elsewhere (a shortcut, a click in the editor) closes it.
        let blur = cx.on_blur(&focus, window, |_, _, cx| {
            cx.emit(EncodingMenuEvent::Dismissed)
        });
        let action = if can_reopen {
            EncodingAction::Reopen
        } else {
            EncodingAction::Save
        };
        Self {
            focus,
            current,
            can_reopen,
            action,
            selected: row_for(action, current),
            anchor,
            _blur: blur,
        }
    }

    fn set_action(&mut self, action: EncodingAction, cx: &mut Context<Self>) {
        if action == EncodingAction::Reopen && !self.can_reopen {
            return;
        }
        self.action = action;
        self.selected = row_for(action, self.selected);
        cx.notify();
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let rows = rows(self.action);
        let at = rows
            .iter()
            .position(|&row| row == self.selected)
            .unwrap_or(0);
        let next = if forward {
            (at + 1).min(rows.len() - 1)
        } else {
            at.saturating_sub(1)
        };
        self.selected = rows[next];
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = &keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform {
            return;
        }
        match keystroke.key.as_str() {
            "up" => self.step(false, cx),
            "down" => self.step(true, cx),
            "enter" | "space" => cx.emit(EncodingMenuEvent::Picked(self.action, self.selected)),
            "escape" => cx.emit(EncodingMenuEvent::Dismissed),
            "tab" | "left" | "right" => {
                let other = match self.action {
                    EncodingAction::Reopen => EncodingAction::Save,
                    EncodingAction::Save => EncodingAction::Reopen,
                };
                self.set_action(other, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn action_switch(&self, cx: &mut Context<Self>) -> AnyElement {
        let segments = [EncodingAction::Reopen, EncodingAction::Save].map(|action| {
            let on = self.action == action;
            let enabled = action == EncodingAction::Save || self.can_reopen;
            div()
                .id(action.label())
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .rounded(size::BUTTON_RADIUS)
                .map(|segment| {
                    if on {
                        // With a hover style, as in the settings: without one, the text stays
                        // lit once the other answer is picked.
                        segment
                            .bg(color::selected_bg())
                            .text_color(color::text())
                            .hover(|segment| segment.bg(color::selected_bg()))
                    } else if enabled {
                        segment
                            .text_color(color::text_muted())
                            .cursor_pointer()
                            .hover(|segment| {
                                segment.bg(color::hover_bg()).text_color(color::text())
                            })
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.set_action(action, cx)),
                            )
                    } else {
                        segment.text_color(color::text_disabled())
                    }
                })
                .child(action.label())
        });
        // One frame around both answers, so they read as a choice between two.
        div()
            .h(size::MENU_ROW_HEIGHT)
            .p(size::SEGMENT_INSET)
            .flex()
            .gap(size::SEGMENT_INSET)
            .border_1()
            .border_color(color::popup_border())
            .rounded(size::BUTTON_RADIUS + size::SEGMENT_INSET)
            .children(segments)
            .into_any_element()
    }

    fn row(&self, encoding: Encoding, cx: &mut Context<Self>) -> AnyElement {
        let checked = row_for(self.action, self.current) == encoding;
        div()
            .id(encoding.label())
            .h(size::MENU_ROW_HEIGHT)
            .px(size::MENU_ROW_PADDING_X)
            .flex()
            .items_center()
            .gap(size::MENU_CHECK_GAP)
            .rounded(size::BUTTON_RADIUS)
            .cursor_pointer()
            .when(encoding == self.selected, |row| {
                row.bg(color::selected_bg())
            })
            // The pointer moves the highlight, so only one row is lit: the one Enter picks.
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered && this.selected != encoding {
                    this.selected = encoding;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.emit(EncodingMenuEvent::Picked(this.action, encoding))
            }))
            .child(div().flex_none().size(size::ICON).when(checked, |mark| {
                mark.child(icon(CHECK, size::ICON).text_color(color::accent()))
            }))
            .child(encoding.label())
            .into_any_element()
    }
}

/// The encodings the list offers for `action`. Reopening as UTF-8 keeps a BOM the file has,
/// so UTF-8 with a BOM is listed for saving only.
fn rows(action: EncodingAction) -> Vec<Encoding> {
    Encoding::ALL
        .into_iter()
        .filter(|encoding| action == EncodingAction::Save || encoding.reopenable())
        .collect()
}

/// The row that stands for `encoding` in the list for `action`.
fn row_for(action: EncodingAction, encoding: Encoding) -> Encoding {
    if action == EncodingAction::Reopen && !encoding.reopenable() {
        Encoding::Utf8
    } else {
        encoding
    }
}

impl Render for EncodingMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The list's right edge lines up with the status bar item, just above it.
        let anchor = self.anchor.get();
        let viewport = window.viewport_size();
        let right = (viewport.width - anchor.right()).max(px(0.));
        let bottom = viewport.height - anchor.top() + size::MENU_OFFSET;
        let rows: Vec<_> = rows(self.action)
            .into_iter()
            .map(|encoding| self.row(encoding, cx))
            .collect();
        // A transparent layer over the window; a click outside the list closes it.
        div()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(EncodingMenuEvent::Dismissed)),
            )
            .child(
                div()
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::on_key_down))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .absolute()
                    .right(right)
                    .bottom(bottom)
                    .w(size::MENU_WIDTH)
                    .p(size::MENU_PADDING)
                    .flex()
                    .flex_col()
                    .bg(color::popup_bg())
                    .border_1()
                    .border_color(color::popup_border())
                    .rounded(size::MENU_RADIUS)
                    .text_size(text::UI)
                    .text_color(color::text())
                    .child(self.action_switch(cx))
                    .child(
                        div()
                            .px(size::MENU_ROW_PADDING_X)
                            .py(size::MENU_PADDING * 1.5)
                            .text_size(text::UI_SMALL)
                            .text_color(color::text_muted())
                            .child(self.action.hint()),
                    )
                    .child(
                        div()
                            .h(size::BORDER)
                            .mb(size::MENU_PADDING)
                            .bg(color::popup_border()),
                    )
                    // Room for every row in both lists, so the list keeps its height and the
                    // switch stays under the pointer when it changes lists.
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_h(size::MENU_ROW_HEIGHT * Encoding::ALL.len() as f32)
                            .children(rows),
                    ),
            )
            .child(title_bar::over_layer())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reopening_lists_one_utf8() {
        assert_eq!(rows(EncodingAction::Save), Encoding::ALL);
        let reopen = rows(EncodingAction::Reopen);
        assert!(!reopen.contains(&Encoding::Utf8Bom));
        assert_eq!(reopen.len(), Encoding::ALL.len() - 1);
        assert_eq!(
            row_for(EncodingAction::Reopen, Encoding::Utf8Bom),
            Encoding::Utf8
        );
        assert_eq!(
            row_for(EncodingAction::Save, Encoding::Utf8Bom),
            Encoding::Utf8Bom
        );
    }
}
