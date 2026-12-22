//! Colors, fonts and sizes. UI code takes every visual value from here (see DESIGN.md §3).

use gpui::{
    App, Font, FontFallbacks, FontWeight, Global, Pixels, Rgba, SharedString, font, px, rgb, rgba,
};

/// Palette: warm ink surfaces with two accents. `accent`, an indigo grey, marks where the user
/// is (the open file, the caret, the focus, the selection); `amber` marks what asks for a look
/// (unsaved text, search matches). `CHROME_BG` is the sidebar / tab bar, `SURFACE_BG` the editor
/// and the active tab, `POPUP_BG` everything that opens over them.
pub mod color {
    use super::*;

    pub fn chrome_bg() -> Rgba {
        rgb(0x171615)
    }
    /// `chrome_bg` fully transparent: the far end of the fade where tabs are cut off.
    pub fn chrome_bg_clear() -> Rgba {
        clear(chrome_bg())
    }
    pub fn surface_bg() -> Rgba {
        rgb(0x1F1E1C)
    }
    /// Boxes, menus, dialogs, the search bar and tooltips: a step lighter than the surfaces
    /// they open over, so they stand in front without a shadow.
    pub fn popup_bg() -> Rgba {
        rgb(0x2B2926)
    }
    pub fn border() -> Rgba {
        rgb(0x2E2C29)
    }
    /// The edge of what has [`popup_bg`], and the lines and frames inside it.
    pub fn popup_border() -> Rgba {
        rgb(0x544F49)
    }
    pub fn text() -> Rgba {
        rgb(0xE2DFD9)
    }
    /// 5.5:1 on the editor and 4.8:1 on a popup.
    pub fn text_muted() -> Rgba {
        rgb(0x98948D)
    }
    /// Names in the file tree: quieter than body text, so the open file stands out. Also
    /// what muted text turns into on a hovered or selected row, where it needs more contrast.
    pub fn text_secondary() -> Rgba {
        rgb(0xACA8A1)
    }
    /// The lines the Vault search found: they are read as text, and have to hold the eye
    /// against the note that shows beside the box.
    pub fn text_found() -> Rgba {
        rgb(0xD4D0C9)
    }
    /// A control with nothing to do right now, such as a scroll arrow at the end.
    pub fn text_disabled() -> Rgba {
        rgb(0x7A766F)
    }

    /// Where the user is: the open tab, the caret, the frame of what has the focus.
    pub fn accent() -> Rgba {
        rgb(0x78A2B8)
    }
    /// What asks for a look: the unsaved dot, and the matches of a search.
    pub fn amber() -> Rgba {
        rgb(0xD4A36A)
    }
    /// Notices about something that failed. Redder than [`amber`], so neither passes for the
    /// other.
    pub fn notice_error() -> Rgba {
        rgb(0xD98276)
    }

    /// The text color, thinly, so hover adds no hue of its own.
    pub fn hover_bg() -> Rgba {
        rgba(0xE2DFD912)
    }
    /// `hover_bg` over `chrome_bg`, opaque: behind a close button laid over the end of a
    /// hovered tab's name, which it hides.
    pub fn tab_hover_bg() -> Rgba {
        rgb(0x252423)
    }
    /// `tab_hover_bg` fully transparent: the far end of the fade before that button.
    pub fn tab_hover_bg_clear() -> Rgba {
        clear(tab_hover_bg())
    }
    /// The open file in the tree and the row Enter picks: [`accent`] at 16%, so it differs
    /// from the row under the mouse in hue too, not only in lightness.
    pub fn selected_bg() -> Rgba {
        rgba(0x78A2B829)
    }
    /// A small button inside a row or a tab that is already lit by [`hover_bg`].
    pub fn nested_hover_bg() -> Rgba {
        rgba(0xE2DFD929)
    }
    /// Scrollbar thumbs, in the editor and in lists. The track stays transparent. Brighter
    /// than `selected_bg` over a surface, so a thumb over the selected row stays in view.
    pub fn scrollbar_thumb() -> Rgba {
        rgb(0x5A5650)
    }
    pub fn scrollbar_thumb_hover() -> Rgba {
        rgb(0x6C6760)
    }

    /// Selected text: [`accent`] at 24%.
    pub fn selection() -> Rgba {
        rgba(0x78A2B83D)
    }
    /// Takes the place of [`selection`] in the text while a search is open, as gpui-base
    /// paints the matches in the selection color: once, greyed, under every match, and once
    /// or twice more under the current one. [`amber`] at 17%.
    pub fn search_selection() -> Rgba {
        rgba(0xD4A36A2B)
    }
    /// Under every match, below what gpui-base paints. With that on top it shows as #58452C.
    pub fn match_bg() -> Rgba {
        rgb(0x473317)
    }
    /// The same under the current match, which shows as #825828, or as #906533 while the
    /// editor has the focus and the match is selected text too.
    pub fn current_match_bg() -> Rgba {
        rgb(0x663702)
    }
    /// The line under the current match.
    pub fn current_match_line() -> Rgba {
        rgb(0xE5B578)
    }
    /// The text of the current match, brighter than [`text`] to keep 4.5:1 over all of the
    /// layers above.
    pub fn current_match_text() -> Rgba {
        rgb(0xF5EFE6)
    }
    /// The letters that matched, in the Ctrl+P list and the Vault search.
    pub fn matched_letters() -> Rgba {
        rgb(0xE0B278)
    }
    pub fn caret() -> Rgba {
        accent()
    }

    /// Markdown: the text of a heading, a shade brighter than the body.
    pub fn heading() -> Rgba {
        rgb(0xF2EFE9)
    }
    /// Markdown's own characters at the start of a line: `#`, `-`, `1.`, `>`. [`accent`]
    /// dimmed, so they give the page its rhythm and leave the words in front.
    pub fn markdown_marker() -> Rgba {
        rgb(0x6F92A5)
    }
    /// Markdown's inline code: duller than [`amber`], so it does not pass for a match.
    pub fn code() -> Rgba {
        rgb(0xC4A47E)
    }
    /// A web address in a Markdown file.
    pub fn link() -> Rgba {
        accent()
    }

    /// Icons in the tree and the Vault search: folders apart from notes at a glance.
    pub fn folder_icon() -> Rgba {
        rgb(0xB8986E)
    }
    /// Dimmer than [`accent`], which a tree full of notes would otherwise wear out.
    pub fn markdown_icon() -> Rgba {
        markdown_marker()
    }
    pub fn text_icon() -> Rgba {
        text_muted()
    }

    /// Dims the window behind a confirmation dialog.
    pub fn scrim() -> Rgba {
        rgba(0x0A09088C)
    }
    /// Lighter than [`scrim`] behind the Ctrl+P box, which opens often and decides nothing.
    pub fn quick_open_scrim() -> Rgba {
        rgba(0x0A090859)
    }
    /// The border of the field that has focus.
    pub fn field_focus_border() -> Rgba {
        accent()
    }
    /// Outlines the tree row the keys act on while the tree has focus: the same color as
    /// [`field_focus_border`], as both mark where the keys go.
    pub fn focus_outline() -> Rgba {
        accent()
    }
    /// Frames a toggle that is on, such as "Aa" in the search bar. Darker than
    /// [`field_focus_border`], so it does not pass for the field being typed in.
    pub fn toggle_on_border() -> Rgba {
        rgb(0x658A9E)
    }
    /// The button a dialog recommends, and the others.
    pub fn primary_button() -> Rgba {
        rgb(0x3E667A)
    }
    pub fn primary_button_hover() -> Rgba {
        rgb(0x466F84)
    }
    pub fn primary_button_text() -> Rgba {
        rgb(0xF4F3F0)
    }
    pub fn button() -> Rgba {
        rgb(0x383531)
    }
    pub fn button_hover() -> Rgba {
        rgb(0x45413C)
    }
    /// Outlines the button Enter would press: light enough to show on [`primary_button`].
    pub fn button_focus_border() -> Rgba {
        rgb(0x96B8CA)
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
        rgba(0xE2DFD90A)
    }

    fn clear(color: Rgba) -> Rgba {
        Rgba { a: 0., ..color }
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
    /// The accent line along the top of the selected tab.
    pub const TAB_ACCENT_HEIGHT: Pixels = px(2.);
    /// The accent line down the left of the open file's row and of the row Enter picks.
    pub const ROW_ACCENT_WIDTH: Pixels = px(2.);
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
    /// Between the mark of a notice and its text.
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
    /// Markdown heading text in the editor; same size as the body, only heavier and a
    /// shade brighter.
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
