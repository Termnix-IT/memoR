//! Ctrl+G: type a line number and move the caret to that line.

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder,
};

use super::editor::{SearchField, SearchFieldEvent};
use super::title_bar;
use super::{GoToLine, MemorWindow, icon};
use crate::assets::icon::NOTICE_ERROR;
use crate::theme::{color, size, text};

impl MemorWindow {
    /// Opens the line number box, or closes it if it is open.
    pub(super) fn go_to_line(&mut self, _: &GoToLine, window: &mut Window, cx: &mut Context<Self>) {
        if self.go_to_line.is_some() {
            self.close_go_to_line(window, cx);
            return;
        }
        let place = self.leave_preview(window, cx);
        self.scroll_text_to(place, window, cx);
        let Some(editor) = self.tabs.get(self.active).and_then(|tab| tab.editor()) else {
            return;
        };
        let lines = editor.read(cx).stats().lines;
        let view = cx.new(|cx| LineBox::new(lines, window, cx));
        let subscription =
            cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
                LineBoxEvent::Go(line) => {
                    let line = *line;
                    this.go_to_line = None;
                    if let Some(editor) = this.tabs.get(this.active).and_then(|tab| tab.editor()) {
                        editor.update(cx, |editor, cx| editor.go_to_line(line, window, cx));
                    }
                    cx.notify();
                }
                LineBoxEvent::Dismissed => this.close_go_to_line(window, cx),
            });
        self.go_to_line = Some((view, subscription));
        cx.notify();
    }

    pub(super) fn close_go_to_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((view, _)) = self.go_to_line.take() else {
            return;
        };
        // Give focus back to the editor, unless something else has taken it.
        let moved_on = window.focused(cx).is_some() && !view.read(cx).has_focus(window, cx);
        if !moved_on {
            self.focus_active(window, cx);
        }
        cx.notify();
    }
}

pub(super) enum LineBoxEvent {
    /// Move to this line, counted from 1. It may lie past the last line.
    Go(usize),
    Dismissed,
}

/// The box Ctrl+G opens, drawn like the Ctrl+P box.
pub(super) struct LineBox {
    field: Entity<SearchField>,
    /// Enter was pressed on text that is not a line number.
    invalid: bool,
    _subscription: Subscription,
}

impl EventEmitter<LineBoxEvent> for LineBox {}

impl LineBox {
    fn new(lines: usize, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let placeholder = format!("移動先の行番号（1〜{lines}）");
        let field = cx.new(|cx| SearchField::new(&placeholder, window, cx));
        let subscription = cx.subscribe(&field, |this: &mut Self, field, event, cx| match event {
            SearchFieldEvent::Changed => {
                if std::mem::take(&mut this.invalid) {
                    cx.notify();
                }
            }
            SearchFieldEvent::Submitted { .. } => match parse_line(&field.read(cx).text(cx)) {
                Some(line) => cx.emit(LineBoxEvent::Go(line)),
                None => {
                    this.invalid = true;
                    cx.notify();
                }
            },
            SearchFieldEvent::Cancelled | SearchFieldEvent::Blurred => {
                cx.emit(LineBoxEvent::Dismissed)
            }
            SearchFieldEvent::Up | SearchFieldEvent::Down | SearchFieldEvent::Tab { .. } => {}
        });
        field.update(cx, |field, cx| field.focus(window, cx));
        Self {
            field,
            invalid: false,
            _subscription: subscription,
        }
    }

    fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.field.read(cx).is_focused(window, cx)
    }
}

/// The line number typed in the box. Full-width digits count too, as an IME left on types
/// them. A number too large to hold still means a line past the end.
fn parse_line(text: &str) -> Option<usize> {
    let digits: String = text
        .trim()
        .chars()
        .map(|ch| match ch {
            '０'..='９' => char::from(b'0' + (u32::from(ch) - u32::from('０')) as u8),
            _ => ch,
        })
        .collect();
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some(digits.parse().unwrap_or(usize::MAX))
}

impl Render for LineBox {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The layer covers the window; a click outside the box closes it.
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_center()
            .items_start()
            .pt(size::QUICK_OPEN_TOP)
            .px(size::EDITOR_MIN_PADDING_X)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(LineBoxEvent::Dismissed)),
            )
            .child(title_bar::scrim_below(color::quick_open_scrim()))
            .child(
                div()
                    .w(size::QUICK_OPEN_WIDTH)
                    .max_w_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .bg(color::popup_bg())
                    .border_1()
                    .border_color(color::popup_border())
                    .rounded(size::DIALOG_RADIUS)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .h(size::QUICK_OPEN_FIELD_HEIGHT)
                            .px_3()
                            .flex()
                            .items_center()
                            .text_size(text::DIALOG_MESSAGE)
                            .when(self.invalid, |field| {
                                field.border_b_1().border_color(color::popup_border())
                            })
                            .child(div().flex_1().min_w_0().child(self.field.clone())),
                    )
                    .when(self.invalid, |line_box| {
                        line_box.child(
                            div()
                                .h(size::QUICK_OPEN_ROW_HEIGHT)
                                .my(size::QUICK_OPEN_LIST_PADDING_Y)
                                .px_3()
                                .flex()
                                .items_center()
                                .gap(size::NOTICE_ICON_GAP)
                                // Drawn like a failure notice in the status bar, so it does not
                                // pass for a row of the Ctrl+P list.
                                .text_color(color::notice_error())
                                .child(
                                    icon(NOTICE_ERROR, size::ICON)
                                        .text_color(color::notice_error()),
                                )
                                .child("行番号を数字で入力してください。"),
                        )
                    }),
            )
            .child(title_bar::over_layer())
    }
}

#[cfg(test)]
mod tests {
    use super::parse_line;

    #[test]
    fn line_numbers_may_be_typed_in_full_width_digits() {
        assert_eq!(parse_line("12"), Some(12));
        assert_eq!(parse_line(" ４２ "), Some(42));
        assert_eq!(parse_line("１2"), Some(12));
        assert_eq!(parse_line("0"), Some(0));
        assert_eq!(parse_line("99999999999999999999999"), Some(usize::MAX));
        for text in ["", "  ", "12a", "-3", "1.5", "一"] {
            assert_eq!(parse_line(text), None, "{text:?}");
        }
    }
}
