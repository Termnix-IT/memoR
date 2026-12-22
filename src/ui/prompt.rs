//! Confirmation dialogs drawn inside the window, in the app's dark palette.
//!
//! GPUI's native Windows dialog is light and always titled "Warning" in English, which
//! glares against the dark UI. `init` routes every `window.prompt` through this view instead.
//! Keys: Enter or Space picks the highlighted button, Escape picks the cancel button,
//! and Tab or the arrow keys move the highlight. The highlight starts on the `Ok` button,
//! the recommended answer. A dialog whose answers lose something passes them as `Other`
//! instead, so nothing is recommended and the highlight starts on cancel.

use gpui::{
    App, AppContext as _, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, PromptButton, PromptHandle, PromptLevel,
    PromptResponse, Render, RenderablePromptHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div,
};

use super::title_bar;
use crate::theme::{Theme, color, size, text};

pub fn init(cx: &mut App) {
    cx.set_prompt_builder(build);
}

fn build(
    _level: PromptLevel,
    message: &str,
    detail: Option<&str>,
    buttons: &[PromptButton],
    handle: PromptHandle,
    window: &mut Window,
    cx: &mut App,
) -> RenderablePromptHandle {
    let view = cx.new(|cx| Dialog {
        message: message.to_string().into(),
        detail: detail.map(|detail| detail.to_string().into()),
        labels: buttons
            .iter()
            .map(|button| button.label().clone())
            .collect(),
        cancel: buttons.iter().position(PromptButton::is_cancel),
        primary: buttons
            .iter()
            .position(|button| matches!(button, PromptButton::Ok(_))),
        // Enter starts on the recommended answer. A dialog without one asks before something
        // that cannot be undone, so Enter starts on cancel there.
        selected: buttons
            .iter()
            .position(|button| matches!(button, PromptButton::Ok(_)))
            .or_else(|| buttons.iter().position(PromptButton::is_cancel))
            .unwrap_or(0),
        focus: cx.focus_handle(),
    });
    handle.with_view(view, window, cx)
}

struct Dialog {
    message: SharedString,
    detail: Option<SharedString>,
    labels: Vec<SharedString>,
    cancel: Option<usize>,
    /// The recommended answer, which stays a shade brighter wherever the highlight is.
    primary: Option<usize>,
    /// The button Enter would press.
    selected: usize,
    focus: FocusHandle,
}

impl Dialog {
    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let count = self.labels.len();
        if count == 0 {
            return;
        }
        let keystroke = &event.keystroke;
        let modifiers = &keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform {
            return;
        }
        let back = modifiers.shift;
        match keystroke.key.as_str() {
            "enter" | "space" => cx.emit(PromptResponse(self.selected)),
            "escape" => {
                if let Some(cancel) = self.cancel {
                    cx.emit(PromptResponse(cancel));
                }
            }
            "tab" if back => self.selected = (self.selected + count - 1) % count,
            "tab" | "right" => self.selected = (self.selected + 1) % count,
            "left" => self.selected = (self.selected + count - 1) % count,
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}

impl EventEmitter<PromptResponse> for Dialog {}

impl Focusable for Dialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Dialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let buttons = self.labels.iter().enumerate().map(|(index, label)| {
            div()
                .id(index)
                .h(size::BUTTON_HEIGHT)
                .px(size::BUTTON_PADDING_X)
                .flex()
                .items_center()
                .rounded(size::BUTTON_RADIUS)
                .cursor_pointer()
                .text_color(if Some(index) == self.primary {
                    color::primary_button_text()
                } else {
                    color::text()
                })
                // Every button gets a faint fill so all of them read as buttons, and the
                // recommended one the accent. The outline marks the one Enter would press,
                // so the role and the keyboard highlight never share one cue.
                .bg(if Some(index) == self.primary {
                    color::primary_button()
                } else {
                    color::button()
                })
                .border_1()
                .border_color(if index == self.selected {
                    color::button_focus_border()
                } else {
                    gpui::transparent_black().into()
                })
                .hover(|button| {
                    button.bg(if Some(index) == self.primary {
                        color::primary_button_hover()
                    } else {
                        color::button_hover()
                    })
                })
                .child(label.clone())
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(PromptResponse(index));
                    cx.stop_propagation();
                }))
        });

        let card = div()
            .w(size::DIALOG_WIDTH)
            .p(size::DIALOG_PADDING)
            .flex()
            .flex_col()
            .gap_2()
            .bg(color::popup_bg())
            .border_1()
            .border_color(color::popup_border())
            .rounded(size::DIALOG_RADIUS)
            .child(
                div()
                    .text_size(text::DIALOG_MESSAGE)
                    .text_color(color::text())
                    .child(self.message.clone()),
            )
            .children(
                self.detail
                    .clone()
                    .map(|detail| div().text_color(color::text_muted()).child(detail)),
            )
            .child(div().mt_3().flex().justify_end().gap_2().children(buttons));

        // The backdrop takes every click, so nothing behind the dialog can be used until it
        // is answered; only the title bar's empty room and caption buttons stay live, so the
        // scrim leaves the title bar and the window dims only the tabs and buttons there.
        div()
            .id("dialog-backdrop")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .occlude()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            // The dialog is its own root, so it does not inherit the window's font.
            .font(Theme::global(cx).font.clone())
            .text_size(text::UI)
            .child(title_bar::scrim_below(color::scrim()))
            .child(card)
            .child(title_bar::over_layer())
            // The dialog is drawn over the window's own band, so it needs one too.
            .children(title_bar::top_resize_band(window))
    }
}
