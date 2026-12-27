//! The short label that appears when the pointer rests on an icon button.

use gpui::{
    AnyView, App, AppContext as _, Context, IntoElement, ParentElement as _, Pixels, Render,
    SharedString, Styled as _, Window, div,
};

use crate::theme::{Theme, color, size, text};

pub(super) struct Tooltip {
    text: SharedString,
    /// Transparent space under the label, which raises it when GPUI places the tooltip
    /// above the pointer.
    lift: Pixels,
    /// Transparent space over the label, which lowers it below the pointer.
    drop: Pixels,
}

impl Tooltip {
    /// A builder for `.tooltip(...)` that shows `text`.
    pub(super) fn text(text: &'static str) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        move |_, cx| {
            cx.new(|_| Tooltip {
                text: text.into(),
                lift: Pixels::ZERO,
                drop: Pixels::ZERO,
            })
            .into()
        }
    }

    /// Where a link leads, in full unless it is very long. Empty if that is not known.
    pub(super) fn address(mut address: SharedString, cx: &mut App) -> AnyView {
        if address.is_empty() {
            address = "リンク先は、編集に戻ると確認できます".into();
        }
        cx.new(|_| Tooltip {
            text: address,
            lift: Pixels::ZERO,
            drop: Pixels::ZERO,
        })
        .into()
    }

    /// [`Self::text`] for a button in the tab bar or the sidebar's header. GPUI puts a tooltip
    /// just below the pointer, where it would cover the lower half of the bar and the tab
    /// names there; this one starts below the bar.
    pub(super) fn below_tab_bar(
        text: impl Into<SharedString>,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        Self::below_top(size::TAB_BAR_HEIGHT, text)
    }

    /// The same for the action bar, whose other buttons it would cover.
    pub(super) fn below_action_bar(
        text: impl Into<SharedString>,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        Self::below_top(size::TAB_BAR_HEIGHT + size::ACTION_BAR_HEIGHT, text)
    }

    /// Clear of the bars that reach this far down from the top of the window.
    fn below_top(
        bars: Pixels,
        text: impl Into<SharedString>,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        let text = text.into();
        move |window, cx| {
            let drop = (bars + size::MENU_OFFSET - window.mouse_position().y).max(Pixels::ZERO);
            cx.new(|_| Tooltip {
                text: text.clone(),
                lift: Pixels::ZERO,
                drop,
            })
            .into()
        }
    }

    /// [`Self::text`] for a button in the status bar. A tooltip that does not fit below the
    /// pointer goes just above it, which would cover the status bar; this one rises clear of
    /// the bar, as far above it as the lists that open from the bar.
    pub(super) fn above_status_bar(
        text: impl Into<SharedString>,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        Self::above_bottom(size::STATUS_BAR_HEIGHT, text)
    }

    /// The same for the button in the sidebar's footer.
    pub(super) fn above_sidebar_footer(
        text: impl Into<SharedString>,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        Self::above_bottom(size::SIDEBAR_FOOTER_HEIGHT, text)
    }

    /// Clear of a bar this high along the bottom of the window.
    fn above_bottom(
        bar_height: Pixels,
        text: impl Into<SharedString>,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        let text = text.into();
        move |window, cx| {
            let bar_top = window.viewport_size().height - bar_height;
            let lift = (window.mouse_position().y - bar_top + size::MENU_OFFSET).max(Pixels::ZERO);
            cx.new(|_| Tooltip {
                text: text.clone(),
                lift,
                drop: Pixels::ZERO,
            })
            .into()
        }
    }
}

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = div()
            .font(Theme::global(cx).font.clone())
            .text_size(text::UI_SMALL)
            // As bright as the text, which the tooltip may lie over.
            .text_color(color::text())
            .bg(color::popup_bg())
            .border_1()
            .border_color(color::popup_border())
            .rounded(size::BUTTON_RADIUS)
            .px(size::TOOLTIP_PADDING_X)
            .py(size::TOOLTIP_PADDING_Y)
            .max_w(size::TOOLTIP_MAX_WIDTH)
            .truncate()
            .child(self.text.clone());
        div().pt(self.drop).pb(self.lift).child(label)
    }
}
