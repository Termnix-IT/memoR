//! Tab bar: sidebar toggle (while the sidebar is closed), tabs and the new-tab button.

use std::rc::Rc;

use gpui::{
    App, ClickEvent, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    RenderOnce, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder,
};

use crate::theme::{color, size, text};

type IndexHandler = Rc<dyn Fn(usize, &mut Window, &mut App)>;
pub(super) type ClickHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// What the tab bar needs to know about one tab.
#[derive(Clone)]
pub struct TabItem {
    pub title: SharedString,
    pub dirty: bool,
}

#[derive(IntoElement)]
pub struct TabBar {
    tabs: Vec<TabItem>,
    active: usize,
    on_select: IndexHandler,
    on_close: IndexHandler,
    on_new: ClickHandler,
    /// `Some` while the sidebar is closed; when open, the sidebar header holds the toggle
    /// so the button never moves.
    on_toggle_sidebar: Option<ClickHandler>,
}

impl TabBar {
    pub fn new(tabs: Vec<TabItem>, active: usize) -> Self {
        Self {
            tabs,
            active,
            on_select: Rc::new(|_, _, _| {}),
            on_close: Rc::new(|_, _, _| {}),
            on_new: Rc::new(|_, _| {}),
            on_toggle_sidebar: None,
        }
    }

    pub fn on_toggle_sidebar(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_toggle_sidebar = Some(Rc::new(f));
        self
    }
}

/// A square, borderless button that only shows a background on hover.
pub(super) fn icon_button(
    id: &'static str,
    glyph: &'static str,
    on_click: ClickHandler,
) -> impl IntoElement {
    div()
        .id(id)
        .flex_none()
        .size(size::ICON_BUTTON)
        .flex()
        .items_center()
        .justify_center()
        .rounded_sm()
        .text_color(color::text_muted())
        .hover(|style| style.bg(color::hover_bg()).text_color(color::text()))
        .on_click(move |_: &ClickEvent, window, cx| on_click(window, cx))
        .child(glyph)
}

impl RenderOnce for TabBar {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let tabs = self.tabs.into_iter().enumerate().map(|(index, tab)| {
            let active = index == self.active;
            let on_select = self.on_select.clone();
            let on_close = self.on_close.clone();
            let group = SharedString::from(format!("tab-{index}"));
            div()
                .id(("tab", index))
                .group(group.clone())
                .h_full()
                .flex_none()
                .min_w(size::TAB_MIN_WIDTH)
                .max_w(size::TAB_MAX_WIDTH)
                .flex()
                .items_center()
                .gap_2()
                .pl(size::TAB_PADDING_X)
                .pr_1()
                .when(active, |tab| {
                    tab.bg(color::surface_bg()).text_color(color::text())
                })
                .when(!active, |tab| {
                    tab.text_color(color::text_muted())
                        .hover(|style| style.bg(color::hover_bg()))
                })
                .on_click(move |_: &ClickEvent, window, cx| on_select(index, window, cx))
                .child(div().flex_1().min_w_0().truncate().child(tab.title))
                .child(
                    // Close button. A clean active tab always shows it; otherwise it appears on
                    // hover, where it replaces the unsaved dot.
                    div()
                        .id(("tab-close", index))
                        .flex_none()
                        .size_5()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_sm()
                        .text_color(color::text_muted())
                        .hover(|style| style.bg(color::selected_bg()).text_color(color::text()))
                        // Keep the press from reaching the tab, or a drag off the button selects it.
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_: &ClickEvent, window, cx| {
                            cx.stop_propagation();
                            on_close(index, window, cx);
                        })
                        .relative()
                        .child(
                            // Shown on hover, and always on a clean active tab.
                            div()
                                .when(!active || tab.dirty, |close| {
                                    close
                                        .invisible()
                                        .group_hover(group.clone(), |s| s.visible())
                                })
                                .child("×"),
                        )
                        .when(tab.dirty, |slot| {
                            slot.child(
                                div()
                                    .absolute()
                                    .size_1p5()
                                    .rounded_full()
                                    .bg(color::text_muted())
                                    .group_hover(group, |s| s.invisible()),
                            )
                        }),
                )
        });

        div()
            .flex_none()
            .h(size::TAB_BAR_HEIGHT)
            .w_full()
            .flex()
            .items_center()
            .bg(color::chrome_bg())
            .text_size(text::UI)
            .when_some(self.on_toggle_sidebar, |bar, on_toggle| {
                bar.child(div().flex_none().px_1().child(icon_button(
                    "toggle-sidebar",
                    "≡",
                    on_toggle,
                )))
            })
            .child(
                div()
                    .h_full()
                    .min_w_0()
                    .flex()
                    .items_end()
                    .overflow_hidden()
                    .children(tabs),
            )
            .child(
                div()
                    .flex_none()
                    .pl_2()
                    .pr_1()
                    .child(icon_button("new-tab", "+", self.on_new)),
            )
    }
}
