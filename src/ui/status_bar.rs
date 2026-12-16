//! Thin status bar: an optional notice on the left, low-contrast counts on the right.

use gpui::{
    App, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div,
};

use crate::theme::{color, size, text};

#[derive(IntoElement)]
pub struct StatusBar {
    /// A short message on the left, such as a file that could not be opened.
    notice: Option<SharedString>,
    items: Vec<SharedString>,
}

impl StatusBar {
    pub fn new(
        notice: Option<SharedString>,
        items: impl IntoIterator<Item = SharedString>,
    ) -> Self {
        Self {
            notice,
            items: items.into_iter().collect(),
        }
    }
}

/// Formats a count with thousands separators, e.g. `12345` → `12,345`.
pub fn group_digits(value: usize) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

impl RenderOnce for StatusBar {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div()
            .flex_none()
            .h(size::STATUS_BAR_HEIGHT)
            .w_full()
            .px_4()
            .flex()
            .items_center()
            .gap_4()
            .overflow_hidden()
            .bg(color::surface_bg())
            .text_color(color::text_muted())
            .text_size(text::UI_SMALL)
            // Notices use the body text color so they stand apart from the passive counts.
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(color::text())
                    .children(self.notice),
            )
            .children(
                self.items
                    .into_iter()
                    .map(|item| div().whitespace_nowrap().child(item)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::group_digits;

    #[test]
    fn groups_thousands() {
        assert_eq!(group_digits(0), "0");
        assert_eq!(group_digits(999), "999");
        assert_eq!(group_digits(1000), "1,000");
        assert_eq!(group_digits(1234567), "1,234,567");
    }
}
