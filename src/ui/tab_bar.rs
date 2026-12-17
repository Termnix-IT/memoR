//! Tab bar: sidebar toggle (while the sidebar is closed), tabs and the new-tab button; and the
//! breadcrumb shown under it in Vault mode.

use std::f32::consts::PI;
use std::rc::Rc;

use gpui::{
    App, ClickEvent, Div, HighlightStyle, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, RenderOnce, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, StyledText, Svg, Transformation, Window, div, linear_color_stop, linear_gradient,
    prelude::FluentBuilder, px, radians,
};

use super::icon;
use crate::assets::icon::{CHEVRON_RIGHT, SIDEBAR_TOGGLE, TAB_ADD, TAB_CLOSE};
use crate::theme::{Theme, color, size, text};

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
    /// Lets the strip scroll sideways when tabs overflow, and keeps the active tab in view.
    scroll: ScrollHandle,
    on_select: IndexHandler,
    on_close: IndexHandler,
    on_new: ClickHandler,
    /// `Some` while the sidebar is closed; when open, the sidebar header holds the toggle
    /// so the button never moves.
    on_toggle_sidebar: Option<ClickHandler>,
    overflow: Overflow,
}

impl TabBar {
    pub fn new(tabs: Vec<TabItem>, active: usize, scroll: ScrollHandle) -> Self {
        Self {
            tabs,
            active,
            scroll,
            on_select: Rc::new(|_, _, _| {}),
            on_close: Rc::new(|_, _, _| {}),
            on_new: Rc::new(|_, _| {}),
            on_toggle_sidebar: None,
            overflow: Overflow::default(),
        }
    }

    /// How the tabs overflowed in the last layout, which decides the scroll arrows.
    pub fn overflow(mut self, overflow: Overflow) -> Self {
        self.overflow = overflow;
        self
    }

    pub fn on_select(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Rc::new(f);
        self
    }

    pub fn on_close(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_close = Rc::new(f);
        self
    }

    pub fn on_new(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_new = Rc::new(f);
        self
    }

    pub fn on_toggle_sidebar(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_toggle_sidebar = Some(Rc::new(f));
        self
    }
}

/// A square, borderless button that only shows a background on hover.
pub(super) fn icon_button(
    id: &'static str,
    glyph: Svg,
    on_click: ClickHandler,
) -> impl IntoElement {
    div()
        .id(id)
        .group(id)
        .flex_none()
        .size(size::ICON_BUTTON)
        .flex()
        .items_center()
        .justify_center()
        .rounded_sm()
        .hover(|style| style.bg(color::hover_bg()))
        .on_click(move |_: &ClickEvent, window, cx| on_click(window, cx))
        .child(
            glyph
                .text_color(color::text_muted())
                .group_hover(id, |style| style.text_color(color::text())),
        )
}

pub(super) fn sidebar_toggle_icon() -> Svg {
    icon(SIDEBAR_TOGGLE, size::ICON)
}

/// The chevron pointing to `side`.
fn arrow(side: Side) -> Svg {
    let arrow = icon(CHEVRON_RIGHT, size::ICON);
    match side {
        Side::Left => arrow.with_transformation(Transformation::rotate(radians(PI))),
        Side::Right => arrow,
    }
}

#[derive(Clone, Copy)]
enum Side {
    Left,
    Right,
}

/// Fades the strip into the bar at the `side` where tabs are cut off, so a name does not end
/// abruptly at the arrow's border line.
fn edge_fade(side: Side) -> Div {
    let fade = div().absolute().top_0().h_full().w(size::TAB_EDGE_FADE);
    let (fade, angle) = match side {
        Side::Left => (fade.left_0(), 90.),
        Side::Right => (fade.right_0(), 270.),
    };
    fade.bg(linear_gradient(
        angle,
        linear_color_stop(color::chrome_bg(), 0.),
        linear_color_stop(color::chrome_bg_clear(), 1.),
    ))
}

/// Scrolls the strip so the next tab hidden on `side` comes fully into view, which also
/// lines the strip up with a tab edge.
fn scroll_button(
    id: &'static str,
    scroll: &ScrollHandle,
    side: Side,
    enabled: bool,
) -> impl IntoElement {
    if !enabled {
        return div()
            .flex_none()
            .size(size::ICON_BUTTON)
            .flex()
            .items_center()
            .justify_center()
            .child(arrow(side).text_color(color::text_disabled()))
            .into_any_element();
    }
    let scroll = scroll.clone();
    div()
        .flex_none()
        .child(icon_button(
            id,
            arrow(side),
            Rc::new(move |window: &mut Window, _: &mut App| {
                let strip = scroll.bounds();
                // Child bounds are laid out unscrolled; add the offset to get where they show.
                let offset = scroll.offset().x;
                let count = scroll.children_count();
                let target = match side {
                    Side::Left => (0..count).rev().find(|&ix| {
                        scroll
                            .bounds_for_item(ix)
                            .is_some_and(|item| item.left() + offset < strip.left() - px(0.5))
                    }),
                    Side::Right => (0..count).find(|&ix| {
                        scroll
                            .bounds_for_item(ix)
                            .is_some_and(|item| item.right() + offset > strip.right() + px(0.5))
                    }),
                };
                if let Some(ix) = target {
                    scroll.scroll_to_item(ix);
                    window.refresh();
                }
            }),
        ))
        .into_any_element()
}

/// Where the tabs stood against the strip in the last layout.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Overflow {
    /// The tabs do not fit even without the scroll arrows, so the arrows are shown.
    pub arrows: bool,
    pub hidden_left: bool,
    pub hidden_right: bool,
}

impl Overflow {
    /// `arrows` says whether that layout had the arrows. They take width from the strip, so
    /// it is added back; otherwise the arrows would stay after the tabs fit again.
    pub fn read(scroll: &ScrollHandle, arrows: bool) -> Self {
        let offset = scroll.offset().x;
        let max_offset = scroll.max_offset().x;
        // Each arrow brings its button and the line between it and the strip.
        let arrows_width = if arrows {
            (size::ICON_BUTTON + size::BORDER) * 2.
        } else {
            px(0.)
        };
        Self {
            arrows: max_offset - arrows_width > px(0.5),
            hidden_left: offset < px(-0.5),
            hidden_right: -offset < max_offset - px(0.5),
        }
    }
}

impl RenderOnce for TabBar {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        // While the tabs overflow, arrows sit on both sides of the strip; an arrow with no
        // hidden tab on its side is dimmed, so the strip keeps its width as it scrolls. The
        // mouse wheel also scrolls the strip.
        let Overflow {
            arrows,
            hidden_left,
            hidden_right,
        } = self.overflow;
        let scroll_left = scroll_button("scroll-tabs-left", &self.scroll, Side::Left, hidden_left);
        let scroll_right =
            scroll_button("scroll-tabs-right", &self.scroll, Side::Right, hidden_right);
        let count = self.tabs.len();
        let tabs = self.tabs.into_iter().enumerate().map(|(index, tab)| {
            let active = index == self.active;
            // A line between two inactive tabs; next to the active tab its background
            // already marks the edge.
            let divider = index + 1 < count && !active && index + 1 != self.active;
            let on_select = self.on_select.clone();
            let on_close = self.on_close.clone();
            let on_middle_close = self.on_close.clone();
            let group = SharedString::from(format!("tab-{index}"));
            let close_group = SharedString::from(format!("tab-close-{index}"));
            div()
                .id(("tab", index))
                .group(group.clone())
                .relative()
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
                // Middle click closes, as in browsers and Windows Notepad.
                .on_mouse_down(MouseButton::Middle, move |_, window, cx| {
                    cx.stop_propagation();
                    on_middle_close(index, window, cx);
                })
                .child(div().flex_1().min_w_0().truncate().child(tab.title))
                .child(
                    // Close button. A clean active tab always shows it; otherwise it appears on
                    // hover, where it replaces the unsaved dot.
                    div()
                        .id(("tab-close", index))
                        .group(close_group.clone())
                        .flex_none()
                        .size_5()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_sm()
                        .hover(|style| style.bg(color::selected_bg()))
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
                                .child(
                                    icon(TAB_CLOSE, size::TAB_CLOSE_ICON)
                                        .text_color(color::text_muted())
                                        .group_hover(close_group, |style| {
                                            style.text_color(color::text())
                                        }),
                                ),
                        )
                        .when(tab.dirty, |slot| {
                            slot.child(
                                div()
                                    .absolute()
                                    .size_1p5()
                                    .rounded_full()
                                    .bg(color::text())
                                    .group_hover(group, |s| s.invisible()),
                            )
                        }),
                )
                .when(divider, |tab| {
                    tab.child(
                        div()
                            .absolute()
                            .right_0()
                            .top((size::TAB_BAR_HEIGHT - size::TAB_DIVIDER_HEIGHT) / 2.)
                            .h(size::TAB_DIVIDER_HEIGHT)
                            .w(size::BORDER)
                            .bg(color::border()),
                    )
                })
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
                    sidebar_toggle_icon(),
                    on_toggle,
                )))
            })
            // A 1px line between each arrow and the strip marks where tabs are cut off.
            .when(arrows, |bar| {
                bar.child(
                    div()
                        .flex_none()
                        .h_full()
                        .flex()
                        .items_center()
                        .border_r_1()
                        .border_color(color::border())
                        .child(scroll_left),
                )
            })
            .child(
                // The fades sit outside the scrolling strip so they stay at its ends.
                div()
                    .h_full()
                    .min_w_0()
                    .relative()
                    .flex()
                    .child(
                        div()
                            .id("tab-strip")
                            .h_full()
                            .min_w_0()
                            .flex()
                            .items_end()
                            .overflow_x_scroll()
                            .track_scroll(&self.scroll)
                            .children(tabs),
                    )
                    .when(hidden_left, |strip| strip.child(edge_fade(Side::Left)))
                    .when(hidden_right, |strip| strip.child(edge_fade(Side::Right))),
            )
            .when(arrows, |bar| {
                bar.child(
                    div()
                        .flex_none()
                        .h_full()
                        .flex()
                        .items_center()
                        .border_l_1()
                        .border_color(color::border())
                        .child(scroll_right),
                )
            })
            .child(div().flex_none().pl_2().pr_1().child(icon_button(
                "new-tab",
                icon(TAB_ADD, size::ICON),
                self.on_new,
            )))
    }
}

/// The active file's path, shown under the tab bar in Vault mode and lined up with the text
/// column. Folders are muted; the file name uses the body color.
#[derive(IntoElement)]
pub struct Breadcrumb {
    segments: Vec<SharedString>,
}

impl Breadcrumb {
    pub fn new(segments: Vec<SharedString>) -> Self {
        Self { segments }
    }
}

impl RenderOnce for Breadcrumb {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let max_width = Theme::global(cx).editor_max_width;
        // One line of text, cut at the start when too long: a file outside the Vault shows
        // its absolute path, and the file name at the end must stay visible.
        let line = self.segments.last().map(|name| {
            // Two spaces each side keep the spacing the separate segments used to have.
            let text = self.segments.join("  /  ");
            let name = text.len() - name.len()..text.len();
            let bright = HighlightStyle {
                color: Some(color::text().into()),
                ..HighlightStyle::default()
            };
            StyledText::new(text).with_highlights([(name, bright)])
        });
        div()
            .flex_none()
            .h(size::BREADCRUMB_HEIGHT)
            .flex()
            .items_center()
            .justify_center()
            .px(size::EDITOR_MIN_PADDING_X)
            .bg(color::surface_bg())
            .child(
                div()
                    .w_full()
                    .max_w(max_width)
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_start()
                    .text_size(text::UI_SMALL)
                    .text_color(color::text_muted())
                    .children(line),
            )
    }
}
