//! Colors, fonts and sizes. UI code takes every visual value from here (see DESIGN.md §3).

use gpui::{
    App, Font, FontFallbacks, FontWeight, Global, Pixels, Rgba, SharedString, font, px, rgb, rgba,
};

/// How far the text being written stands out from everything around it. These are the colors
/// to turn when the page should come forward or the rest should step back; UI code reads them
/// through [`color`].
struct Tone {
    /// The editor and the active tab.
    surface_bg: u32,
    /// Body text and the active tab's name.
    text: u32,
    caret: u32,
    /// The sidebar and the tab bar.
    chrome_bg: u32,
    /// The lines between panes and between tabs.
    border: u32,
    /// The open file's name in the tree and the breadcrumb.
    chrome_text_current: u32,
    /// The other names in the tree, and the sidebar's title.
    chrome_text: u32,
    /// Inactive tabs, the status bar, the breadcrumb's folders and the sidebar's messages.
    chrome_text_quiet: u32,
    chrome_icon: u32,
    /// An icon with nothing to do, and every title bar icon while another window is in use.
    chrome_icon_off: u32,
    folder_icon: u32,
    markdown_icon: u32,
    line_number: u32,
    /// The number of the line the caret is in.
    line_number_current: u32,
    /// The line between the numbers and the text.
    line_number_rule: u32,
}

/// The tone in use, picked by eye over the milder ones below. What surrounds the text stays far
/// back, down to 3.5:1 for the status bar's text and about 3:1 for icons.
const STRONG: Tone = Tone {
    surface_bg: 0x22211F,
    text: 0xF2EFE9,
    caret: 0xFF8659,
    chrome_bg: 0x100F0E,
    border: 0x262421,
    chrome_text_current: 0xB5B1A9,
    chrome_text: 0x7F7B74,
    chrome_text_quiet: 0x78746D,
    chrome_icon: 0x625F59,
    chrome_icon_off: 0x45423E,
    folder_icon: 0x6D5E49,
    markdown_icon: 0x485F6C,
    line_number: 0x9F9B94,
    line_number_current: 0xDAD6CF,
    line_number_rule: 0x4A4742,
};

/// Milder than [`STRONG`], for comparing: quiet text keeps 4.5:1 on both backgrounds, and icons
/// 3:1.
#[cfg(debug_assertions)]
const MEDIUM: Tone = Tone {
    surface_bg: 0x21201E,
    text: 0xEDEAE4,
    caret: 0xEC7347,
    chrome_bg: 0x131211,
    border: 0x292724,
    chrome_text_current: 0xC4C0B8,
    chrome_text: 0x948F88,
    chrome_text_quiet: 0x8B8780,
    chrome_icon: 0x76726C,
    chrome_icon_off: 0x5E5A54,
    folder_icon: 0x836F54,
    markdown_icon: 0x5A7888,
    line_number: 0xA5A19A,
    line_number_current: 0xDAD6CF,
    line_number_rule: 0x4D4A45,
};

/// Milder than [`MEDIUM`], for comparing.
#[cfg(debug_assertions)]
const SOFT: Tone = Tone {
    surface_bg: 0x201F1D,
    text: 0xE8E5DF,
    caret: 0xE46E44,
    chrome_bg: 0x151413,
    border: 0x2B2926,
    chrome_text_current: 0xCFCBC4,
    chrome_text: 0x9E9A93,
    chrome_text_quiet: 0x928E87,
    chrome_icon: 0x827E77,
    chrome_icon_off: 0x625F59,
    folder_icon: 0x9A815F,
    markdown_icon: 0x5F7F90,
    line_number: 0xACA8A1,
    line_number_current: 0xDAD6CF,
    line_number_rule: 0x504D48,
};

#[cfg(not(debug_assertions))]
fn tone() -> &'static Tone {
    &STRONG
}

/// Debug builds take the tone from `MEMOR_TONE` (`soft` or `medium`), so that tones can be
/// compared without a rebuild.
#[cfg(debug_assertions)]
fn tone() -> &'static Tone {
    static TONE: std::sync::LazyLock<&Tone> =
        std::sync::LazyLock::new(|| match std::env::var("MEMOR_TONE").as_deref() {
            Ok("soft") => &SOFT,
            Ok("medium") => &MEDIUM,
            _ => &STRONG,
        });
    &TONE
}

/// Palette: warm ink surfaces with three accents. `signature`, the orange of the app icon,
/// marks what is live (the caret, unsaved text, what is switched on). `accent`, an indigo grey,
/// marks where the user is (the open file, the focus, the selection); `amber` marks what asks
/// for a look (search matches). `CHROME_BG` is the sidebar / tab bar, `SURFACE_BG` the editor
/// and the active tab, `POPUP_BG` everything that opens over them. The `chrome_*` colors are for
/// what surrounds the text and stay quieter than it; the `text_*` ones are for popups, which
/// are read while they are open.
pub mod color {
    use super::*;

    pub fn chrome_bg() -> Rgba {
        rgb(tone().chrome_bg)
    }
    /// `chrome_bg` fully transparent: the far end of the fade where tabs are cut off.
    pub fn chrome_bg_clear() -> Rgba {
        clear(chrome_bg())
    }
    pub fn surface_bg() -> Rgba {
        rgb(tone().surface_bg)
    }
    /// Boxes, menus, dialogs, the search bar and tooltips: a step lighter than the surfaces
    /// they open over, so they stand in front without a shadow.
    pub fn popup_bg() -> Rgba {
        rgb(0x2B2926)
    }
    pub fn border() -> Rgba {
        rgb(tone().border)
    }
    /// The edge of what has [`popup_bg`], and the lines and frames inside it.
    pub fn popup_border() -> Rgba {
        rgb(0x544F49)
    }
    pub fn text() -> Rgba {
        rgb(tone().text)
    }

    /// The open file's name in the tree and the breadcrumb, and an inactive tab under the
    /// mouse: the brightest name around the text, yet below the text and the active tab.
    pub fn chrome_text_current() -> Rgba {
        rgb(tone().chrome_text_current)
    }
    /// The other names in the tree, and the sidebar's title.
    pub fn chrome_text() -> Rgba {
        rgb(tone().chrome_text)
    }
    /// A name in the tree under the mouse: halfway to the open file's.
    pub fn chrome_text_hover() -> Rgba {
        chrome_text().blend(Rgba {
            a: 0.5,
            ..chrome_text_current()
        })
    }
    /// Inactive tabs, the status bar, the breadcrumb's folders and the sidebar's messages.
    pub fn chrome_text_quiet() -> Rgba {
        rgb(tone().chrome_text_quiet)
    }
    /// Icons in the title bar, the tabs and the tree.
    pub fn chrome_icon() -> Rgba {
        rgb(tone().chrome_icon)
    }
    /// An icon with nothing to do right now, such as a scroll arrow at the end.
    pub fn chrome_icon_off() -> Rgba {
        rgb(tone().chrome_icon_off)
    }

    /// The quieter text of popups, and an empty editor's messages: 4.8:1 on a popup.
    pub fn text_muted() -> Rgba {
        rgb(0x98948D)
    }
    /// What muted text turns into on a hovered or selected row, where it needs more contrast.
    pub fn text_secondary() -> Rgba {
        rgb(0xACA8A1)
    }
    /// The lines the Vault search found: they are read as text, and have to hold the eye
    /// against the note that shows beside the box.
    pub fn text_found() -> Rgba {
        rgb(0xD4D0C9)
    }
    /// A control of a popup with nothing to do right now.
    pub fn text_disabled() -> Rgba {
        rgb(0x7A766F)
    }

    /// Where the user is: the open tab, the frame of what has the focus.
    pub fn accent() -> Rgba {
        rgb(0x78A2B8)
    }
    /// The orange of the app icon: what is live in memoR. The app's mark, the unsaved dot and,
    /// in shades of it, the caret and what is switched on. Kept to small shapes, never used for
    /// words, so it neither tires the eye nor passes for [`notice_error`].
    pub fn signature() -> Rgba {
        rgb(0xE05D2E)
    }
    /// The app's mark while another window is in use, dimmed like the icons beside it.
    pub fn signature_off() -> Rgba {
        chrome_bg().blend(Rgba {
            a: 0.55,
            ..signature()
        })
    }
    /// What asks for a look: the matches of a search.
    fn amber() -> Rgba {
        rgb(0xD4A36A)
    }
    /// Notices about something that failed. Redder than [`amber`], so neither passes for the
    /// other.
    pub fn notice_error() -> Rgba {
        rgb(0xD98276)
    }

    /// A text color, thinly, so hover adds no hue of its own.
    pub fn hover_bg() -> Rgba {
        rgba(0xE2DFD912)
    }
    /// A row of the tree under the mouse: fainter than [`hover_bg`], as the pointer crosses many
    /// rows on its way, and well below [`selected_bg`].
    pub fn chrome_hover_bg() -> Rgba {
        rgba(0xE2DFD90D)
    }
    /// An inactive tab under the mouse: between `chrome_bg` and `surface_bg`, so it does not
    /// pass for the active tab, as [`hover_bg`] would. Opaque, as it is also behind a close
    /// button laid over the end of the tab's name, which it hides.
    pub fn tab_hover_bg() -> Rgba {
        chrome_bg().blend(chrome_hover_bg())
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
        Rgba {
            a: 43. / 255.,
            ..amber()
        }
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
    /// [`signature`], brightened so the caret is found at once.
    pub fn caret() -> Rgba {
        rgb(tone().caret)
    }

    /// Line numbers. Small and thin, they look fainter than their 5.8:1 on the editor, so they
    /// are brighter than the rest of what surrounds the text and read without a hard look.
    pub fn line_number() -> Rgba {
        rgb(tone().line_number)
    }
    /// The number of the line the caret is in: clearly brighter, still below the text.
    pub fn line_number_current() -> Rgba {
        rgb(tone().line_number_current)
    }
    /// The line between the numbers and the text. [`border`] would not show on the editor, where
    /// both sides have the same background.
    pub fn line_number_rule() -> Rgba {
        rgb(tone().line_number_rule)
    }

    /// Markdown: the text of a heading, a shade brighter than the body.
    pub fn heading() -> Rgba {
        rgb(0xFAF8F4)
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
    /// The preview: a link under the mouse.
    pub fn link_hover() -> Rgba {
        rgb(0x9CC4D8)
    }
    /// The preview: words set in bold, which the weight alone hardly tells in kana.
    pub fn strong() -> Rgba {
        heading()
    }
    /// The preview: a quote, a step behind the text it stands in.
    pub fn quote() -> Rgba {
        rgb(0xB9B5AD)
    }
    /// The preview: a code block, sunk into the page rather than raised from it.
    pub fn code_block_bg() -> Rgba {
        rgb(0x1A1918)
    }
    /// The preview: behind inline code and the head of a table.
    pub fn code_bg() -> Rgba {
        rgb(0x2F2D29)
    }
    /// The preview: rules, the bar of a quote and the frames of code blocks and tables.
    pub fn preview_rule() -> Rgba {
        rgb(0x413E39)
    }

    /// Icons in the tree: folders apart from notes at a glance, both behind their names.
    pub fn chrome_folder_icon() -> Rgba {
        rgb(tone().folder_icon)
    }
    pub fn chrome_markdown_icon() -> Rgba {
        rgb(tone().markdown_icon)
    }
    /// The icon of the open file in the tree, brighter along with its name.
    pub fn chrome_icon_current(markdown: bool) -> Rgba {
        if markdown {
            markdown_marker()
        } else {
            text_muted()
        }
    }
    /// Icons in the Vault search. Dimmer than [`accent`], which a list full of notes would
    /// otherwise wear out.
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
    /// Behind a button that is on, such as "Aa" in the search bar and those of the action bar:
    /// [`signature`] at 14%.
    pub fn toggle_on_bg() -> Rgba {
        rgba(0xE05D2E24)
    }
    /// Frames the same, darker than [`signature`] so that it stays an outline, yet at 3:1
    /// against what it lies on.
    pub fn toggle_on_border() -> Rgba {
        rgb(0xC25A34)
    }
    /// The icon of an action bar button that is on.
    pub fn toggle_on_icon() -> Rgba {
        rgb(0xF08A63)
    }
    /// The track of a switch that is on. Deeper than [`signature`], as the settings show many
    /// of them at once, and its knob is near white.
    pub fn switch_on() -> Rgba {
        rgb(0xB8502B)
    }
    pub fn switch_on_hover() -> Rgba {
        rgb(0xC65A33)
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
    /// The accent line down the left of the row Enter picks, and the bar in the open file's row.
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
    /// The strip along the sidebar's bottom with the settings button.
    pub const SIDEBAR_FOOTER_HEIGHT: Pixels = px(36.);
    /// The strip that takes the pointer over the sidebar's right border, centered on it.
    pub const SIDEBAR_RESIZE_HANDLE: Pixels = px(6.);
    pub const ICON_BUTTON: Pixels = px(28.);
    /// From the window's left edge to the app's mark.
    pub const APP_MARK_INSET: Pixels = px(10.);
    /// The mark with that inset, and 2px that keep it apart from the button after it.
    pub const APP_MARK_ROOM: Pixels = px(28.);
    /// The room the app's mark and the sidebar toggle take at the start of the title bar: the
    /// mark's, then the button and 4px on each side.
    pub const SIDEBAR_TOGGLE_ROOM: Pixels = px(64.);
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
    /// Between the line numbers and the text, up to a zoom of 100% (see `Theme`).
    pub const LINE_NUMBER_GAP: Pixels = px(16.);
    /// Kept free left of the widest line number where there is little room.
    pub const LINE_NUMBER_EDGE: Pixels = px(12.);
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
    /// The row under the tab bar with the breadcrumb and, at its right end, the action bar. In
    /// Notepad mode, without the breadcrumb, it is also the space above the text.
    pub const ACTION_BAR_HEIGHT: Pixels = px(32.);
    pub const BREADCRUMB_HEIGHT: Pixels = ACTION_BAR_HEIGHT;
    /// Between the action bar and the window's right edge.
    pub const ACTION_BAR_INSET: Pixels = px(12.);
    pub const ACTION_BAR_GAP: Pixels = px(4.);
    pub const ACTION_BUTTON: Pixels = px(24.);
    /// The rounded corners of the preview's code and tables.
    pub const PREVIEW_RADIUS: Pixels = px(4.);
    /// Between the preview's text and the right edge of its column, where the scrollbar is.
    pub const PREVIEW_SCROLLBAR_SPACE: Pixels = px(14.);
    /// An address shown over a link is cut at this width.
    pub const TOOLTIP_MAX_WIDTH: Pixels = px(480.);
    pub const TREE_ROW_HEIGHT: Pixels = px(28.);
    /// The rounded shape behind a row of the tree, under the mouse or of the open file, stops
    /// this far inside the row. The outline of the row the keys act on follows it. The whole
    /// row still takes the click.
    pub const TREE_ROW_INSET_X: Pixels = px(6.);
    pub const TREE_ROW_INSET_Y: Pixels = px(1.);
    pub const TREE_ROW_RADIUS: Pixels = px(5.);
    /// The accent bar at the left of the open file's shape.
    pub const TREE_ROW_ACCENT_HEIGHT: Pixels = px(14.);
    /// Indent per folder level in the tree.
    pub const TREE_INDENT: Pixels = px(14.);
    /// Space between a tree row's icon and its name.
    pub const TREE_ICON_GAP: Pixels = px(6.);
    /// Between the mark of a notice and its text.
    /// Beside text that wraps, the mark goes this far down, to the middle of the first line.
    pub const NOTICE_ICON_DROP: Pixels = px(2.);
    pub const NOTICE_ICON_GAP: Pixels = px(6.);
    pub const TREE_PADDING_X: Pixels = px(12.);
    /// Space between the sidebar header and the first row of the tree.
    pub const TREE_PADDING_TOP: Pixels = px(4.);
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
    /// The settings screen: categories on the left, their settings on the right.
    pub const SETTINGS_WIDTH: Pixels = px(680.);
    pub const SETTINGS_HEIGHT: Pixels = px(480.);
    /// Between the screen and the window's edges when the window is small.
    pub const SETTINGS_MARGIN: Pixels = px(16.);
    pub const SETTINGS_RAIL_WIDTH: Pixels = px(152.);
    /// The same in a window too narrow for the whole width.
    pub const SETTINGS_RAIL_NARROW_WIDTH: Pixels = px(116.);
    pub const SETTINGS_RAIL_PADDING: Pixels = px(12.);
    pub const SETTINGS_CATEGORY_HEIGHT: Pixels = px(30.);
    /// The strip with the category's name and the close button.
    pub const SETTINGS_HEADER_HEIGHT: Pixels = px(48.);
    /// Around the settings, and between them.
    pub const SETTINGS_PADDING: Pixels = px(20.);
    /// A setting's control goes under its name rather than leave the name less than this.
    pub const SETTINGS_LABEL_MIN_WIDTH: Pixels = px(200.);
    pub const SETTINGS_BUTTON_PADDING_X: Pixels = px(10.);
    /// The font buttons, and the field for extensions.
    pub const SETTINGS_FIELD_WIDTH: Pixels = px(208.);
    /// The number between the two buttons that step it, and one side of a two-way switch.
    pub const SETTINGS_VALUE_WIDTH: Pixels = px(60.);
    /// The minus sign, as long as the plus in `tab-add.svg`.
    pub const SETTINGS_MINUS_WIDTH: Pixels = px(10.);
    pub const SETTINGS_TOGGLE_WIDTH: Pixels = px(36.);
    pub const SETTINGS_TOGGLE_HEIGHT: Pixels = px(20.);
    /// Between a toggle's edge and its knob.
    pub const SETTINGS_TOGGLE_INSET: Pixels = px(4.);
    pub const SETTINGS_FONT_ROWS: usize = 6;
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

/// How long things take to move.
pub mod motion {
    use std::time::Duration;

    /// The sidebar all the way open. Quick, as writing waits for it.
    pub const SIDEBAR_OPEN: Duration = Duration::from_millis(220);
    /// All the way closed: quicker, as what leaves needs no reading.
    pub const SIDEBAR_CLOSE: Duration = Duration::from_millis(180);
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
    /// The preview's headings, H1 to H6, as multiples of the body size. Close together, so a note
    /// keeps its calm and still shows its order.
    pub const PREVIEW_HEADINGS: [f32; 6] = [1.6, 1.32, 1.14, 1., 1., 1.];
    /// The gap between the preview's paragraphs, and the size of its code, likewise.
    pub const PREVIEW_PARAGRAPH_GAP: f32 = 0.85;
    pub const PREVIEW_CODE: f32 = 0.92;
}

/// The fonts with the caption buttons' glyphs, best first: the one Windows 11 draws its own
/// caption buttons with, then the same glyphs at the same code points, as Windows 10 has them.
pub const CAPTION_FONT_FAMILIES: [&str; 2] = ["Segoe Fluent Icons", "Segoe MDL2 Assets"];

/// Preferred body fonts, best first.
pub const DEFAULT_FONT_FAMILIES: [&str; 3] = ["BIZ UDPGothic", "Noto Sans JP", "Yu Gothic UI"];

/// The preview's code, whose columns only line up in letters of one width. Part of Windows; kana
/// and kanji, which it lacks, come from the body font.
const CODE_FONT_FAMILY: &str = "Consolas";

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
    pub fn code_font(&self) -> Font {
        let mut families = vec![self.font.family.to_string()];
        if let Some(fallbacks) = &self.font.fallbacks {
            families.extend(fallbacks.fallback_list().iter().cloned());
        }
        let mut code = font(CODE_FONT_FAMILY);
        code.fallbacks = Some(FontFallbacks::from_fonts(families));
        code
    }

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

    /// The size of the line numbers at the current zoom, a little below the text's.
    pub fn line_number_size(&self) -> Pixels {
        self.text_size() * 0.8
    }

    /// Between the line numbers and the text. It grows with the text, or the two would crowd
    /// together at a large zoom, but does not shrink with it.
    pub fn line_number_gap(&self) -> Pixels {
        size::LINE_NUMBER_GAP * self.zoom_factor().max(1.)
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

/// Builds the [`Theme`] global, keeping the zoom if there is one already. `families` is tried
/// in order; families that are not installed are skipped because GPUI would otherwise fall back
/// to its own default font.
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

    let zoom = cx
        .try_global::<Theme>()
        .map_or(zoom::DEFAULT, |theme| theme.zoom);
    cx.set_global(Theme {
        font: body,
        font_size: px(font_size),
        line_height,
        editor_max_width: px(max_width),
        zoom,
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
