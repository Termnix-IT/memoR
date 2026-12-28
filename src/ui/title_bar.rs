//! The window's own title bar. The tab bar takes the place of the standard one: the caption
//! buttons sit at its right end, and its empty room moves the window. GPUI tells Windows
//! where these are (`WindowControlArea`), so Windows itself moves, maximizes and snaps the
//! window, as it does with its own title bar.

use gpui::{
    App, ClickEvent, Div, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    RenderOnce, Rgba, Stateful, StatefulInteractiveElement as _, Styled as _, Window,
    WindowControlArea, div,
};

use super::{icon, platform};
use crate::assets::icon::{APP_MARK_16, APP_MARK_24, APP_MARK_32};
use crate::theme::{Theme, color, size};

/// Windows 11's caption glyphs, at the same code points in both caption fonts.
const MINIMIZE: &str = "\u{E921}";
const MAXIMIZE: &str = "\u{E922}";
const RESTORE: &str = "\u{E923}";
const CLOSE: &str = "\u{E8BB}";

/// Empty room in the title bar: dragging it moves the window, double-clicking it maximizes
/// or restores the window, and right-clicking it opens the window menu. Only empty room may
/// get this: Windows takes a press anywhere over it, even over an element drawn on top, so a
/// tab inside it would move the window instead of being selected.
pub(super) fn drag_area(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .h_full()
        .window_control_area(WindowControlArea::Drag)
        .on_any_mouse_down(keep_focus)
        // Only a right-click that also began here, as over the standard title bar: a release
        // here after a press on a tab is not one.
        .on_aux_click(|event, window, cx| {
            if let ClickEvent::Mouse(click) = event
                && click.down.button == MouseButton::Right
                && click.up.button == MouseButton::Right
            {
                cx.stop_propagation();
                platform::show_window_menu(window, click.up.position, cx);
            }
        })
}

/// Keeps the keyboard focus where it is on a press that Windows handles: GPUI would otherwise
/// move it to the window, away from the text, and typing would go nowhere after the window was
/// moved or a caption button pressed. The press still goes on to Windows and to a layer that
/// closes on a click outside it. The sidebar's edge uses it too, for the same reason.
pub(super) fn keep_focus(_: &gpui::MouseDownEvent, window: &mut Window, _: &mut App) {
    window.prevent_default();
}

/// The color of the title bar's icons at rest: dimmed while another window is in use, so the
/// window that takes the keyboard can be told apart without a title, as with the standard
/// title bar. Tab names stay readable.
pub(super) fn icon_color(window: &Window) -> Rgba {
    if window.is_window_active() {
        color::chrome_icon()
    } else {
        color::chrome_icon_off()
    }
}

/// The app's mark at the window's top-left corner, where Windows shows the icon in its own title
/// bar. It is part of the empty room: it moves the window and has its menu. Drawn in one color,
/// it dims with the icons beside it.
pub(super) fn app_mark(id: &'static str, window: &Window, scrim: Option<Rgba>) -> Stateful<Div> {
    let glyph = match window.scale_factor() {
        scale if scale < 1.25 => APP_MARK_16,
        scale if scale < 1.75 => APP_MARK_24,
        _ => APP_MARK_32,
    };
    let rest = if window.is_window_active() {
        color::signature()
    } else {
        color::signature_off()
    };
    drag_area(id)
        .flex_none()
        .w(size::APP_MARK_ROOM)
        .pl(size::APP_MARK_INSET)
        .flex()
        .items_center()
        .child(icon(glyph, size::ICON).text_color(under_scrim(rest, scrim)))
}

/// Lays `scrim` over `controls`, the tabs and buttons of the title bar, while a dialog or a box
/// with that scrim is open over the window. They cannot be used then; the empty room and the
/// caption buttons can, so they keep their brightness.
pub(super) fn dim(controls: Div, scrim: Option<Rgba>) -> Div {
    match scrim {
        Some(scrim) => controls
            .relative()
            .child(div().absolute().inset_0().bg(scrim)),
        None => controls,
    }
}

/// `color` as it shows under `scrim`, for a lone icon whose room stays bright: a scrim laid
/// over the icon alone would show as a dark square.
pub(super) fn under_scrim(color: Rgba, scrim: Option<Rgba>) -> Rgba {
    let Some(scrim) = scrim else {
        return color;
    };
    let keep = 1. - scrim.a;
    Rgba {
        r: color.r * keep + scrim.r * scrim.a,
        g: color.g * keep + scrim.g * scrim.a,
        b: color.b * keep + scrim.b * scrim.a,
        a: color.a,
    }
}

/// The scrim of a dialog or box, from the bottom of the title bar down; the title bar dims only
/// what cannot be used (see [`dim`]).
pub(super) fn scrim_below(scrim: Rgba) -> Div {
    div()
        .absolute()
        .top(size::TAB_BAR_HEIGHT)
        .left_0()
        .right_0()
        .bottom_0()
        .bg(scrim)
}

/// A layer over the band along the window's top edge where Windows resizes the window, so
/// what is drawn under it does not take the press too. A tab would take it as the start of a
/// drag, and since Windows keeps the release for itself, the tab would follow the pointer after
/// the resize with no button held; the window itself would take the keyboard focus. There is
/// no band while the window is maximized.
pub(super) fn top_resize_band(window: &Window) -> Option<Div> {
    platform::top_resize_band(window).map(|height| {
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(height)
            .occlude()
    })
}

/// The title bar's empty room and caption buttons, laid again over a layer that covers the
/// window: a dialog, the Ctrl+P box, the line box or the encoding list. Without it the layer
/// would take every press over the title bar, so the window could not be moved or closed while
/// the layer is open, as it can with the standard title bar. A layer that closes on a click
/// outside it still closes, as its press goes on to the layer as well. The caption buttons are
/// drawn again, as the layer takes the hover and presses from the window's own.
pub(super) fn over_layer() -> Div {
    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(size::TAB_BAR_HEIGHT)
        // Laid out from the right, so the buttons come first and win the pixel they share
        // with the empty room at fractional scales.
        .flex()
        .flex_row_reverse()
        .child(CaptionButtons)
        .child(drag_area("layer-drag").flex_1())
}

/// Minimize, maximize (or restore) and close, drawn as in Windows 11. Windows handles their
/// clicks, shows Snap Layouts over the maximize button and shows its own tooltips over the
/// other two, as with the standard title bar, so they get no tooltip of memoR's: it would
/// show beside Windows' one. The glyphs dim while another window is active, as the standard
/// title bar's do; with the title text gone, that is what shows which window has the
/// keyboard.
#[derive(IntoElement)]
pub struct CaptionButtons;

impl RenderOnce for CaptionButtons {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let font = Theme::global(cx).caption_font.clone();
        let glyph = icon_color(window);
        let button = move |id: &'static str, area: WindowControlArea, symbol: &'static str| {
            div()
                .id(id)
                .flex_none()
                .w(size::CAPTION_BUTTON_WIDTH)
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .window_control_area(area)
                .on_any_mouse_down(keep_focus)
                .font_family(font.clone())
                .text_size(size::CAPTION_GLYPH)
                .text_color(glyph)
                .child(symbol)
        };
        let maximize = if window.is_maximized() {
            RESTORE
        } else {
            MAXIMIZE
        };
        let minimize = button("caption-minimize", WindowControlArea::Min, MINIMIZE);
        let maximize = button("caption-maximize", WindowControlArea::Max, maximize);
        let close = button("caption-close", WindowControlArea::Close, CLOSE)
            .hover(|style| {
                style
                    .bg(color::caption_close_hover())
                    .text_color(color::caption_close_glyph())
            })
            .active(|style| {
                style
                    .bg(color::caption_close_pressed())
                    .text_color(color::caption_close_glyph())
            });
        div()
            .flex_none()
            .h_full()
            .flex()
            .children([minimize, maximize].map(|button| {
                button
                    .hover(|style| style.bg(color::hover_bg()).text_color(color::text()))
                    .active(|style| {
                        style
                            .bg(color::caption_pressed_bg())
                            .text_color(color::text())
                    })
            }))
            .child(close)
    }
}
