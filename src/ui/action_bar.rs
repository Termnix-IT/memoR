//! The small bar over the top right corner of the text, with a button for each way the open
//! tab can be shown. It stands below the tab bar, so that a slip does not close the window.

use gpui::{
    App, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, RenderOnce,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder,
    transparent_black,
};

use super::tab_bar::ClickHandler;
use super::tooltip::Tooltip;
use super::{icon, title_bar};
use crate::theme::{color, size};

/// A button that turns something on or off for the open tab.
pub struct BarButton {
    pub id: &'static str,
    pub icon: &'static str,
    /// What a press does now, with its keys.
    pub tooltip: &'static str,
    pub on: bool,
    pub on_click: ClickHandler,
}

#[derive(IntoElement)]
pub struct ActionBar {
    /// From left to right. The bar is held at its right end, so a button added in front leaves
    /// the others where they are.
    buttons: Vec<BarButton>,
}

impl ActionBar {
    pub fn new(buttons: Vec<BarButton>) -> Self {
        Self { buttons }
    }

    /// How much of the row the bar takes from the right edge, with the gap before it.
    pub fn room(&self) -> Pixels {
        size::ACTION_BAR_INSET
            + (size::ACTION_BUTTON + size::ACTION_BAR_GAP) * self.buttons.len() as f32
    }
}

impl RenderOnce for ActionBar {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div()
            .absolute()
            .top_0()
            .right(size::ACTION_BAR_INSET)
            .h(size::ACTION_BAR_HEIGHT)
            .flex()
            .items_center()
            .gap(size::ACTION_BAR_GAP)
            .children(self.buttons.into_iter().map(bar_button))
    }
}

fn bar_button(button: BarButton) -> impl IntoElement {
    let BarButton {
        id,
        icon: glyph,
        tooltip,
        on,
        on_click,
    } = button;
    div()
        // Another element once it is turned on or off, so that a tooltip still on its way does not
        // come up to offer what the press just did.
        .id((id, usize::from(on)))
        .group(id)
        .flex_none()
        .size(size::ACTION_BUTTON)
        .flex()
        .items_center()
        .justify_center()
        .rounded(size::BUTTON_RADIUS)
        // As "Aa" in the search bar: the edge tells "on" from the pointer resting on it.
        .border_1()
        .border_color(transparent_black())
        .when(on, |button| {
            button
                .bg(color::toggle_on_bg())
                .border_color(color::toggle_on_border())
        })
        .when(!on, |button| {
            button.hover(|style| style.bg(color::hover_bg()))
        })
        // The keys stay with the text, or the tree, as with the buttons of the title bar.
        .on_any_mouse_down(title_bar::keep_focus)
        // The text under the bar would take the press too.
        .occlude()
        .on_click(move |_, window, cx| on_click(window, cx))
        .tooltip(Tooltip::below_action_bar(tooltip))
        .child(
            icon(glyph, size::ICON)
                .text_color(if on {
                    color::toggle_on_icon()
                } else {
                    color::chrome_icon()
                })
                .group_hover(id, |style| style.text_color(color::text())),
        )
}
