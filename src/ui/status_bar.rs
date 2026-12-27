//! Thin status bar: an optional notice on the left, low-contrast counts on the right.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Bounds, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, RenderOnce,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, canvas, div,
    prelude::FluentBuilder,
};

use super::tooltip::Tooltip;
use super::{icon, title_bar};
use crate::assets::icon::{CHECK, NOTICE_ERROR};
use crate::theme::{color, size, text};

/// A short message for the left of the status bar.
#[derive(Clone)]
pub struct Notice {
    text: SharedString,
    /// Something failed, such as opening or saving a file, so the text takes the error color.
    error: bool,
    /// What the user asked for is done, which a check mark tells at a glance.
    done: bool,
}

impl Notice {
    pub fn info(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            error: false,
            done: false,
        }
    }

    pub fn done(text: impl Into<SharedString>) -> Self {
        Self {
            done: true,
            ..Self::info(text)
        }
    }

    pub fn error(text: impl Into<SharedString>) -> Self {
        Self {
            error: true,
            ..Self::info(text)
        }
    }

    pub fn is_error(&self) -> bool {
        self.error
    }

    pub fn text(&self) -> &str {
        &self.text
    }
}

/// One entry on the right of the status bar.
pub enum StatusItem {
    Text(SharedString),
    /// Opens something when clicked, such as the encoding list.
    Button(StatusButton),
}

impl From<SharedString> for StatusItem {
    fn from(text: SharedString) -> Self {
        StatusItem::Text(text)
    }
}

/// Runs when a status bar button is clicked.
pub type ClickHandler = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct StatusButton {
    pub id: &'static str,
    pub text: SharedString,
    pub tooltip: &'static str,
    /// Has to be noticed, so it stands out from the counts, in the color of a link.
    pub calls: bool,
    /// What the button opened is showing, so the button keeps its highlight.
    pub pressed: bool,
    /// Where the button was last drawn, for placing what it opens.
    pub bounds: Rc<Cell<Bounds<Pixels>>>,
    pub on_click: ClickHandler,
}

#[derive(IntoElement)]
pub struct StatusBar {
    notice: Option<Notice>,
    items: Vec<StatusItem>,
}

impl StatusBar {
    pub fn new(notice: Option<Notice>, items: impl IntoIterator<Item = StatusItem>) -> Self {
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
        let done = matches!(self.notice, Some(Notice { done: true, .. }));
        // The texts before the first button, such as the counts, give way when there is little
        // room: they wrap onto a second line that the bar cuts off, last one first, so the
        // buttons after them stay where they can be clicked. An empty first item holds the
        // first line, so even the first text wraps away whole rather than show cut off.
        let mut counts = self.items;
        let first_button = counts
            .iter()
            .position(|item| matches!(item, StatusItem::Button(_)))
            .unwrap_or(counts.len());
        let rest = counts.split_off(first_button);
        // A notice is there for seconds and has to be read, so the counts give way to it first.
        let mut counts_row = div();
        counts_row.style().flex_shrink = Some(1000.);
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
            .text_color(color::chrome_text_quiet())
            .text_size(text::UI_SMALL)
            // Notices are brighter than the passive counts, so they are seen before they go;
            // a failure also takes a warm tone and a mark, so it does not rely on color alone.
            .child(
                div()
                    .flex_auto()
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
                    .when(done, |notice| {
                        notice.child(icon(CHECK, size::ICON).text_color(color::text()))
                    })
                    // A notice too long for the bar ends in "…"; resting the pointer on it
                    // shows the whole of it.
                    .children(self.notice.map(|notice| {
                        div()
                            .id("notice")
                            .min_w_0()
                            .truncate()
                            .tooltip(Tooltip::above_status_bar(notice.text.clone()))
                            .child(notice.text)
                    })),
            )
            .child(
                counts_row
                    .min_w_0()
                    .h(size::STATUS_BAR_HEIGHT)
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .overflow_hidden()
                    .child(div().h(size::STATUS_BAR_HEIGHT))
                    .children(counts.into_iter().enumerate().map(|(index, item)| {
                        div()
                            .when(index > 0, |item| item.ml_4())
                            .h(size::STATUS_BAR_HEIGHT)
                            .flex()
                            .items_center()
                            .child(status_item(item))
                    })),
            )
            .children(rest.into_iter().map(status_item))
    }
}

fn status_item(item: StatusItem) -> gpui::AnyElement {
    match item {
        StatusItem::Text(text) => div()
            .flex_none()
            .whitespace_nowrap()
            .child(text)
            .into_any_element(),
        StatusItem::Button(button) => status_button(button).into_any_element(),
    }
}

fn status_button(button: StatusButton) -> impl IntoElement {
    let bounds = button.bounds;
    let on_click = button.on_click;
    div()
        .id(button.id)
        .relative()
        .flex_none()
        .h(size::STATUS_BUTTON_HEIGHT)
        .px(size::STATUS_BUTTON_PADDING_X)
        .mx(-size::STATUS_BUTTON_PADDING_X)
        .flex()
        .items_center()
        .whitespace_nowrap()
        .rounded(size::BUTTON_RADIUS)
        .cursor_pointer()
        .when(button.calls, |this| this.text_color(color::link()))
        .map(|this| {
            if button.pressed {
                this.bg(color::selected_bg()).text_color(color::text())
            } else {
                this.hover(|this| this.bg(color::hover_bg()).text_color(color::text()))
            }
        })
        // While what it opened is showing, the label would only cover it.
        .when(!button.pressed, |this| {
            this.tooltip(Tooltip::above_status_bar(button.tooltip))
        })
        // Typing goes on in the text, or in the search box, after a press here.
        .on_any_mouse_down(title_bar::keep_focus)
        .on_click(move |_, window, cx| on_click(window, cx))
        .child(button.text)
        .child(
            canvas(move |drawn, _, _| bounds.set(drawn), |_, _, _, _| {})
                .absolute()
                .size_full(),
        )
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
