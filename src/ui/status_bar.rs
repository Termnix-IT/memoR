//! Thin status bar: an optional notice on the left, low-contrast counts on the right.

use gpui::{
    App, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div,
    prelude::FluentBuilder,
};

use super::icon;
use crate::assets::icon::NOTICE_ERROR;
use crate::theme::{color, size, text};

/// A short message for the left of the status bar.
#[derive(Clone)]
pub struct Notice {
    text: SharedString,
    /// Something failed, such as opening or saving a file, so the text takes the error color.
    error: bool,
}

impl Notice {
    pub fn info(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            error: false,
        }
    }

    pub fn error(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            error: true,
        }
    }
}

#[derive(IntoElement)]
pub struct StatusBar {
    notice: Option<Notice>,
    items: Vec<SharedString>,
}

impl StatusBar {
    pub fn new(notice: Option<Notice>, items: impl IntoIterator<Item = SharedString>) -> Self {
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
        let error = matches!(self.notice, Some(Notice { error: true, .. }));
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
            // Notices are brighter than the passive counts, so they are seen before they go;
            // a failure also takes a warm tone and a mark, so it does not rely on color alone.
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(size::NOTICE_ICON_GAP)
                    .text_color(if error {
                        color::notice_error()
                    } else {
                        color::text()
                    })
                    .when(error, |notice| {
                        notice
                            .child(icon(NOTICE_ERROR, size::ICON).text_color(color::notice_error()))
                    })
                    .children(
                        self.notice
                            .map(|notice| div().min_w_0().truncate().child(notice.text)),
                    ),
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
