//! Toggleable left sidebar: a header with the folder name and the buttons that make a note
//! or a folder, then the file tree or a message, a footer with the settings button, and the
//! strip over its right border that changes its width. [`Slide`] opens and closes it.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Pixels, Point, Render, RenderOnce,
    Rgba, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder, px,
};

use super::tab_bar::{
    ClickHandler, icon_button, plain_icon_button, sidebar_toggle_icon, title_row_min_width,
};
use super::title_bar::{self, drag_area};
use super::tooltip::Tooltip;
use super::{OpenFile, icon};
use crate::assets::icon::{FILE_ADD, FOLDER_ADD, SETTINGS, VAULT};
use crate::theme::{color, motion, size, text};

type KeyHandler = Rc<dyn Fn(&KeyDownEvent, &mut Window, &mut App)>;
type MenuHandler = Rc<dyn Fn(Point<Pixels>, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Sidebar {
    title: Option<SharedString>,
    /// Shown when there is nothing to list. Each phrase wraps as a unit, so Japanese text
    /// breaks between phrases instead of in the middle of a word.
    empty_message: Vec<SharedString>,
    /// Under the message, a button that asks for a file to open.
    open_button: bool,
    body: Option<AnyElement>,
    on_toggle: Option<ClickHandler>,
    /// The tree shows the Vault, so the header marks its name as the Vault's.
    vault: bool,
    /// The scrim of the dialog or box open over the window, which dims the toggle.
    dim: Option<Rgba>,
    width: Pixels,
    /// Taken by the part under the header, so the keys reach the tree.
    focus: Option<FocusHandle>,
    on_key_down: Option<KeyHandler>,
    /// The header's buttons for a new note and a new folder.
    on_new: Option<(ClickHandler, ClickHandler)>,
    /// A right click under the header, outside the tree's items.
    on_context_menu: Option<MenuHandler>,
    on_settings: Option<ClickHandler>,
}

impl Sidebar {
    pub fn new(
        title: Option<SharedString>,
        empty_message: impl IntoIterator<Item = impl Into<SharedString>>,
    ) -> Self {
        Self {
            title,
            empty_message: empty_message.into_iter().map(Into::into).collect(),
            open_button: false,
            body: None,
            on_toggle: None,
            vault: false,
            dim: None,
            width: size::SIDEBAR_WIDTH,
            focus: None,
            on_key_down: None,
            on_new: None,
            on_context_menu: None,
            on_settings: None,
        }
    }

    /// Shows the header's buttons for a new note and a new folder.
    pub fn on_new(
        mut self,
        note: impl Fn(&mut Window, &mut App) + 'static,
        folder: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_new = Some((Rc::new(note), Rc::new(folder)));
        self
    }

    /// A right click under the header, where the tree has no item, opens the tree's menu at
    /// the pointer.
    pub fn on_context_menu(
        mut self,
        f: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_context_menu = Some(Rc::new(f));
        self
    }

    /// Shows the footer's settings button.
    pub fn on_settings(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_settings = Some(Rc::new(f));
        self
    }

    /// The width it is drawn at, border included (see [`docked_width`] and
    /// [`overlay_width`]).
    pub fn width(mut self, width: Pixels) -> Self {
        self.width = width;
        self
    }

    /// The part under the header takes `focus` when clicked, and passes the keys pressed
    /// while it has focus to `on_key_down`.
    pub fn focus(
        mut self,
        focus: FocusHandle,
        on_key_down: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.focus = Some(focus);
        self.on_key_down = Some(Rc::new(on_key_down));
        self
    }

    /// Dims the toggle under `scrim` while a dialog or box is open (see [`title_bar::dim`]).
    pub fn dimmed(mut self, scrim: Option<Rgba>) -> Self {
        self.dim = scrim;
        self
    }

    pub fn vault(mut self, vault: bool) -> Self {
        self.vault = vault;
        self
    }

    pub fn open_button(mut self, shown: bool) -> Self {
        self.open_button = shown;
        self
    }

    /// Shown instead of the message.
    pub fn body(mut self, body: AnyElement) -> Self {
        self.body = Some(body);
        self
    }

    /// The header keeps the toggle at the window's top-left corner, where the tab bar
    /// shows it while the sidebar is closed. Without this, its place stays empty (see
    /// [`sliding_toggle`]).
    pub fn on_toggle(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Sidebar {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let rest = title_bar::under_scrim(title_bar::icon_color(window), self.dim);
        let app_mark = title_bar::app_mark("sidebar-mark", window, self.dim);
        div()
            .flex_none()
            .w(self.width)
            .h_full()
            .flex()
            .flex_col()
            .bg(color::chrome_bg())
            .border_r_1()
            .border_color(color::border())
            .text_size(text::UI)
            .child(
                div()
                    .flex_none()
                    .h(size::TAB_BAR_HEIGHT)
                    .pr_1()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_color(color::chrome_text_quiet())
                    .child(app_mark)
                    .map(|header| match self.on_toggle {
                        Some(on_toggle) => header.child(icon_button(
                            "toggle-sidebar",
                            sidebar_toggle_icon(),
                            rest,
                            CLOSE_LABEL,
                            on_toggle,
                        )),
                        None => header.child(div().flex_none().size(size::ICON_BUTTON)),
                    })
                    .child(
                        // The name, with the Vault mark, set apart from the toggle so the
                        // mark does not read as a second button. The header is part of the
                        // title bar, so the name's room moves the window.
                        drag_area("sidebar-drag")
                            .flex_1()
                            .min_w_0()
                            .pl_2()
                            .flex()
                            .items_center()
                            .gap(size::TREE_ICON_GAP)
                            .when(self.vault, |name| {
                                name.child(
                                    icon(VAULT, size::ICON)
                                        .text_color(color::chrome_markdown_icon()),
                                )
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(color::chrome_text())
                                    .children(self.title),
                            ),
                    )
                    .when_some(self.on_new, |header, (note, folder)| {
                        header
                            .child(icon_button(
                                "new-note",
                                icon(FILE_ADD, size::ICON),
                                rest,
                                "新しいノート",
                                note,
                            ))
                            .child(icon_button(
                                "new-folder",
                                icon(FOLDER_ADD, size::ICON),
                                rest,
                                "新しいフォルダ",
                                folder,
                            ))
                    }),
            )
            .child(
                div()
                    .id("sidebar-body")
                    .flex_1()
                    .min_h_0()
                    .when_some(self.focus, |body, focus| body.track_focus(&focus))
                    .when_some(self.on_key_down, |body, on_key_down| {
                        body.on_key_down(move |event, window, cx| on_key_down(event, window, cx))
                    })
                    .when_some(self.on_context_menu, |body, on_context_menu| {
                        body.on_mouse_down(MouseButton::Right, move |event, window, cx| {
                            // The press would otherwise hand the keys back to the tree, away
                            // from the menu that has just opened.
                            window.prevent_default();
                            on_context_menu(event.position, window, cx)
                        })
                    })
                    .map(|body| match self.body {
                        Some(tree) => body.child(tree),
                        None => body.child(
                            div()
                                .size_full()
                                .px(size::SIDEBAR_MESSAGE_PADDING_X)
                                // Line up with the first line of the editor in Notepad mode.
                                .pt(size::ACTION_BAR_HEIGHT)
                                .flex()
                                .flex_wrap()
                                .content_start()
                                .text_color(color::chrome_text_quiet())
                                .text_size(text::UI_SMALL)
                                .children(
                                    self.empty_message
                                        .into_iter()
                                        .map(|phrase| div().whitespace_nowrap().child(phrase)),
                                )
                                .when(self.open_button, |message| {
                                    message.child(div().w_full().pt_3().flex().child(open_button()))
                                }),
                        ),
                    }),
            )
            .children(self.on_settings.map(|on_settings| {
                // Right under the toggle, in a strip as high as the header.
                div()
                    .flex_none()
                    .h(size::SIDEBAR_FOOTER_HEIGHT)
                    .px_1()
                    .flex()
                    .items_center()
                    .child(
                        plain_icon_button(
                            "settings",
                            icon(SETTINGS, size::ICON),
                            color::chrome_icon(),
                            on_settings,
                        )
                        .tooltip(Tooltip::above_sidebar_footer("設定（Ctrl+,）")),
                    )
            }))
    }
}

pub const OPEN_LABEL: &str = "サイドバーを開く（Ctrl+B）";
const CLOSE_LABEL: &str = "サイドバーを閉じる（Ctrl+B）";

/// The sidebar on its way open or closed.
#[derive(Clone, Copy)]
pub struct Slide {
    /// How far open it was at `start`: 0 is closed, 1 is open.
    from: f32,
    opening: bool,
    start: Instant,
}

impl Slide {
    /// From `from`, which is part of the way when the toggle is pressed again during a slide.
    pub fn new(from: f32, opening: bool, start: Instant) -> Self {
        Self {
            from,
            opening,
            start,
        }
    }

    pub fn opening(&self) -> bool {
        self.opening
    }

    fn end(&self) -> f32 {
        if self.opening { 1. } else { 0. }
    }

    /// Part of the way takes that part of the time, so turning back is not slower.
    fn duration(&self) -> Duration {
        let whole = if self.opening {
            motion::SIDEBAR_OPEN
        } else {
            motion::SIDEBAR_CLOSE
        };
        whole.mul_f32((self.end() - self.from).abs())
    }

    pub fn done(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.start) >= self.duration()
    }

    /// How far open it is. It sets off softly, gets most of the way early and settles into
    /// place.
    pub fn openness(&self, now: Instant) -> f32 {
        if self.done(now) {
            return self.end();
        }
        let passed = now.saturating_duration_since(self.start).as_secs_f32();
        let time = passed / self.duration().as_secs_f32();
        let left = (1. - time.powf(1.4)).powi(3);
        self.end() + (self.from - self.end()) * left
    }
}

/// `sidebar`, `width` wide, as far open as `openness`. It stays where it is and is uncovered
/// from the left, so no name in it moves. Nothing in it can be pressed on its way out.
pub fn sliding(sidebar: Sidebar, width: Pixels, openness: f32, opening: bool) -> Div {
    div()
        .flex_none()
        .relative()
        // Whole pixels, so the text beside it stays sharp.
        .w((width * openness).round())
        .h_full()
        .overflow_hidden()
        .bg(color::chrome_bg())
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .h_full()
                .opacity(openness)
                .child(sidebar),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .right_0()
                .h_full()
                .w(size::BORDER)
                .bg(color::border()),
        )
        .when(!opening, |sidebar| {
            sidebar.child(div().absolute().inset_0().occlude())
        })
}

/// The app's mark and the toggle while the sidebar slides: at rest they are in the sidebar's
/// header or in the tab bar, at this same place, but neither has all of them on the way.
pub fn sliding_toggle(
    app_mark: impl IntoElement,
    rest: Rgba,
    opening: bool,
    on_toggle: ClickHandler,
) -> Div {
    div()
        .absolute()
        .top_0()
        .left_0()
        .h(size::TAB_BAR_HEIGHT)
        .w(size::SIDEBAR_TOGGLE_ROOM)
        .flex()
        .items_center()
        .gap_1()
        .child(app_mark)
        .child(icon_button(
            "toggle-sidebar",
            sidebar_toggle_icon(),
            rest,
            if opening { CLOSE_LABEL } else { OPEN_LABEL },
            on_toggle,
        ))
}

/// Does what Ctrl+O does, for those who look for something to click.
fn open_button() -> impl IntoElement {
    div()
        .id("open-file")
        .h(size::BUTTON_HEIGHT)
        .px(size::BUTTON_PADDING_X)
        .flex()
        .items_center()
        .rounded(size::BUTTON_RADIUS)
        .cursor_pointer()
        .text_color(color::chrome_text_current())
        .bg(color::button())
        .hover(|button| button.bg(color::button_hover()))
        .child("ファイルを開く")
        .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenFile), cx))
}

/// The width the sidebar takes beside the text: the width chosen by dragging its edge,
/// narrowed in a narrow window so the title row keeps a tab in view (see
/// [`title_row_min_width`]). The chosen width comes back once the window is wide enough
/// again. `None` when not even the least width fits: a sidebar narrower than that would cut
/// the names in the tree down to a character or two, so it hides instead, and opening it
/// lays it over the text (see [`overlay_width`]).
pub fn docked_width(chosen: Pixels, window_width: Pixels) -> Option<Pixels> {
    let room = window_width - title_row_min_width();
    (room >= size::SIDEBAR_MIN_WIDTH).then(|| chosen.min(room))
}

/// The width of the sidebar laid over the text in a window too narrow for it beside the
/// text: the chosen width, leaving as much of the window uncovered as the least width.
pub fn overlay_width(chosen: Pixels, window_width: Pixels) -> Pixels {
    chosen.min(window_width - size::SIDEBAR_MIN_WIDTH)
}

/// The width to choose when the sidebar's edge is dragged to `x`, in whole pixels, or `None`
/// to keep `chosen`: when a window too narrow for the width shows the sidebar squeezed, a
/// drag that cannot move the border would otherwise replace the chosen width with the
/// squeezed one, or with the least width, without a sign on screen.
pub fn width_after_drag(chosen: Pixels, x: Pixels, window_width: Pixels) -> Option<Pixels> {
    let room = (window_width - title_row_min_width()).floor();
    let width = x
        .round()
        .min(size::SIDEBAR_MAX_WIDTH)
        .min(room)
        .max(size::SIDEBAR_MIN_WIDTH);
    let docked = |width| docked_width(width, window_width).unwrap_or_default();
    let moved = docked(width) - docked(chosen);
    (moved.abs() >= px(1.)).then_some(width)
}

/// A width read from the session, which another version may have written with other bounds.
pub fn restored_width(width: u16) -> Pixels {
    px(f32::from(width)).clamp(size::SIDEBAR_MIN_WIDTH, size::SIDEBAR_MAX_WIDTH)
}

/// What a drag of the sidebar's edge carries.
pub struct SidebarResize;

/// Follows the pointer while the edge is dragged: nothing, as the sidebar shows the width.
struct NoGhost;

impl Render for NoGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

/// The strip over the border of a sidebar `width` wide, below the header, which belongs to
/// the title bar. Dragging it sends [`SidebarResize`] moves, which the window turns into a
/// width; `grab` gets how far right of the border the press was, so the border keeps that
/// distance from the pointer instead of jumping to it. GPUI starts a drag at the first move
/// after the press and measures from there, which a quick drag puts well past the press, so
/// the press itself is measured. That first move starts the drag but sends no move of its
/// own, so it goes to `on_resize` with the pointer's x; a quick flick may have no other. A
/// double-click calls `on_reset`. It is placed over the editor, which would take the half
/// on its side.
pub fn resize_handle(
    width: Pixels,
    grab: Rc<Cell<Pixels>>,
    on_resize: impl Fn(Pixels, &mut Window, &mut App) + 'static,
    on_reset: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id("sidebar-resize")
        .absolute()
        .top(size::TAB_BAR_HEIGHT)
        .bottom_0()
        .left(width - size::SIDEBAR_RESIZE_HANDLE / 2.)
        .w(size::SIDEBAR_RESIZE_HANDLE)
        .cursor_col_resize()
        .occlude()
        .on_any_mouse_down(title_bar::keep_focus)
        .on_mouse_down(MouseButton::Left, move |event, _, _| {
            grab.set(event.position.x - width);
        })
        .on_drag(SidebarResize, move |_, _, window, cx| {
            on_resize(window.mouse_position().x, window, cx);
            cx.new(|_| NoGhost)
        })
        .on_click(move |event, window, cx| {
            if event.click_count() == 2 {
                on_reset(window, cx);
            }
        })
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use gpui::px;

    use super::{
        Slide, docked_width, overlay_width, restored_width, title_row_min_width, width_after_drag,
    };
    use crate::theme::{motion, size};

    #[test]
    fn a_slide_runs_from_closed_to_open_and_stops_there() {
        let start = Instant::now();
        let slide = Slide::new(0., true, start);
        assert_eq!(slide.openness(start), 0.);
        let halfway = slide.openness(start + motion::SIDEBAR_OPEN / 2);
        assert!(halfway > 0.5 && halfway < 1.);
        assert!(!slide.done(start + motion::SIDEBAR_OPEN / 2));
        assert!(slide.done(start + motion::SIDEBAR_OPEN));
        assert_eq!(slide.openness(start + Duration::from_secs(60)), 1.);
    }

    /// Pressing the toggle again on the way turns back from there, without a jump and in the
    /// part of the time that is left to cover.
    #[test]
    fn a_slide_turns_back_from_where_it_was() {
        let start = Instant::now();
        let turn = start + motion::SIDEBAR_OPEN / 4;
        let openness = Slide::new(0., true, start).openness(turn);
        let back = Slide::new(openness, false, turn);
        assert_eq!(back.openness(turn), openness);
        assert!(back.done(turn + motion::SIDEBAR_CLOSE.mul_f32(openness)));
        assert_eq!(back.openness(turn + motion::SIDEBAR_CLOSE), 0.);
    }

    /// Already there: over at once, without dividing by a duration of zero.
    #[test]
    fn a_slide_with_no_way_to_go_is_done() {
        let start = Instant::now();
        assert!(Slide::new(1., true, start).done(start));
        assert_eq!(Slide::new(1., true, start).openness(start), 1.);
    }

    #[test]
    fn a_wide_window_shows_the_chosen_width() {
        assert_eq!(docked_width(px(300.), px(1200.)), Some(px(300.)));
    }

    #[test]
    fn a_narrow_window_narrows_the_sidebar_to_keep_a_tab_in_view() {
        let window = size::SIDEBAR_MIN_WIDTH + title_row_min_width() + px(16.);
        let docked = docked_width(size::SIDEBAR_WIDTH, window).unwrap();
        assert!(docked < size::SIDEBAR_WIDTH);
        assert_eq!(window - docked, title_row_min_width());
    }

    /// Below the least width the sidebar leaves the text alone, and is laid over it when
    /// opened, at the chosen width but leaving part of the window uncovered.
    #[test]
    fn a_window_too_narrow_for_the_least_width_lays_the_sidebar_over_the_text() {
        let least = size::SIDEBAR_MIN_WIDTH + title_row_min_width();
        assert_eq!(
            docked_width(size::SIDEBAR_WIDTH, least),
            Some(size::SIDEBAR_MIN_WIDTH)
        );
        assert_eq!(docked_width(size::SIDEBAR_WIDTH, least - px(0.5)), None);
        assert_eq!(
            docked_width(size::SIDEBAR_WIDTH, size::WINDOW_MIN_WIDTH),
            None
        );
        assert_eq!(
            overlay_width(size::SIDEBAR_WIDTH, size::WINDOW_MIN_WIDTH),
            size::SIDEBAR_WIDTH
        );
        assert_eq!(
            overlay_width(size::SIDEBAR_MAX_WIDTH, size::WINDOW_MIN_WIDTH),
            size::WINDOW_MIN_WIDTH - size::SIDEBAR_MIN_WIDTH
        );
    }

    #[test]
    fn a_dragged_width_stays_within_the_bounds() {
        let (chosen, window) = (size::SIDEBAR_WIDTH, px(1600.));
        let drag = |x| width_after_drag(chosen, px(x), window);
        assert_eq!(drag(10.), Some(size::SIDEBAR_MIN_WIDTH));
        assert_eq!(drag(5000.), Some(size::SIDEBAR_MAX_WIDTH));
        assert_eq!(drag(300.4), Some(px(300.)));
        assert_eq!(drag(240.4), None);
        // Past the room a narrow window has, the width stops where the title row begins.
        assert_eq!(
            width_after_drag(chosen, px(500.), px(700.)),
            Some(px(700.) - title_row_min_width())
        );
    }

    /// A squeezed sidebar keeps the chosen width unless the drag moves its border.
    #[test]
    fn a_drag_that_cannot_move_the_border_keeps_the_chosen_width() {
        let chosen = px(400.);
        // Too narrow for even the least width: the border cannot move at all.
        assert_eq!(
            width_after_drag(chosen, px(300.), size::WINDOW_MIN_WIDTH),
            None
        );
        // The border is already at the room's end, so a drag to the right changes nothing,
        // even when the window's width is not a whole number.
        let window = title_row_min_width() + px(216.);
        assert_eq!(width_after_drag(chosen, px(300.), window), None);
        assert_eq!(width_after_drag(chosen, px(300.), window + px(0.5)), None);
        // A drag to the left moves it, and that becomes the chosen width.
        assert_eq!(width_after_drag(chosen, px(200.), window), Some(px(200.)));
    }

    #[test]
    fn a_restored_width_is_brought_within_the_bounds() {
        assert_eq!(restored_width(300), px(300.));
        assert_eq!(restored_width(0), size::SIDEBAR_MIN_WIDTH);
        assert_eq!(restored_width(u16::MAX), size::SIDEBAR_MAX_WIDTH);
    }
}
