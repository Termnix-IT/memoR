//! Tab bar: sidebar toggle (while the sidebar is closed), tabs and the new-tab button, then
//! empty room that moves the window, as the bar is also the title bar; and the breadcrumb
//! shown under it in Vault mode.

use std::f32::consts::PI;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, ClickEvent, Context, Div, HighlightStyle, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Pixels, Render, RenderOnce, Rgba, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, StyledText, Svg, Transformation,
    Window, div, linear_color_stop, linear_gradient, prelude::FluentBuilder, px, radians,
};

use super::icon;
use super::title_bar::{self, drag_area};
use super::tooltip::Tooltip;
use crate::assets::icon::{CHEVRON_RIGHT, SIDEBAR_TOGGLE, TAB_ADD, TAB_CLOSE};
use crate::theme::{Theme, color, size, text};

type IndexHandler = Rc<dyn Fn(usize, &mut Window, &mut App)>;
pub(super) type ClickHandler = Rc<dyn Fn(&mut Window, &mut App)>;
type DropHandler = Rc<dyn Fn(Option<TabDrop>, &mut Window, &mut App)>;
type MoveHandler = Rc<dyn Fn(SharedString, usize, &mut Window, &mut App)>;

/// A tab being dragged to another place in the bar. It is known by its id, as tabs may be
/// opened or closed during the drag and shift the indices.
pub struct DraggedTab {
    id: SharedString,
    title: SharedString,
}

/// Where a dragged tab would land if dropped now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabDrop {
    /// The dragged tab's index.
    pub from: usize,
    /// The gap it would go into: 0 is before the first tab, the tab count after the last.
    pub slot: usize,
}

impl TabDrop {
    /// The index the dragged tab takes, or `None` when the gap is on either side of it, where
    /// dropping changes nothing.
    pub fn destination(self) -> Option<usize> {
        if self.slot == self.from || self.slot == self.from + 1 {
            None
        } else if self.slot > self.from {
            Some(self.slot - 1)
        } else {
            Some(self.slot)
        }
    }
}

/// The gap nearest to `x`: past the middle of a tab, the gap after it.
fn slot_at(scroll: &ScrollHandle, x: Pixels) -> usize {
    // Child bounds are laid out unscrolled; add the offset to get where they show.
    let offset = scroll.offset().x;
    (0..scroll.children_count())
        .filter(|&ix| {
            scroll
                .bounds_for_item(ix)
                .is_some_and(|item| item.center().x + offset < x)
        })
        .count()
}

/// Where the gap `slot` shows, measured from the left of the strip.
fn slot_x(scroll: &ScrollHandle, slot: usize) -> Option<Pixels> {
    let offset = scroll.offset().x;
    let count = scroll.children_count();
    let x = if slot < count {
        scroll.bounds_for_item(slot)?.left()
    } else {
        scroll.bounds_for_item(count.checked_sub(1)?)?.right()
    };
    let strip = scroll.bounds();
    Some((x + offset - strip.left()).clamp(px(0.), strip.size.width))
}

/// What follows the pointer while a tab is dragged: the tab with its title as bright as a
/// selected one's, held just below the bar so it hides neither the tab names nor the drop
/// marker.
struct TabGhost {
    title: SharedString,
}

impl Render for TabGhost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // GPUI draws the ghost where the tab was grabbed, at the top of the bar.
        let ghost = div()
            .h(size::TAB_BAR_HEIGHT)
            .min_w(size::TAB_MIN_WIDTH)
            .max_w(size::TAB_MAX_WIDTH)
            .flex()
            .items_center()
            .gap_2()
            .pl(size::TAB_PADDING_X)
            .pr_1()
            // Colored like the encoding list, which also floats over the text.
            .bg(color::chrome_bg())
            .border_1()
            .border_color(color::menu_border())
            .font(Theme::global(cx).font.clone())
            .text_size(text::UI)
            .text_color(color::text())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(self.title.clone()),
            )
            // The close button's room, so the ghost is as wide as the tab.
            .child(div().flex_none().size_5());
        div()
            .pt(size::TAB_BAR_HEIGHT + size::MENU_OFFSET)
            .child(ghost)
    }
}

/// What the tab bar needs to know about one tab.
#[derive(Clone)]
pub struct TabItem {
    /// The tab's id, which a dragged tab carries.
    pub id: SharedString,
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
    /// Where the tab being dragged would land, to mark the gap.
    drop: Option<TabDrop>,
    on_drag_over: DropHandler,
    on_move: MoveHandler,
    /// The scrim of the dialog or box open over the window, laid over the tabs and buttons.
    dim: Option<Rgba>,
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
            drop: None,
            on_drag_over: Rc::new(|_, _, _| {}),
            dim: None,
            on_move: Rc::new(|_, _, _, _| {}),
        }
    }

    /// Dims the tabs and buttons under `scrim` while a dialog or box is open (see
    /// [`title_bar::dim`]).
    pub fn dimmed(mut self, scrim: Option<Rgba>) -> Self {
        self.dim = scrim;
        self
    }

    pub fn drop_target(mut self, drop: Option<TabDrop>) -> Self {
        self.drop = drop;
        self
    }

    /// Called as a dragged tab moves, with where it would land, or `None` off the bar.
    pub fn on_drag_over(
        mut self,
        f: impl Fn(Option<TabDrop>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_drag_over = Rc::new(f);
        self
    }

    /// Called when a tab is dropped, with its index and the index it takes.
    /// Called with the dropped tab's id and the gap it was dropped into (see [`TabDrop::slot`]).
    pub fn on_move(
        mut self,
        f: impl Fn(SharedString, usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_move = Rc::new(f);
        self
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

/// A square, borderless button that only shows a background on hover, and `tooltip` when
/// the pointer rests on it.
pub(super) fn icon_button(
    id: &'static str,
    glyph: Svg,
    rest: Rgba,
    tooltip: &'static str,
    on_click: ClickHandler,
) -> impl IntoElement {
    div()
        .id(id)
        .group(id)
        .tooltip(Tooltip::below_tab_bar(tooltip))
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
                .text_color(rest)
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
    rest: Rgba,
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
    let tooltip = match side {
        Side::Left => "左に隠れたタブを表示する",
        Side::Right => "右に隠れたタブを表示する",
    };
    div()
        .flex_none()
        .child(icon_button(
            id,
            arrow(side),
            rest,
            tooltip,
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
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let rest = title_bar::icon_color(window);
        // While the tabs overflow, arrows sit on both sides of the strip; an arrow with no
        // hidden tab on its side is dimmed, so the strip keeps its width as it scrolls. The
        // mouse wheel also scrolls the strip.
        let Overflow {
            arrows,
            hidden_left,
            hidden_right,
        } = self.overflow;
        let scroll_left = scroll_button(
            "scroll-tabs-left",
            &self.scroll,
            Side::Left,
            hidden_left,
            rest,
        );
        let scroll_right = scroll_button(
            "scroll-tabs-right",
            &self.scroll,
            Side::Right,
            hidden_right,
            rest,
        );
        let count = self.tabs.len();
        let ids: Rc<[SharedString]> = self.tabs.iter().map(|tab| tab.id.clone()).collect();
        let dragged_from = self.drop.map(|drop| drop.from);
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
            let dragged = DraggedTab {
                id: tab.id.clone(),
                title: tab.title.clone(),
            };
            div()
                .id(("tab", index))
                .on_drag(dragged, |dragged, _, _, cx| {
                    let title = dragged.title.clone();
                    cx.new(|_| TabGhost { title })
                })
                .group(group.clone())
                // The tab being dragged fades where it was, so it reads as moving.
                .when(dragged_from == Some(index), |tab| {
                    tab.opacity(size::DRAGGED_TAB_OPACITY)
                })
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
                        // Ctrl+W closes only the selected tab.
                        .tooltip(Tooltip::below_tab_bar(if active {
                            "タブを閉じる（Ctrl+W）"
                        } else {
                            "タブを閉じる"
                        }))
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

        // A line in the gap where the dragged tab would land.
        let marker = self
            .drop
            .filter(|drop| drop.destination().is_some())
            .and_then(|drop| slot_x(&self.scroll, drop.slot))
            .map(|x| {
                div()
                    .absolute()
                    .left(x - size::TAB_DROP_MARKER_WIDTH / 2.)
                    .top((size::TAB_BAR_HEIGHT - size::TAB_DROP_MARKER_HEIGHT) / 2.)
                    .w(size::TAB_DROP_MARKER_WIDTH)
                    .h(size::TAB_DROP_MARKER_HEIGHT)
                    .bg(color::text())
            });
        let on_drag_over = self.on_drag_over.clone();
        let on_move = self.on_move.clone();
        let drag_scroll = self.scroll.clone();
        let drop_scroll = self.scroll.clone();
        let shown_drop = self.drop;
        div()
            .id("tab-bar")
            .flex_1()
            .min_w_0()
            // In a narrow window the end of the bar is cut off rather than drawn over the
            // caption buttons, where its empty room would take their presses.
            .overflow_hidden()
            .h(size::TAB_BAR_HEIGHT)
            .flex()
            .items_center()
            .bg(color::chrome_bg())
            .text_size(text::UI)
            // Every pointer move during a drag arrives here, over the bar or not.
            .on_drag_move::<DraggedTab>(move |event, window, cx| {
                let position = event.event.position;
                let dragged = &event.drag(cx).id;
                let drop = ids
                    .iter()
                    .position(|id| id == dragged)
                    .filter(|_| event.bounds.contains(&position))
                    .map(|from| TabDrop {
                        from,
                        slot: slot_at(&drag_scroll, position.x),
                    });
                on_drag_over(drop, window, cx);
            })
            // The tab goes where the marker shows, even if the strip scrolled under a still
            // pointer since the marker was placed.
            .on_drop::<DraggedTab>(move |dragged, window, cx| {
                let slot = shown_drop.map_or_else(
                    || slot_at(&drop_scroll, window.mouse_position().x),
                    |drop| drop.slot,
                );
                on_move(dragged.id.clone(), slot, window, cx);
            })
            .child(title_bar::dim(
                div()
                    .h_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .when_some(self.on_toggle_sidebar, |bar, on_toggle| {
                        bar.child(div().flex_none().px_1().child(icon_button(
                            "toggle-sidebar",
                            sidebar_toggle_icon(),
                            rest,
                            "サイドバーを開く（Ctrl+B）",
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
                            .when(hidden_right, |strip| strip.child(edge_fade(Side::Right)))
                            .children(marker),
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
                        rest,
                        "新しいタブ（Ctrl+T）",
                        self.on_new,
                    ))),
                self.dim,
            ))
            // The strip gives way first, so some room to move the window always stays.
            .child(
                drag_area("tab-bar-drag")
                    .flex_1()
                    .min_w(size::TITLE_BAR_DRAG_MIN_WIDTH),
            )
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
        let max_width = Theme::global(cx).column_width();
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

#[cfg(test)]
mod tests {
    use super::TabDrop;

    fn destination(from: usize, slot: usize) -> Option<usize> {
        TabDrop { from, slot }.destination()
    }

    #[test]
    fn a_dropped_tab_takes_the_place_of_the_gap() {
        // Tabs 0 1 2 3; the gaps are 0 to 4.
        assert_eq!(destination(1, 0), Some(0));
        assert_eq!(destination(1, 3), Some(2));
        assert_eq!(destination(1, 4), Some(3));
        assert_eq!(destination(3, 0), Some(0));
        // The gaps on either side of the tab leave it where it is.
        assert_eq!(destination(1, 1), None);
        assert_eq!(destination(1, 2), None);
        assert_eq!(destination(0, 0), None);
        assert_eq!(destination(3, 4), None);
    }
}
