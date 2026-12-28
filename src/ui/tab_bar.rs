//! Tab bar: sidebar toggle (while the sidebar is closed), tabs and the new-tab button, then
//! empty room that moves the window, as the bar is also the title bar; and the breadcrumb
//! shown under it in Vault mode.

use std::f32::consts::PI;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, ClickEvent, Context, Div, HighlightStyle, Hsla, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Pixels, Point, Render, RenderOnce, Rgba,
    ScrollHandle, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, StyledText,
    Svg, TextRun, Transformation, Window, div, linear_color_stop, linear_gradient,
    prelude::FluentBuilder, px, radians,
};

use super::title_bar::{self, drag_area};
use super::tooltip::Tooltip;
use super::{TextColumn, icon};
use crate::assets::icon::{CHEVRON_RIGHT, SIDEBAR_TOGGLE, TAB_ADD, TAB_CLOSE};
use crate::theme::{Theme, color, size, text};

type IndexHandler = Rc<dyn Fn(usize, &mut Window, &mut App)>;
pub(super) type ClickHandler = Rc<dyn Fn(&mut Window, &mut App)>;
type DropHandler = Rc<dyn Fn(Option<TabDrop>, &mut Window, &mut App)>;
type MenuHandler = Rc<dyn Fn(usize, Point<Pixels>, &mut Window, &mut App)>;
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
            .gap(size::TAB_GAP)
            .pl(size::TAB_PADDING_X)
            .pr(size::TAB_PADDING_RIGHT)
            // Colored like the encoding list, which also floats over the text.
            .bg(color::popup_bg())
            .border_1()
            .border_color(color::popup_border())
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
            .child(div().flex_none().size(size::TAB_CLOSE_BUTTON));
        div()
            .pt(size::TAB_BAR_HEIGHT + size::MENU_OFFSET)
            .child(ghost)
    }
}

/// A tab's width while there is room: its name's width with the padding and the close
/// button, kept between [`size::TAB_MIN_WIDTH`] and [`size::TAB_MAX_WIDTH`].
fn tab_width(title_width: Pixels) -> Pixels {
    let chrome =
        size::TAB_PADDING_X + size::TAB_GAP + size::TAB_CLOSE_BUTTON + size::TAB_PADDING_RIGHT;
    (title_width.ceil() + chrome).clamp(size::TAB_MIN_WIDTH, size::TAB_MAX_WIDTH)
}

/// How far a tab of `width` shrinks when the tabs do not fit. A tab that keeps the close
/// button's place after its name (the selected one, and one with unsaved changes) stops that
/// much wider, so its name keeps as much room as the others'. A tab whose whole name fits in
/// less does not shrink at all.
fn tab_min_width(width: Pixels, keeps_button: bool) -> Pixels {
    let button = if keeps_button {
        size::TAB_GAP + size::TAB_CLOSE_BUTTON
    } else {
        px(0.)
    };
    width.min(size::TAB_SHRUNK_MIN_WIDTH + button)
}

/// The narrowest the title row beside the sidebar may get: the selected tab shrunk as far as
/// it goes, the scroll arrows to reach the others, the new-tab button, the least room that
/// moves the window, and the caption buttons. The sidebar narrows to leave this much.
pub fn title_row_min_width() -> Pixels {
    let tab = tab_min_width(size::TAB_MAX_WIDTH, true);
    let arrows = (size::ICON_BUTTON + size::BORDER) * 2.;
    let new_tab = size::NEW_TAB_PADDING_LEFT + size::ICON_BUTTON + size::NEW_TAB_PADDING_RIGHT;
    let caption = size::CAPTION_BUTTON_WIDTH * 3.;
    tab + arrows + new_tab + size::TITLE_BAR_DRAG_MIN_WIDTH + caption
}

/// What the tab bar needs to know about one tab.
#[derive(Clone)]
pub struct TabItem {
    /// The tab's id, which a dragged tab carries.
    pub id: SharedString,
    pub title: SharedString,
    /// What to show when the pointer rests on the tab: the file's full path.
    pub path: Option<SharedString>,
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
    /// A right click on a tab.
    on_context_menu: MenuHandler,
    on_new: ClickHandler,
    /// `Some` while the sidebar is closed; when open, the sidebar header holds the toggle
    /// so the button never moves.
    on_toggle_sidebar: Option<ClickHandler>,
    /// Room left at the start of the bar while the sidebar slides (see
    /// [`TabBar::sidebar_toggle_room`]).
    toggle_room: Pixels,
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
            on_context_menu: Rc::new(|_, _, _, _| {}),
            on_new: Rc::new(|_, _| {}),
            on_toggle_sidebar: None,
            toggle_room: Pixels::ZERO,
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

    pub fn on_context_menu(
        mut self,
        f: impl Fn(usize, Point<Pixels>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_context_menu = Rc::new(f);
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

    /// Leaves `room` before the tabs: while the sidebar slides, the window draws the toggle
    /// itself, and the tabs move to or from their place beside it.
    pub fn sidebar_toggle_room(mut self, room: Pixels) -> Self {
        self.toggle_room = room;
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
    plain_icon_button(id, glyph, rest, on_click).tooltip(Tooltip::below_tab_bar(tooltip))
}

/// [`icon_button`] without the tooltip, for a button elsewhere than in the title bar.
pub(super) fn plain_icon_button(
    id: &'static str,
    glyph: Svg,
    rest: Rgba,
    on_click: ClickHandler,
) -> Stateful<Div> {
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
        // The window would take the focus from the text or the tree on the press, and keys
        // would go nowhere after, say, scrolling the tabs or closing the sidebar.
        .on_any_mouse_down(title_bar::keep_focus)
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

/// The group a tab's close button hovers as, which brightens its icon.
fn close_group_of(index: usize) -> SharedString {
    SharedString::from(format!("tab-close-{index}"))
}

/// A tab's close button, empty: the caller puts the icon and the unsaved dot in it.
fn close_button(index: usize, active: bool, on_close: IndexHandler) -> Stateful<Div> {
    div()
        .id(("tab-close", index))
        .group(close_group_of(index))
        .flex_none()
        .size(size::TAB_CLOSE_BUTTON)
        .flex()
        .items_center()
        .justify_center()
        .rounded_sm()
        .hover(|style| style.bg(color::nested_hover_bg()))
        // Ctrl+W closes only the selected tab.
        .tooltip(Tooltip::below_tab_bar(if active {
            "タブを閉じる（Ctrl+W）"
        } else {
            "タブを閉じる"
        }))
        // Keep the press from reaching the tab, or a drag off the button selects it.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        // Other buttons go on to the tab (the middle one closes it), but none moves the focus
        // to the window.
        .on_any_mouse_down(title_bar::keep_focus)
        .on_click(move |_: &ClickEvent, window, cx| {
            cx.stop_propagation();
            on_close(index, window, cx);
        })
}

/// The close button's cross, brighter while the pointer is on the button.
fn close_icon(group: SharedString) -> Svg {
    icon(TAB_CLOSE, size::TAB_CLOSE_ICON)
        .text_color(color::chrome_icon())
        .group_hover(group, |style| style.text_color(color::text()))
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
            // Like an enabled arrow, a press on it leaves the focus where it is.
            .on_any_mouse_down(title_bar::keep_focus)
            .flex()
            .items_center()
            .justify_center()
            .child(arrow(side).text_color(color::chrome_icon_off()))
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

/// The width the two scroll arrows take from the strip: each brings its button and the line
/// between it and the strip, and with the sidebar toggle in the bar, the line between the
/// toggle and the left arrow. GPUI rounds both to whole device pixels before laying them out
/// (a line to at least one), so at 150% the line takes 0.67px and at 137.5% the button
/// 27.6px. Measured the same way, the width matches the layout exactly at any scale.
pub fn arrows_width(window: &Window, toggle: bool) -> Pixels {
    let device_pixel = px(1. / window.scale_factor());
    let button = window.pixel_snap(size::ICON_BUTTON);
    let line = window.pixel_snap(size::BORDER).max(device_pixel);
    let toggle_line = if toggle { line } else { px(0.) };
    (button + line) * 2. + toggle_line
}

impl Overflow {
    /// `arrows` says whether that layout had the arrows, which took `arrows_width` (see
    /// [`arrows_width`]) from the strip. That width is added back; otherwise the arrows would
    /// stay after the tabs fit again.
    pub fn read(scroll: &ScrollHandle, arrows: bool, arrows_width: Pixels) -> Self {
        let offset = scroll.offset().x;
        let max_offset = scroll.max_offset().x;
        // A strip cut by less than half a pixel shows no difference. The arrows go once the
        // tabs fit, but come only past that half pixel, so a width that misses the layout by
        // a rounding error cannot show and hide them on every frame.
        let arrows = if arrows {
            max_offset - arrows_width > px(0.)
        } else {
            max_offset > px(0.5)
        };
        Self {
            arrows,
            hidden_left: offset < px(-0.5),
            hidden_right: -offset < max_offset - px(0.5),
        }
    }
}

impl RenderOnce for TabBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let rest = title_bar::icon_color(window);
        // Dimmed along with the tabs.
        let app_mark = title_bar::app_mark("tab-bar-mark", window, None);
        let font = Theme::global(cx).font.clone();
        let text_system = window.text_system().clone();
        let title_width = move |title: &SharedString| {
            let run = TextRun {
                len: title.len(),
                font: font.clone(),
                color: Hsla::default(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            (text_system.layout_line(title.clone(), text::UI, &[run], None)).width
        };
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
            let on_context_menu = self.on_context_menu.clone();
            let group = SharedString::from(format!("tab-{index}"));
            let dragged = DraggedTab {
                id: tab.id.clone(),
                title: tab.title.clone(),
            };
            let width = tab_width(title_width(&tab.title));
            div()
                .id(("tab", index))
                .on_drag(dragged, |dragged, _, _, cx| {
                    let title = dragged.title.clone();
                    cx.new(|_| TabGhost { title })
                })
                .group(group.clone())
                // Names alone do not tell apart two files called the same.
                .when_some(tab.path, |tab, path| {
                    tab.tooltip(Tooltip::below_tab_bar(path))
                })
                // The tab being dragged fades where it was, so it reads as moving.
                .when(dragged_from == Some(index), |tab| {
                    tab.opacity(size::DRAGGED_TAB_OPACITY)
                })
                .relative()
                .h_full()
                // The width that fits the name; when the tabs do not fit, all of them give
                // way in proportion, down to a floor, before the scroll arrows appear. A width
                // rather than a flex basis, which the strip's own width would not count, and
                // the room after the strip would take the difference.
                .w(width)
                .flex_shrink(1.)
                .min_w(tab_min_width(width, active || tab.dirty))
                .flex()
                .items_center()
                .gap(size::TAB_GAP)
                .pl(size::TAB_PADDING_X)
                .pr(size::TAB_PADDING_RIGHT)
                .when(active, |tab| {
                    // A short line of the accent along the top: with the tab in the text's
                    // color, the eye finds the open file first there.
                    tab.bg(color::surface_bg()).text_color(color::text()).child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .h(size::TAB_ACCENT_HEIGHT)
                            .bg(color::accent()),
                    )
                })
                // The name brightens with the background on hover, so it keeps its contrast.
                .when(!active, |tab| {
                    tab.text_color(color::chrome_text_quiet()).hover(|style| {
                        style
                            .bg(color::tab_hover_bg())
                            .text_color(color::chrome_text_current())
                    })
                })
                .on_click(move |_: &ClickEvent, window, cx| on_select(index, window, cx))
                // Middle click closes, as in browsers and Windows Notepad.
                .on_mouse_down(MouseButton::Middle, move |_, window, cx| {
                    cx.stop_propagation();
                    on_middle_close(index, window, cx);
                })
                .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                    // The press would otherwise take the keys from the menu that opens.
                    window.prevent_default();
                    cx.stop_propagation();
                    on_context_menu(index, event.position, window, cx);
                })
                .child(div().flex_1().min_w_0().truncate().child(tab.title))
                .map(|tab_div| {
                    let close = close_button(index, active, on_close);
                    if active || tab.dirty {
                        // The selected tab shows its close button, and a tab with unsaved
                        // changes its dot, so both keep the button's place after the name.
                        // On hover the button replaces the dot.
                        tab_div.child(
                            close
                                .relative()
                                .when(tab.dirty, |close| {
                                    close
                                        .child(
                                            div()
                                                .absolute()
                                                .size_1p5()
                                                .rounded_full()
                                                .bg(color::signature())
                                                .group_hover(group.clone(), |s| s.invisible()),
                                        )
                                        .child(
                                            div()
                                                .absolute()
                                                .invisible()
                                                .group_hover(group, |s| s.visible())
                                                .child(close_icon(close_group_of(index))),
                                        )
                                })
                                .when(!tab.dirty, |close| {
                                    close.child(close_icon(close_group_of(index)))
                                }),
                        )
                    } else {
                        // Any other tab gives the button's place to its name, which a shrunk
                        // tab needs, and lays the button over the end of the name on hover,
                        // with a fade so the name does not end in a cut character.
                        tab_div.child(
                            div()
                                .absolute()
                                .top_0()
                                .right_0()
                                .h_full()
                                .flex()
                                // Transparent rather than hidden: a hidden button drops its
                                // handlers, and a press held off the tab would then never end.
                                .opacity(0.)
                                .group_hover(group, |s| s.opacity(1.))
                                .child(div().w(size::TAB_CLOSE_FADE).h_full().bg(linear_gradient(
                                    90.,
                                    linear_color_stop(color::tab_hover_bg_clear(), 0.),
                                    linear_color_stop(color::tab_hover_bg(), 1.),
                                )))
                                .child(
                                    div()
                                        .h_full()
                                        .flex()
                                        .items_center()
                                        .pr(size::TAB_PADDING_RIGHT)
                                        .bg(color::tab_hover_bg())
                                        .child(close.child(close_icon(close_group_of(index)))),
                                ),
                        )
                    }
                })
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
                    .bg(color::accent())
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
                    .when(self.toggle_room > Pixels::ZERO, |bar| {
                        bar.child(div().flex_none().w(self.toggle_room))
                    })
                    .when_some(self.on_toggle_sidebar, |bar, on_toggle| {
                        // Before the left arrow, a line keeps the toggle apart from the arrows
                        // that move the tabs, as the sidebar's border does while it is open.
                        bar.child(app_mark).child(
                            div()
                                .flex_none()
                                .h_full()
                                .flex()
                                .items_center()
                                .px_1()
                                .when(arrows, |toggle| {
                                    toggle.border_r_1().border_color(color::border())
                                })
                                .child(icon_button(
                                    "toggle-sidebar",
                                    sidebar_toggle_icon(),
                                    rest,
                                    super::sidebar::OPEN_LABEL,
                                    on_toggle,
                                )),
                        )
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
                    .child(
                        div()
                            .flex_none()
                            .pl(size::NEW_TAB_PADDING_LEFT)
                            .pr(size::NEW_TAB_PADDING_RIGHT)
                            .child(icon_button(
                                "new-tab",
                                icon(TAB_ADD, size::ICON),
                                rest,
                                "新しいタブ（Ctrl+T）",
                                self.on_new,
                            )),
                    ),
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
/// column. Folders are quiet; the file name is a step brighter, below the body text.
#[derive(IntoElement)]
pub struct Breadcrumb {
    segments: Vec<SharedString>,
    /// The text's, which it lines up with.
    column: TextColumn,
    /// How much of the column's right end the action bar lies over.
    covered: Pixels,
}

impl Breadcrumb {
    pub fn new(segments: Vec<SharedString>, column: TextColumn, covered: Pixels) -> Self {
        Self {
            segments,
            column,
            covered,
        }
    }
}

impl RenderOnce for Breadcrumb {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        // One line of text, cut at the start when too long: a file outside the Vault shows
        // its absolute path, and the file name at the end must stay visible.
        let line = self.segments.last().map(|name| {
            // Two spaces each side keep the spacing the separate segments used to have.
            let text = self.segments.join("  /  ");
            let name = text.len() - name.len()..text.len();
            let bright = HighlightStyle {
                color: Some(color::chrome_text_current().into()),
                ..HighlightStyle::default()
            };
            StyledText::new(text).with_highlights([(name, bright)])
        });
        div()
            .flex_none()
            .h(size::BREADCRUMB_HEIGHT)
            .flex()
            .items_center()
            .bg(color::surface_bg())
            .map(|area| {
                self.column.place(
                    area,
                    div()
                        .pr(self.covered)
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis_start()
                        .text_size(text::UI_SMALL)
                        .text_color(color::chrome_text_quiet())
                        .children(line),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use gpui::px;

    use super::{TabDrop, tab_min_width, tab_width};
    use crate::theme::size;

    #[test]
    fn a_tab_fits_its_name_between_the_bounds() {
        assert_eq!(tab_width(px(20.)), size::TAB_MIN_WIDTH);
        // The name, rounded up, with the padding, the gap and the close button.
        assert_eq!(tab_width(px(100.4)), px(145.));
        assert_eq!(tab_width(px(400.)), size::TAB_MAX_WIDTH);
    }

    /// A shrunk tab leaves its name the same room whether or not it keeps the close button's
    /// place, and a tab never grows to shrink.
    #[test]
    fn a_shrunk_tab_leaves_its_name_the_same_room() {
        let name = |width, keeps_button| {
            let button = if keeps_button {
                size::TAB_GAP + size::TAB_CLOSE_BUTTON
            } else {
                px(0.)
            };
            width - size::TAB_PADDING_X - size::TAB_PADDING_RIGHT - button
        };
        let plain = tab_min_width(size::TAB_MAX_WIDTH, false);
        let with_button = tab_min_width(size::TAB_MAX_WIDTH, true);
        assert_eq!(plain, size::TAB_SHRUNK_MIN_WIDTH);
        assert_eq!(name(plain, false), name(with_button, true));
        assert_eq!(
            tab_min_width(size::TAB_MIN_WIDTH, true),
            size::TAB_MIN_WIDTH
        );
    }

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
