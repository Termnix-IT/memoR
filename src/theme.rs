//! Colors, fonts and sizes. UI code takes every visual value from here (see DESIGN.md §3).

use gpui::{
    App, Font, FontFallbacks, FontWeight, Global, Pixels, Rgba, SharedString, font, px, rgb, rgba,
};

/// Palette. `CHROME_BG` is the sidebar / tab bar, `SURFACE_BG` the editor and the active tab.
pub mod color {
    use super::*;

    pub fn chrome_bg() -> Rgba {
        rgb(0x161616)
    }
    /// `chrome_bg` fully transparent: the far end of the fade where tabs are cut off.
    pub fn chrome_bg_clear() -> Rgba {
        Rgba {
            a: 0.,
            ..chrome_bg()
        }
    }
    pub fn surface_bg() -> Rgba {
        rgb(0x1E1E1E)
    }
    pub fn border() -> Rgba {
        rgb(0x2A2A2A)
    }
    pub fn text() -> Rgba {
        rgb(0xDCDCDC)
    }
    /// Brighter than the original #7A7A7A, so it meets WCAG AA (4.8:1) on the editor.
    pub fn text_muted() -> Rgba {
        rgb(0x8A8A8A)
    }
    /// Names in the file tree: quieter than body text, so the open file stands out.
    pub fn text_secondary() -> Rgba {
        rgb(0xA6A6A6)
    }
    /// Notices about something that failed: a muted warm tone, set apart without alarm.
    pub fn notice_error() -> Rgba {
        rgb(0xD7A982)
    }
    /// A control with nothing to do right now, such as a scroll arrow at the end.
    pub fn text_disabled() -> Rgba {
        rgb(0x555555)
    }
    /// White overlays, so hover and selection read the same on chrome and surface.
    pub fn hover_bg() -> Rgba {
        rgba(0xFFFFFF0F)
    }
    /// `hover_bg` over `chrome_bg`, opaque: behind a close button laid over the end of a
    /// hovered tab's name, which it hides.
    pub fn tab_hover_bg() -> Rgba {
        rgb(0x242424)
    }
    /// `tab_hover_bg` fully transparent: the far end of the fade before that button.
    pub fn tab_hover_bg_clear() -> Rgba {
        Rgba {
            a: 0.,
            ..tab_hover_bg()
        }
    }
    /// Twice `hover_bg`, so the row Enter opens stands apart from the one under the mouse.
    pub fn selected_bg() -> Rgba {
        rgba(0xFFFFFF1F)
    }
    /// Scrollbar thumbs, in the editor and in lists. The track stays transparent. Brighter
    /// than `selected_bg` over a surface, so a thumb over the selected row stays in view.
    pub fn scrollbar_thumb() -> Rgba {
        rgb(0x4A4A4A)
    }
    pub fn scrollbar_thumb_hover() -> Rgba {
        rgb(0x5A5A5A)
    }
    /// Body text at 16% opacity, so selection adds no new hue.
    pub fn selection() -> Rgba {
        rgba(0xDCDCDC29)
    }
    pub fn caret() -> Rgba {
        text()
    }
    /// The text of the current search match. Three layers of [`selection`] lie under it when
    /// the match is also selected, too light for [`text`] to keep 4.5:1.
    pub fn current_match_text() -> Rgba {
        rgb(0xFFFFFF)
    }
    /// The `#` of a Markdown heading, quieter than the heading text after it.
    pub fn heading_marker() -> Rgba {
        text_muted()
    }
    /// Dims the window behind a confirmation dialog or the Ctrl+P box, so either stands
    /// apart without a shadow.
    pub fn scrim() -> Rgba {
        rgba(0x0000008C)
    }
    /// Lighter than [`scrim`] behind the Ctrl+P box, which opens often and decides nothing.
    pub fn quick_open_scrim() -> Rgba {
        rgba(0x00000059)
    }
    /// The search bar's own border and those of its fields and buttons: a step lighter than
    /// [`border`], so the bar keeps its edge where it floats over the text.
    pub fn find_bar_border() -> Rgba {
        rgb(0x3A3A3A)
    }
    /// The border of the search bar field that has focus: bright enough (4.8:1 on the bar) to
    /// show where typing goes, without adding a hue.
    pub fn field_focus_border() -> Rgba {
        text_muted()
    }
    /// Outlines the tree row the keys act on while the tree has focus: the same color as
    /// [`field_focus_border`], as both mark where the keys go.
    pub fn focus_outline() -> Rgba {
        text_muted()
    }
    /// Frames a toggle that is on, such as "Aa" in the search bar, so it reads apart from a
    /// button under the pointer, which only gets [`hover_bg`]. Darker than
    /// [`field_focus_border`], so it does not pass for the field being typed in.
    pub fn toggle_on_border() -> Rgba {
        rgb(0x555555)
    }
    /// The border of a list that opens over the text, such as the encoding list: the same
    /// step lighter as the search bar's, for the same reason.
    pub fn menu_border() -> Rgba {
        find_bar_border()
    }
    /// Windows 11's close button: red under the pointer, a shade darker while pressed, with
    /// a white glyph on both.
    pub fn caption_close_hover() -> Rgba {
        rgb(0xC42B1C)
    }
    pub fn caption_close_pressed() -> Rgba {
        rgba(0xC42B1CE6)
    }
    pub fn caption_close_glyph() -> Rgba {
        rgb(0xFFFFFF)
    }
    /// The minimize and maximize buttons while pressed: fainter than [`hover_bg`], as in
    /// Windows 11.
    pub fn caption_pressed_bg() -> Rgba {
        rgba(0xFFFFFF0A)
    }
}

/// Fixed layout sizes in logical pixels.
pub mod size {
    use super::*;

    pub const TAB_BAR_HEIGHT: Pixels = px(36.);
    /// A tab fits its name between these widths while all tabs fit in the bar.
    pub const TAB_MIN_WIDTH: Pixels = px(120.);
    pub const TAB_MAX_WIDTH: Pixels = px(200.);
    /// How far tabs shrink when they do not fit, before the scroll arrows appear. A tab that
    /// keeps its close button's place stops that much wider.
    pub const TAB_SHRUNK_MIN_WIDTH: Pixels = px(100.);
    /// Padding before a tab's name.
    pub const TAB_PADDING_X: Pixels = px(12.);
    /// Padding after a tab's close button.
    pub const TAB_PADDING_RIGHT: Pixels = px(4.);
    /// Between a tab's name and its close button.
    pub const TAB_GAP: Pixels = px(8.);
    /// The close button's square, which also holds the unsaved dot.
    pub const TAB_CLOSE_BUTTON: Pixels = px(20.);
    /// The fade before a close button laid over the end of a tab's name.
    pub const TAB_CLOSE_FADE: Pixels = px(12.);
    /// Around the new-tab button, which sits after the last tab.
    pub const NEW_TAB_PADDING_LEFT: Pixels = px(8.);
    pub const NEW_TAB_PADDING_RIGHT: Pixels = px(4.);
    pub const STATUS_BAR_HEIGHT: Pixels = px(22.);
    /// The sidebar's width until its edge is dragged, and after a double-click on the edge.
    pub const SIDEBAR_WIDTH: Pixels = px(240.);
    /// How far the sidebar's edge can be dragged. A window too narrow for the least width
    /// beside the title row hides the sidebar, and opening it lays it over the text.
    pub const SIDEBAR_MIN_WIDTH: Pixels = px(160.);
    pub const SIDEBAR_MAX_WIDTH: Pixels = px(600.);
    /// The strip that takes the pointer over the sidebar's right border, centered on it.
    pub const SIDEBAR_RESIZE_HANDLE: Pixels = px(6.);
    pub const ICON_BUTTON: Pixels = px(28.);
    /// The width of a `border_*_1()` line, for layout math around one.
    pub const BORDER: Pixels = px(1.);
    /// The line between two inactive tabs, shorter than the tab and centered in it.
    pub const TAB_DIVIDER_HEIGHT: Pixels = px(16.);
    /// The fade over the end of the tab strip where tabs are cut off.
    pub const TAB_EDGE_FADE: Pixels = px(24.);
    /// The line marking where a dragged tab would land.
    pub const TAB_DROP_MARKER_WIDTH: Pixels = px(2.);
    pub const TAB_DROP_MARKER_HEIGHT: Pixels = px(20.);
    /// How opaque a dragged tab stays in its old place while it is over the tab bar.
    pub const DRAGGED_TAB_OPACITY: f32 = 0.5;
    /// UI icons, drawn at the size they were designed for so their 1px lines stay sharp.
    pub const ICON: Pixels = px(16.);
    /// The close icon, smaller so it sits quietly inside the tab.
    pub const TAB_CLOSE_ICON: Pixels = px(12.);
    pub const EDITOR_MIN_PADDING_X: Pixels = px(32.);
    pub const EDITOR_PADDING_TOP: Pixels = px(24.);
    pub const WINDOW_WIDTH: Pixels = px(960.);
    pub const WINDOW_HEIGHT: Pixels = px(680.);
    pub const WINDOW_MIN_WIDTH: Pixels = px(480.);
    pub const WINDOW_MIN_HEIGHT: Pixels = px(320.);
    /// The smallest gap left between the first window and the edges of the screen's work area.
    pub const WINDOW_SCREEN_MARGIN: Pixels = px(8.);
    pub const DIALOG_WIDTH: Pixels = px(360.);
    pub const DIALOG_PADDING: Pixels = px(20.);
    pub const DIALOG_RADIUS: Pixels = px(8.);
    pub const BUTTON_HEIGHT: Pixels = px(28.);
    pub const BUTTON_PADDING_X: Pixels = px(14.);
    pub const BUTTON_RADIUS: Pixels = px(4.);
    pub const BREADCRUMB_HEIGHT: Pixels = px(28.);
    pub const TREE_ROW_HEIGHT: Pixels = px(26.);
    /// Indent per folder level in the tree.
    pub const TREE_INDENT: Pixels = px(14.);
    /// Space between a tree row's icon and its name.
    pub const TREE_ICON_GAP: Pixels = px(6.);
    /// Between the mark of a failure notice and its text.
    pub const NOTICE_ICON_GAP: Pixels = px(6.);
    pub const TREE_PADDING_X: Pixels = px(10.);
    /// Space between the sidebar header and the first row of the tree.
    pub const TREE_PADDING_TOP: Pixels = px(4.);
    /// How far the outline of the row the keys act on sits inside the row: off the window's
    /// edge and the sidebar's border at the sides, and clear of the next row's background.
    pub const TREE_OUTLINE_INSET_X: Pixels = px(4.);
    pub const TREE_OUTLINE_INSET_Y: Pixels = px(1.);
    /// The space inside the frame of the field a name is typed in, in the tree, border
    /// included. The frame starts this much before where the name would, so typed text sits
    /// where the name was.
    pub const TREE_FIELD_PADDING_X: Pixels = px(4.);
    /// The menu that opens from the tree.
    pub const TREE_MENU_WIDTH: Pixels = px(200.);
    /// Space either side of the words the sidebar shows in place of the tree.
    pub const SIDEBAR_MESSAGE_PADDING_X: Pixels = px(16.);
    pub const QUICK_OPEN_WIDTH: Pixels = px(560.);
    /// Gap between the top of the window content and the Ctrl+P box: just below the tab
    /// bar, so the box covers the breadcrumb instead of cutting through its text.
    pub const QUICK_OPEN_TOP: Pixels = px(40.);
    pub const QUICK_OPEN_FIELD_HEIGHT: Pixels = px(40.);
    pub const QUICK_OPEN_ROW_HEIGHT: Pixels = px(30.);
    /// Space above and below the Ctrl+P list.
    pub const QUICK_OPEN_LIST_PADDING_Y: Pixels = px(4.);
    /// The Ctrl+P list grows up to this many rows, then scrolls.
    pub const QUICK_OPEN_VISIBLE_ROWS: usize = 12;
    /// The Vault search box, drawn like the Ctrl+P box but wider, for lines of text.
    pub const VAULT_SEARCH_WIDTH: Pixels = px(720.);
    pub const VAULT_SEARCH_VISIBLE_ROWS: usize = 14;
    /// Line numbers are right-aligned in at least this width, so the lines after them start
    /// together.
    pub const VAULT_SEARCH_LINE_NUMBER_WIDTH: Pixels = px(36.);
    pub const FIND_BAR_WIDTH: Pixels = px(440.);
    /// Gap between the search bar and the top and right edges of the editor.
    pub const FIND_BAR_MARGIN: Pixels = px(12.);
    pub const FIND_BAR_PADDING: Pixels = px(6.);
    /// Space between the controls of the search bar, and between its two rows.
    pub const FIND_BAR_GAP: Pixels = px(4.);
    /// Before the close button, and before "置換" so the two fields stay the same length.
    pub const FIND_CLOSE_GAP: Pixels = px(8.);
    pub const FIND_BAR_RADIUS: Pixels = px(6.);
    pub const FIND_FIELD_HEIGHT: Pixels = px(26.);
    pub const FIND_FIELD_PADDING_X: Pixels = px(6.);
    /// Room kept for the typed text when the search bar narrows; the count shrinks first.
    /// About as much as fits beside the buttons in the narrowest window with the sidebar open.
    pub const FIND_FIELD_MIN_TEXT: Pixels = px(28.);
    /// The square buttons of the search bar: the replace toggle, case, previous, next, close.
    pub const FIND_BUTTON: Pixels = px(26.);
    pub const TOOLTIP_PADDING_X: Pixels = px(8.);
    pub const TOOLTIP_PADDING_Y: Pixels = px(4.);
    /// A status bar item that can be clicked, such as the encoding. Its padding hangs into
    /// the gaps around it, so the text stays where a plain item's would be.
    pub const STATUS_BUTTON_HEIGHT: Pixels = px(18.);
    pub const STATUS_BUTTON_PADDING_X: Pixels = px(6.);
    /// The encoding list that opens above the status bar.
    pub const MENU_WIDTH: Pixels = px(248.);
    pub const MENU_PADDING: Pixels = px(4.);
    pub const MENU_ROW_HEIGHT: Pixels = px(26.);
    pub const MENU_ROW_PADDING_X: Pixels = px(8.);
    pub const MENU_RADIUS: Pixels = px(6.);
    /// Space inside the frame of a two-way switch, around and between its answers.
    pub const SEGMENT_INSET: Pixels = px(2.);
    /// The gap between the status bar item and the list above it.
    pub const MENU_OFFSET: Pixels = px(4.);
    /// Windows 11's caption buttons (minimize, maximize, close) are this wide.
    pub const CAPTION_BUTTON_WIDTH: Pixels = px(46.);
    /// The caption buttons' glyphs, at the size Windows 11 draws them.
    pub const CAPTION_GLYPH: Pixels = px(10.);
    /// The least empty room kept after the new-tab button, so the window can be moved by
    /// the title bar however many tabs are open.
    pub const TITLE_BAR_DRAG_MIN_WIDTH: Pixels = px(48.);
    /// The space between the check mark's column and the encoding name.
    pub const MENU_CHECK_GAP: Pixels = px(8.);
}

/// UI text sizes in logical pixels (body text lives in [`Theme`] because config can change it).
pub mod text {
    use super::*;

    pub const UI: Pixels = px(13.);
    pub const DIALOG_MESSAGE: Pixels = px(14.);
    pub const UI_SMALL: Pixels = px(12.);
    /// Markdown heading text in the editor; same size and color as the body, only heavier.
    pub const HEADING_WEIGHT: FontWeight = FontWeight::SEMIBOLD;
}

/// The fonts with the caption buttons' glyphs, best first: the one Windows 11 draws its own
/// caption buttons with, then the same glyphs at the same code points, as Windows 10 has them.
pub const CAPTION_FONT_FAMILIES: [&str; 2] = ["Segoe Fluent Icons", "Segoe MDL2 Assets"];

/// Preferred body fonts, best first.
pub const DEFAULT_FONT_FAMILIES: [&str; 3] = ["BIZ UDPGothic", "Noto Sans JP", "Yu Gothic UI"];

/// Values that depend on the machine (installed fonts) or on `config.toml`.
#[derive(Clone, Debug)]
pub struct Theme {
    /// Body font: the first installed family, with the rest as glyph fallbacks.
    pub font: Font,
    /// The body text size at 100% zoom.
    pub font_size: Pixels,
    /// Line height as a multiple of the font size.
    pub line_height: f32,
    /// The text column's width at 100% zoom.
    pub editor_max_width: Pixels,
    /// The body text's zoom in percent, between [`zoom::MIN`] and [`zoom::MAX`]. The column
    /// widens with it, so a line holds as many characters at any zoom.
    pub zoom: u16,
    /// The caption buttons' glyph font: the first of [`CAPTION_FONT_FAMILIES`] installed.
    pub caption_font: SharedString,
}

impl Global for Theme {}

impl Theme {
    pub fn global(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    pub fn global_mut(cx: &mut App) -> &mut Self {
        cx.global_mut::<Self>()
    }

    /// The body text size at the current zoom.
    pub fn text_size(&self) -> Pixels {
        self.font_size * self.zoom_factor()
    }

    /// The text column's width at the current zoom.
    pub fn column_width(&self) -> Pixels {
        self.editor_max_width * self.zoom_factor()
    }

    fn zoom_factor(&self) -> f32 {
        f32::from(self.zoom) / 100.
    }
}

/// Zooming the body text with Ctrl+Plus, Ctrl+Minus and Ctrl+wheel, in percent.
pub mod zoom {
    pub const DEFAULT: u16 = 100;
    pub const MIN: u16 = 50;
    pub const MAX: u16 = 300;
    pub const STEP: u16 = 10;
    /// A touchpad scrolls in pixels; this much scrolling with Ctrl held is one step.
    pub const TOUCHPAD_STEP: f32 = 50.;
    /// Spreading two fingers on a touchpad until the pinch has grown this many times is one
    /// step in; closing them as far is one step out.
    pub const PINCH_STEP: f32 = 1.1;

    /// One step in or out from `zoom`, kept within the limits.
    pub fn step(zoom: u16, zoom_in: bool) -> u16 {
        let next = if zoom_in {
            zoom.saturating_add(STEP)
        } else {
            zoom.saturating_sub(STEP)
        };
        clamp(next)
    }

    /// A recorded zoom, kept within the limits.
    pub fn clamp(zoom: u16) -> u16 {
        zoom.clamp(MIN, MAX)
    }
}

/// Builds the [`Theme`] global. `families` is tried in order; families that are not
/// installed are skipped because GPUI would otherwise fall back to its own default font.
pub fn init(cx: &mut App, families: &[String], font_size: f32, line_height: f32, max_width: f32) {
    let installed = cx.text_system().all_font_names();
    // Take the platform's spelling: config may differ in case, and GPUI matches exactly.
    let available: Vec<String> = families
        .iter()
        .filter_map(|family| {
            installed
                .iter()
                .find(|name| name.eq_ignore_ascii_case(family))
                .cloned()
        })
        .fold(Vec::new(), |mut unique, family| {
            if !unique.contains(&family) {
                unique.push(family);
            }
            unique
        });

    let mut body = match available.first() {
        Some(primary) => font(primary.clone()),
        // None of the preferred fonts exist: let the platform pick its UI font.
        None => font(".SystemUIFont"),
    };
    if available.len() > 1 {
        body.fallbacks = Some(FontFallbacks::from_fonts(available[1..].to_vec()));
    }

    // Looked up like the body font, so one installed only for the user counts too. Windows 10
    // and later have the second; were both missing, the glyphs would not show at all.
    let caption_font = CAPTION_FONT_FAMILIES
        .iter()
        .find_map(|family| {
            installed
                .iter()
                .find(|name| name.eq_ignore_ascii_case(family))
                .cloned()
        })
        .unwrap_or_else(|| CAPTION_FONT_FAMILIES[1].to_string());

    cx.set_global(Theme {
        font: body,
        font_size: px(font_size),
        line_height,
        editor_max_width: px(max_width),
        zoom: zoom::DEFAULT,
        caption_font: caption_font.into(),
    });
}

#[cfg(test)]
mod tests {
    use super::zoom;

    #[test]
    fn zoom_steps_stay_within_the_limits() {
        assert_eq!(zoom::step(100, true), 110);
        assert_eq!(zoom::step(100, false), 90);
        assert_eq!(zoom::step(zoom::MAX, true), zoom::MAX);
        assert_eq!(zoom::step(zoom::MIN, false), zoom::MIN);
        // A session written by hand may hold anything.
        assert_eq!(zoom::clamp(0), zoom::MIN);
        assert_eq!(zoom::clamp(1000), zoom::MAX);
        assert_eq!(zoom::step(55, false), zoom::MIN);
    }
}
