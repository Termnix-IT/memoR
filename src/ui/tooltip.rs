//! The short label that appears when the pointer rests on an icon button.

use gpui::{
    AnyView, App, AppContext as _, Context, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Window, div,
};

use crate::theme::{Theme, color, size, text};

pub(super) struct Tooltip {
    text: SharedString,
}

impl Tooltip {
    /// A builder for `.tooltip(...)` that shows `text`.
    pub(super) fn text(text: &'static str) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        move |_, cx| cx.new(|_| Tooltip { text: text.into() }).into()
    }
}

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .font(Theme::global(cx).font.clone())
            .text_size(text::UI_SMALL)
            .text_color(color::text_secondary())
            .bg(color::chrome_bg())
            .border_1()
            .border_color(color::border())
            .rounded(size::BUTTON_RADIUS)
            .px(size::TOOLTIP_PADDING_X)
            .py(size::TOOLTIP_PADDING_Y)
            .child(self.text.clone())
    }
}
