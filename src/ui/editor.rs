//! Centered editor column, the Ctrl+P search field, rendered Markdown, and list scrollbars. This is the only
//! module that calls gpui-base APIs, so a gpui-base upgrade only has to be absorbed here
//! (see DESIGN.md §5).

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, ContentMask, Context, Div, Edges, Entity,
    EntityInputHandler as _, EventEmitter, FocusHandle, Focusable as _, Font, FontWeight,
    HighlightStyle, Hsla, ImageCacheError, ImageSource, InputHandler, InteractiveElement,
    IntoElement, KeyBinding, ListState, MouseButton, ParentElement as _, Pixels, Point, Render,
    Rgba, ScrollHandle, ShapedLine, SharedString, StyleRefinement, Styled as _, Subscription,
    TextAlign, TextRun, UTF16Selection, UnderlineStyle, UniformListScrollHandle, WeakEntity,
    Window, canvas, div, fill, point, prelude::FluentBuilder as _, px, relative, rems,
    transparent_black,
};
use gpui_base::input::{
    Backspace, Cut, Delete, DeleteToBeginningOfLine, DeleteToEndOfLine, DeleteToNextWordEnd,
    DeleteToPreviousWordStart, Enter, Escape, Indent, IndentInline, Input, InputEditorStyle,
    InputEvent, InputState, MoveDown, MoveUp, Outdent, OutdentInline, Paste, Position, Redo,
    Replace, Rope, RopeExt as _, Search, TextDecoration, Textarea, TextareaState, Undo,
};
use gpui_base::text::{
    TextView, TextViewState, TextViewStyle,
    editor_host::{BlockNode, parse_markdown},
};
use gpui_base::{
    Scrollbar, ScrollbarMode, ScrollbarStyles, TextSelectionLayer, Theme as BaseTheme,
};

use super::tooltip::Tooltip;
use super::{TextColumn, platform};
use crate::markdown::{self, MarkKind};
use crate::theme::{Theme, color, size, text};

/// The key context gpui-base gives its text fields. gpui-base keeps the name private, so it is
/// repeated here; a gpui-base upgrade that renames it would leave Ctrl+Shift+Z unbound.
const TEXT_FIELD_CONTEXT: &str = "Input";

/// Sets up gpui-base. Its scrollbars, the editor's included, get a transparent track and a
/// thumb in memoR's colors; gpui-base's own thumb is nearly invisible on the dark chrome.
pub fn init(cx: &mut App) {
    gpui_base::init(cx);
    // gpui-base binds Ctrl+Y to redo on Windows; DESIGN.md also promises Ctrl+Shift+Z.
    cx.bind_keys([KeyBinding::new(
        "ctrl-shift-z",
        Redo,
        Some(TEXT_FIELD_CONTEXT),
    )]);
    let theme = BaseTheme::global_mut(cx);
    let scrollbar = std::mem::take(&mut theme.scrollbar);
    let clear = transparent_black();
    theme.scrollbar = scrollbar.with_styles(
        ScrollbarStyles::default()
            .track(|track| track.bg(clear).border_color(clear))
            .track_hover(|track| track.bg(clear).border_color(clear))
            .track_active(|track| track.bg(clear).border_color(clear))
            .thumb(|thumb| thumb.bg(Hsla::from(color::scrollbar_thumb())))
            .thumb_hover(|thumb| thumb.bg(Hsla::from(color::scrollbar_thumb_hover())))
            .thumb_active(|thumb| thumb.bg(Hsla::from(color::scrollbar_thumb_hover()))),
    );
}

/// Markdown files larger than this many bytes get no colors.
const MARKDOWN_SCAN_LIMIT: usize = 2 * 1024 * 1024;
/// Nor do files with more headings than this.
const HEADING_COUNT_LIMIT: usize = 10_000;
/// Nor list markers, code and addresses with more of them than this.
const MARK_COUNT_LIMIT: usize = 10_000;
/// With more matches than this, a search leaves them in the plain color gpui-base gives them.
const MATCH_COLOR_LIMIT: usize = 5_000;

/// Enter carries a list on only from a line up to this many bytes long.
const LIST_LINE_LIMIT: usize = 16 * 1024;

/// Character and line counts shown in the status bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextStats {
    /// Characters excluding line breaks.
    pub chars: usize,
    pub lines: usize,
}

pub enum EditorEvent {
    /// The text changed; stats were recomputed.
    Changed,
    /// Escape was pressed in the text. The editor handles it too; the window closes its
    /// search bar.
    Escaped,
    /// The user tried to change the text while it is locked.
    Refused,
}

/// Where a search stands in one editor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchStatus {
    /// Index of the current match, `None` without matches.
    pub current: Option<usize>,
    pub total: usize,
}

/// Making a match current costs gpui-base one comparison of the whole text per match passed
/// on the way. Past this many, the match is still selected, but the count shows the match
/// gpui-base had as current.
const MATCH_STEP_LIMIT: usize = 1_000;

pub struct Editor {
    input: Entity<TextareaState>,
    stats: TextStats,
    /// Markdown headings are tinted.
    markdown: bool,
    /// Markdown decorations from the last scan, so moving to another match does not rescan.
    syntax: Vec<TextDecoration>,
    /// The current search match, drawn brighter and underlined.
    current_match: Option<Range<usize>>,
    /// The matches of the open search, which get the search color.
    matches: Rc<Vec<Range<usize>>>,
    /// The text has decorations, so clearing them needs a call.
    decorated: bool,
    /// The text as it is in the tab's file, so edits that bring the text back to it (undo,
    /// say) can make the tab clean again. Cloning a rope shares its chunks, so keeping it
    /// costs little. `None` when no text can make the tab clean, such as unsaved text
    /// restored from a session.
    saved: Option<Rope>,
    /// Cleared once the caret is placed some other way, so the cursor saved in the session,
    /// put back after the first frame, does not take the caret from a line just gone to.
    restore_cursor: Rc<Cell<bool>>,
    column: TextColumn,
    /// The space above the first line.
    above: Pixels,
    /// The user cannot change the text (see [`refuse_edits`]).
    locked: bool,
    _subscriptions: Vec<Subscription>,
}

/// The text at one moment, for [`Editor::set_saved`]. Taking it copies nothing.
#[derive(Clone)]
pub struct TextSnapshot(Rope);

impl EventEmitter<EditorEvent> for Editor {}

impl Editor {
    /// `text` uses LF line breaks; `cursor` is a UTF-8 byte offset into it. With `markdown`,
    /// headings are tinted. `text` is taken to be what the tab's file holds; call
    /// [`Self::forget_saved`] when it is not.
    pub fn new(
        text: &str,
        cursor: usize,
        soft_wrap: bool,
        markdown: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).soft_wrap(soft_wrap);
            state.set_editor_style(editor_style());
            if !text.is_empty() {
                state.set_value(text, window, cx);
            }
            state
        });
        let subscription = cx.subscribe_in(
            &input,
            window,
            |this: &mut Self, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.refresh_stats(cx);
                    // gpui-base has found the matches again by now, and the current one may
                    // differ.
                    let state = this.input.read(cx);
                    (this.current_match, this.matches) = (current_match(state), matches(state));
                    this.refresh_syntax(cx);
                    cx.emit(EditorEvent::Changed);
                }
                // Text the IME was still converting is typed in as it stands. Once the focus
                // is somewhere that takes no text (the tree), GPUI tells the IME to finish,
                // but its answer finds no editor to go to; the text would stay half typed in,
                // with no `Changed` to mark the tab, and the next conversion would replace it.
                // gpui-base has typed it in by itself by now, so there may be nothing left to
                // finish here, but the IME still has to be told.
                InputEvent::Blur => {
                    this.finish_composing(window, cx);
                    platform::cancel_ime_composition(window);
                }
                _ => {}
            },
        );
        // The file may have changed since the cursor was saved, so keep it inside the text.
        let cursor = text.floor_char_boundary(cursor);
        let restore_cursor = Rc::new(Cell::new(cursor > 0));
        if cursor > 0 {
            // Scrolling to the caret needs a laid-out frame, so restore it after the first one.
            // Setting the selection, unlike setting the cursor position, leaves the focus
            // where it is: in the tree, or in a dialog asking whether to save.
            let input = input.clone();
            let restore = restore_cursor.clone();
            window.on_next_frame(move |_, cx| {
                if restore.get() {
                    input.update(cx, |state, cx| state.set_selected_range(cursor..cursor, cx));
                }
            });
        }
        let saved = Some(input.read(cx).text().clone());
        let mut editor = Self {
            input,
            stats: TextStats::default(),
            markdown,
            syntax: Vec::new(),
            current_match: None,
            matches: Rc::default(),
            decorated: false,
            saved,
            restore_cursor,
            column: TextColumn::centered(Pixels::MAX, px(0.)),
            above: px(0.),
            locked: false,
            _subscriptions: vec![subscription],
        };
        editor.refresh_stats(cx);
        editor.refresh_syntax(cx);
        editor
    }

    /// The whole text with LF line breaks. Copies the buffer, so call it only when saving.
    pub fn text(&self, cx: &App) -> String {
        self.input.read(cx).text().to_string()
    }

    /// Where the text goes, and the space above its first line, which scrolls with it. The
    /// window says both each time it draws.
    pub fn set_place(&mut self, column: TextColumn, above: Pixels, cx: &mut Context<Self>) {
        self.column = column;
        self.above = above;
        self.input.update(cx, |state, _| {
            state.set_editor_paddings(Edges {
                top: above,
                bottom: px(0.),
                left: px(0.),
                right: px(0.),
            });
        });
    }

    /// Keeps the user from changing the text, or lets them again. The text can still be read,
    /// selected, copied and searched. Call [`Self::finish_composing`] before locking.
    pub fn set_locked(&mut self, locked: bool, cx: &mut Context<Self>) {
        self.locked = locked;
        cx.notify();
    }

    /// The text as it is now, to hand to [`Self::set_saved`] once it is in the file.
    pub fn snapshot(&self, cx: &App) -> TextSnapshot {
        TextSnapshot(self.input.read(cx).text().clone())
    }

    /// Records `snapshot` as the text the tab's file holds.
    pub fn set_saved(&mut self, snapshot: TextSnapshot) {
        self.saved = Some(snapshot.0);
    }

    /// The file no longer holds the recorded text (it is gone, or another program or tab
    /// wrote it), so no edit makes the tab clean until it is saved.
    pub fn forget_saved(&mut self) {
        self.saved = None;
    }

    /// Whether the text differs from what the tab's file holds, as far as the editor knows.
    /// Compares the whole text only when the lengths match.
    pub fn differs_from_saved(&self, cx: &App) -> bool {
        let Some(saved) = &self.saved else {
            return true;
        };
        let text = self.input.read(cx).text();
        text.len() != saved.len() || text != saved
    }

    /// UTF-8 byte offset of the caret.
    pub fn cursor(&self, cx: &App) -> usize {
        self.input.read(cx).cursor()
    }

    pub fn is_empty(&self, cx: &App) -> bool {
        self.input.read(cx).text().len() == 0
    }

    pub fn stats(&self) -> TextStats {
        self.stats
    }

    /// How many characters are selected, line breaks aside, as [`TextStats`] counts them.
    pub fn selected_chars(&self, cx: &App) -> usize {
        let state = self.input.read(cx);
        let (text, range) = (state.text(), state.selected_range());
        if range.is_empty() {
            return 0;
        }
        let breaks = text.offset_to_point(range.end).row - text.offset_to_point(range.start).row;
        let chars = text.byte_to_char_idx(range.end) - text.byte_to_char_idx(range.start);
        chars.saturating_sub(breaks)
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.input.read(cx).focus_handle(cx).focus(window, cx);
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.input.read(cx).focus_handle(cx).is_focused(window)
    }

    /// The IME is converting text that is not typed in yet. That text is in the editor's
    /// text already, but no `Changed` tells of it until it is typed in.
    pub fn is_composing(&self, cx: &App) -> bool {
        self.input.read(cx).is_composing()
    }

    /// Types in the text the IME is still converting, as it stands, and has the IME drop it,
    /// so that it is not typed in once more. Returns whether there was any; its `Changed`
    /// comes after the caller returns.
    pub fn finish_composing(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.is_composing(cx) {
            return false;
        }
        self.input.update(cx, |state, cx| {
            state.unmark_text(window, cx);
            // Typing finds the matches again, but this does not.
            let search = state.search_session();
            if search.is_active() {
                let (query, case_insensitive) = (search.query.clone(), search.case_insensitive);
                state.set_search_query(query, case_insensitive, cx);
            }
        });
        platform::cancel_ime_composition(window);
        true
    }

    /// The caret's line and column, both counted from 1. The column counts characters.
    pub fn caret_line_column(&self, cx: &App) -> (usize, usize) {
        let state = self.input.read(cx);
        let (text, offset) = (state.text(), state.cursor());
        let row = text.offset_to_point(offset).row;
        // The rope counts characters in its index, so a long line is not walked character by
        // character as `cursor_position` does, on every redraw of the status bar.
        let column =
            text.byte_to_char_idx(offset) - text.byte_to_char_idx(text.line_start_offset(row));
        (row + 1, column + 1)
    }

    pub fn set_soft_wrap(&mut self, soft_wrap: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |state, cx| state.set_soft_wrap(soft_wrap, window, cx));
    }

    /// The line at the top of the view, counted from 0.
    pub fn top_line(&self, cx: &App) -> usize {
        let state = self.input.read(cx);
        let Some(line_height) = state.line_height() else {
            return 0;
        };
        let rows = (-state.scroll_offset().y - self.above) / line_height;
        // A line scrolled out by less than half still counts as the first.
        let row = (rows + 0.5).max(0.) as usize;
        state.display_map().display_row_to_buffer_line(row)
    }

    /// The text has been on screen, so it has a place it was scrolled to.
    pub fn was_shown(&self, cx: &App) -> bool {
        self.input.read(cx).line_height().is_some()
    }

    /// Scrolls `line`, counted from 0, to the top of the view. The caret stays where it is.
    pub fn scroll_line_to_top(&mut self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.put_line_on_top(line, cx);
        // Laid out anew, the lines may wrap at other places than when they were last shown. A
        // text never shown has no lines to go by before that, which takes a frame or two.
        self.put_line_on_top_later(line, 3, window, cx);
    }

    fn put_line_on_top(&self, line: usize, cx: &mut Context<Self>) -> bool {
        let above = self.above;
        self.input.update(cx, |state, cx| {
            let Some(line_height) = state.line_height() else {
                return false;
            };
            let row = state.display_map().buffer_line_to_display_row(line);
            let top = above * (row.min(1) as f32) + line_height * row as f32;
            state.set_scroll_y_f64(-f64::from(f32::from(top)), cx);
            true
        })
    }

    fn put_line_on_top_later(
        &self,
        line: usize,
        tries: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.on_next_frame(window, move |this, window, cx| {
            if !this.put_line_on_top(line, cx) && tries > 1 {
                cx.notify();
                this.put_line_on_top_later(line, tries - 1, window, cx);
            }
        });
    }

    /// Moves the caret to the start of `line`, counted from 1 and kept within the text, and
    /// focuses the text. A line that was out of view is brought to a third of the way down,
    /// where the eye finds it more easily than at the edge gpui-base scrolls it to.
    pub fn go_to_line(&mut self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to_line(line, false, window, cx);
    }

    /// [`Self::go_to_line`]; with `caret_in_view`, a line that does not wrap is scrolled
    /// sideways as far as the caret needs, in place of back to its start.
    fn move_to_line(
        &mut self,
        line: usize,
        caret_in_view: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.restore_cursor.set(false);
        let input = self.input.clone();
        let visible_before = input.update(cx, |state, cx| {
            let last = state.text().lines_len().max(1);
            let row = line.clamp(1, last) - 1;
            let before = state.scroll_offset();
            state.set_cursor_position(Position::new(row as u32, 0), window, cx);
            before
        });
        // gpui-base scrolls to the caret when it next lays out the text, so the caret's place
        // on screen is known one frame after that.
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |_, cx| {
                input.update(cx, |state, cx| {
                    let offset = state.scroll_offset();
                    if offset.y == visible_before.y {
                        return;
                    }
                    let Some(geometry) = state.prepaint_caret_geometry() else {
                        return;
                    };
                    // For a line it had not laid out, gpui-base keeps the sideways scroll, which
                    // can leave the start of the line out of view when lines do not wrap.
                    let bounds = geometry.input_bounds();
                    // How far the caret is from the start of the line, however it is scrolled.
                    let from_start = geometry.cursor_bounds().right() - bounds.left() - offset.x;
                    let x = if caret_in_view && from_start > bounds.size.width {
                        bounds.size.width * (2. / 3.) - from_start
                    } else {
                        px(0.)
                    };
                    if offset.x != x {
                        state.set_scroll_offset(point(x, offset.y), cx);
                    }
                    // The vertical offset is 0 at the top and falls as the text scrolls down.
                    let target = bounds.top() + bounds.size.height / 3.;
                    let shift = target - geometry.cursor_bounds().top();
                    state.set_scroll_y_f64(state.scroll_y_f64() + f64::from(f32::from(shift)), cx);
                });
            });
        });
    }

    /// Moves to `line` as [`Self::go_to_line`] does and selects `columns` in it, byte offsets
    /// within the line kept inside it: a match the Vault search found. The file may have
    /// changed since, so the selection only lands on whole characters within the line.
    pub fn select_in_line(
        &mut self,
        line: usize,
        columns: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_to_line(line, true, window, cx);
        self.input.update(cx, |state, cx| {
            let text = state.text();
            let row = line.clamp(1, text.lines_len().max(1)) - 1;
            let start = text.line_start_offset(row);
            let length = text.line_len(row);
            let range = start + columns.start.min(length)..start + columns.end.min(length);
            state.set_selected_range(range, cx);
        });
    }

    /// The selected text, when it is not empty and stays on one line: what Ctrl+F searches for.
    /// Not when it holds a tab, which the search field drops, leaving other text to find.
    pub fn selection_for_search(&self, cx: &App) -> Option<String> {
        let selected = self.input.read(cx).selected_text().to_string();
        (!selected.is_empty() && !selected.contains(['\n', '\t'])).then_some(selected)
    }

    /// Highlights the matches of `query`, or ends the search when it is empty. The caret does
    /// not move; [`Editor::select_match_from_caret`] moves it to a match.
    pub fn set_search(&mut self, query: &str, case_sensitive: bool, cx: &mut Context<Self>) {
        self.input.update(cx, |state, cx| {
            if query.is_empty() {
                state.close_search(cx);
                state.set_editor_style(editor_style());
            } else {
                state.set_search_query(query, !case_sensitive, cx);
                state.set_editor_style(InputEditorStyle {
                    selection: color::search_selection().into(),
                    ..editor_style()
                });
            }
        });
        self.sync_current_match(cx);
    }

    /// Selects the first match that starts at or after the start of the selection, wrapping
    /// to the first match, and makes it the current one. Typing in the search field calls
    /// this, so the search moves on from where the user was rather than from the top of the
    /// view.
    pub fn select_match_from_caret(&mut self, cx: &mut Context<Self>) {
        self.input.update(cx, |state, cx| {
            let from = state.selected_range().start;
            select_match_at_or_after(state, from, cx);
        });
        self.sync_current_match(cx);
    }

    /// Selects the next match after the selection, or the previous one before it, wrapping
    /// around the text. Returns whether there was a match.
    pub fn select_adjacent_match(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        let found = self.input.update(cx, |state, cx| {
            let selection = state.selected_range();
            let ranges = state.search_session().matcher.matched_ranges();
            let Some(target) = adjacent_match(&ranges, &selection, forward) else {
                return false;
            };
            go_to_match(state, target, cx);
            true
        });
        self.sync_current_match(cx);
        found
    }

    /// Replaces the selected match, as one step of undo, and selects the next one. When the
    /// selection is not a match, only selects the match at or after it, so nothing changes
    /// that the user has not seen. Returns whether text was replaced.
    pub fn replace_match(
        &mut self,
        replacement: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.locked {
            cx.emit(EditorEvent::Refused);
            return false;
        }
        let replaced = self.input.update(cx, |state, cx| {
            let selection = state.selected_range();
            let ranges = state.search_session().matcher.matched_ranges();
            if is_match(&ranges, &selection) {
                state.replace(replacement.to_string(), window, cx);
                // Move on from the end of the new text, so a replacement that contains the
                // query, such as "a" to "aa", is not matched and replaced again.
                select_match_at_or_after(state, selection.start + replacement.len(), cx);
                true
            } else {
                select_match_at_or_after(state, selection.start, cx);
                false
            }
        });
        self.sync_current_match(cx);
        replaced
    }

    /// Replaces every match as one step of undo. Returns how many were replaced.
    pub fn replace_all_matches(
        &mut self,
        replacement: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        if self.locked {
            cx.emit(EditorEvent::Refused);
            return 0;
        }
        let count = self.input.update(cx, |state, cx| {
            state.replace_all_search_matches(replacement, window, cx)
        });
        self.sync_current_match(cx);
        count
    }

    /// Hides the match highlights. The query stays, for F3.
    pub fn end_search(&mut self, cx: &mut Context<Self>) {
        self.input.update(cx, |state, cx| {
            state.close_search(cx);
            state.set_editor_style(editor_style());
        });
        self.sync_current_match(cx);
    }

    /// Redraws the current match after gpui-base moved it.
    fn sync_current_match(&mut self, cx: &mut Context<Self>) {
        let state = self.input.read(cx);
        let (current, matches) = (current_match(state), matches(state));
        if current != self.current_match || matches != self.matches {
            (self.current_match, self.matches) = (current, matches);
            self.apply_decorations(cx);
        }
    }

    /// Scrolls the text down when the caret, as drawn in the last frame, lies within the top
    /// `covered` of the editor, where the search bar floats over the text. gpui-base only
    /// keeps the caret inside the editor, so a match it scrolled to can end up under the bar.
    pub fn reveal_caret_below(&mut self, covered: Pixels, cx: &mut Context<Self>) {
        self.input.update(cx, |state, cx| {
            let Some(geometry) = state.prepaint_caret_geometry() else {
                return;
            };
            let top = geometry.input_bounds().top();
            let caret = geometry.cursor_bounds();
            // A caret scrolled out above the editor is not under the bar.
            if caret.top() < top + covered && caret.bottom() > top {
                let shift = top + covered - caret.top() + geometry.line_height();
                state.scroll_by_y_f64(f64::from(f32::from(shift)), cx);
            }
        });
    }

    pub fn search_status(&self, cx: &App) -> SearchStatus {
        let matcher = &self.input.read(cx).search_session().matcher;
        SearchStatus {
            current: matcher.current(),
            total: matcher.len(),
        }
    }

    /// Saving under another name can turn a file into Markdown or out of it.
    pub fn set_markdown(&mut self, markdown: bool, cx: &mut Context<Self>) {
        if self.markdown != markdown {
            self.markdown = markdown;
            self.refresh_syntax(cx);
        }
    }

    /// Scans the whole text on every edit, which needs no bookkeeping of which lines an edit
    /// touched: a few milliseconds at the limits in a release build. Past
    /// [`MARKDOWN_SCAN_LIMIT`] typing would slow down, so the text stays plain.
    fn refresh_syntax(&mut self, cx: &mut Context<Self>) {
        let buffer = self.input.read(cx).text();
        self.syntax = if self.markdown && buffer.len() <= MARKDOWN_SCAN_LIMIT {
            let colored = |color: Rgba| HighlightStyle {
                color: Some(color.into()),
                ..HighlightStyle::default()
            };
            let marker = colored(color::markdown_marker());
            let title = HighlightStyle {
                font_weight: Some(text::HEADING_WEIGHT),
                ..colored(color::heading())
            };
            let (code, link) = (colored(color::code()), colored(color::link()));
            let headings = markdown::headings(buffer.chunks(), HEADING_COUNT_LIMIT)
                .unwrap_or_default()
                .into_iter()
                .flat_map(|heading| [(heading.marker, marker), (heading.title, title)]);
            let marks = markdown::marks(&buffer.to_string(), MARK_COUNT_LIMIT)
                .unwrap_or_default()
                .into_iter()
                .map(|(range, kind)| {
                    let style = match kind {
                        MarkKind::Marker => marker,
                        MarkKind::Code => code,
                        MarkKind::Link => link,
                    };
                    (range, style)
                });
            headings
                .chain(marks)
                .filter(|(range, _)| !range.is_empty())
                .map(|(range, style)| TextDecoration::new(range, style))
                .collect()
        } else {
            Vec::new()
        };
        self.apply_decorations(cx);
    }

    /// Hands the Markdown colors and the search matches to gpui-base as one set of
    /// decorations. Where two cover the same text, the later one wins.
    fn apply_decorations(&mut self, cx: &mut Context<Self>) {
        let mut decorations = self.syntax.clone();
        if self.matches.len() <= MATCH_COLOR_LIMIT {
            let style = HighlightStyle {
                // Over what Markdown gives an address or a code span, too dim on this.
                color: Some(color::text().into()),
                background_color: Some(color::match_bg().into()),
                ..HighlightStyle::default()
            };
            let matches = self.matches.iter().cloned();
            decorations.extend(matches.map(|range| TextDecoration::new(range, style)));
        }
        if let Some(range) = self.current_match.clone() {
            decorations.push(TextDecoration::new(range, current_match_style()));
        }
        // Most edits in a plain text file have nothing to add or clear.
        if decorations.is_empty() && !self.decorated {
            return;
        }
        self.decorated = !decorations.is_empty();
        self.input
            .update(cx, |state, cx| state.set_decorations(decorations, cx));
    }

    /// Enter in a Markdown list starts the next item, and on an item with no text ends the
    /// list. Returns false when the line is no list item, for a plain line break. The caret
    /// has to be at the end of its line: a break in the middle only splits the text. A code
    /// block holds no lists, and with several carets each gets a plain line break.
    fn continue_list(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.locked || !self.markdown || self.is_composing(cx) {
            return false;
        }
        self.input.update(cx, |state, cx| {
            if state.selections().len() != 1 {
                return false;
            }
            let selection = state.selected_range();
            let caret = selection.end;
            let text = state.text();
            let row = text.offset_to_point(caret).row;
            let start = text.line_start_offset(row);
            if !selection.is_empty() || caret != start + text.line_len(row) {
                return false;
            }
            // Longer lines are left alone, so a huge one is not copied at every Enter.
            if caret - start > LIST_LINE_LIMIT {
                return false;
            }
            let enter = markdown::list_enter(&text.slice(start..caret).to_string());
            // So far down that a code block cannot be told, nothing is taken for a list.
            if enter.is_some()
                && (start > MARKDOWN_SCAN_LIMIT
                    || markdown::in_code_block(&text.slice(0..start).to_string()))
            {
                return false;
            }
            match enter {
                Some(markdown::ListEnter::Next(marker)) => {
                    state.insert(format!("\n{marker}"), window, cx);
                }
                Some(markdown::ListEnter::End(marker)) => {
                    // The range is given rather than selected: undo puts the selection back
                    // too, and the next letter would then replace the marker.
                    let range = text.offset_to_offset_utf16(caret - marker)
                        ..text.offset_to_offset_utf16(caret);
                    state.replace_text_in_range(Some(range), "", window, cx);
                }
                None => return false,
            }
            true
        })
    }

    fn refresh_stats(&mut self, cx: &App) {
        let text = self.input.read(cx).text();
        // Line breaks are LF inside the editor, one per line after the first.
        let lines = text.lines_len().max(1);
        let chars = text.len_chars().saturating_sub(lines - 1);
        self.stats = TextStats { chars, lines };
    }
}

/// The match gpui-base draws as current, while the search is open.
fn current_match(state: &TextareaState) -> Option<Range<usize>> {
    let session = state.search_session();
    if !session.is_active() {
        return None;
    }
    let matcher = &session.matcher;
    matcher
        .current()
        .and_then(|index| matcher.matched_ranges().get(index).cloned())
}

/// The matches while the search is open.
fn matches(state: &TextareaState) -> Rc<Vec<Range<usize>>> {
    let session = state.search_session();
    if session.is_active() {
        session.matcher.matched_ranges()
    } else {
        Rc::default()
    }
}

/// The underline tells the current match from the others without relying on shade.
fn current_match_style() -> HighlightStyle {
    HighlightStyle {
        color: Some(color::current_match_text().into()),
        background_color: Some(color::current_match_bg().into()),
        underline: Some(UnderlineStyle {
            thickness: px(1.),
            color: Some(color::current_match_line().into()),
            wavy: false,
        }),
        ..HighlightStyle::default()
    }
}

fn select_match_at_or_after(
    state: &mut TextareaState,
    offset: usize,
    cx: &mut Context<TextareaState>,
) {
    let ranges = state.search_session().matcher.matched_ranges();
    if let Some(target) = match_at_or_after(&ranges, offset) {
        go_to_match(state, target, cx);
    }
}

/// Selects the match at `target`, which scrolls it into view, and makes it the current one
/// for the count and its highlight. gpui-base offers no way to pick the current match
/// directly, so this steps through the matches the shorter way round.
fn go_to_match(state: &mut TextareaState, target: usize, cx: &mut Context<TextareaState>) {
    let matcher = &state.search_session().matcher;
    let ranges = matcher.matched_ranges();
    let (Some(current), Some(range)) = (matcher.current(), ranges.get(target).cloned()) else {
        return;
    };
    let (steps, forward) = match_steps(current, target, ranges.len());
    if steps <= MATCH_STEP_LIMIT {
        for _ in 0..steps {
            if forward {
                state.next_search_match(cx);
            } else {
                state.previous_search_match(cx);
            }
        }
    }
    state.set_selected_range(range, cx);
}

// Match ranges are sorted and do not overlap, as gpui-base finds them.

/// The first match that starts at or after `offset`, wrapping to the first match.
fn match_at_or_after(ranges: &[Range<usize>], offset: usize) -> Option<usize> {
    (!ranges.is_empty())
        .then(|| ranges.partition_point(|range| range.start < offset) % ranges.len())
}

/// The match after the selection, or the one before it, wrapping around the text. A selected
/// match is passed over in either direction.
fn adjacent_match(
    ranges: &[Range<usize>],
    selection: &Range<usize>,
    forward: bool,
) -> Option<usize> {
    if ranges.is_empty() {
        return None;
    }
    let total = ranges.len();
    Some(if forward {
        ranges.partition_point(|range| range.start < selection.end) % total
    } else {
        let before = ranges.partition_point(|range| range.end <= selection.start);
        (before + total - 1) % total
    })
}

/// Whether `selection` is exactly one of the matches.
fn is_match(ranges: &[Range<usize>], selection: &Range<usize>) -> bool {
    ranges
        .binary_search_by_key(&selection.start, |range| range.start)
        .is_ok_and(|index| ranges[index] == *selection)
}

/// How many steps take the current match to `target` the shorter way round, and whether
/// they go forward.
fn match_steps(current: usize, target: usize, total: usize) -> (usize, bool) {
    let forward = (target + total - current) % total;
    let backward = (current + total - target) % total;
    if forward <= backward {
        (forward, true)
    } else {
        (backward, false)
    }
}

/// Ctrl+F and Ctrl+H, as gpui-base's fields report them. memoR draws its own search bar, so
/// its fields leave both keys to the window, which listens with [`on_search_shortcuts`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchShortcut {
    Find,
    Replace,
}

/// Calls `listener` when Ctrl+F or Ctrl+H is pressed in a gpui-base field inside `element`.
pub fn on_search_shortcuts<E: InteractiveElement>(
    element: E,
    listener: impl Fn(SearchShortcut, &mut Window, &mut App) + 'static,
) -> E {
    let listener = std::rc::Rc::new(listener);
    let on_replace = listener.clone();
    element
        .on_action(move |_: &Search, window, cx| listener(SearchShortcut::Find, window, cx))
        .on_action(move |_: &Replace, window, cx| on_replace(SearchShortcut::Replace, window, cx))
}

fn editor_style() -> InputEditorStyle {
    InputEditorStyle {
        foreground: color::text().into(),
        muted_foreground: color::text_muted().into(),
        background: color::surface_bg().into(),
        border: color::border().into(),
        selection: color::selection().into(),
        caret: color::caret().into(),
        ..InputEditorStyle::default()
    }
}

impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::global(cx).clone();
        let input = self.input.clone();
        div()
            .size_full()
            // Escape still reaches the text; the window only listens for it.
            .capture_action(cx.listener(|_, _: &Escape, _, cx| cx.emit(EditorEvent::Escaped)))
            .capture_action(cx.listener(|this, enter: &Enter, window, cx| {
                if !enter.secondary && !enter.shift && this.continue_list(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .when(self.locked, |area| refuse_edits(area, cx))
            // The margins look like part of the page, so a click there returns to the text.
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                let focus = input.read(cx).focus_handle(cx);
                if !focus.contains_focused(window, cx) {
                    focus.focus(window, cx);
                }
                // The window would take the focus for itself next.
                window.prevent_default();
            })
            .flex()
            .bg(color::surface_bg())
            .text_color(color::text())
            .font(theme.font.clone())
            .text_size(theme.text_size())
            .line_height(relative(theme.line_height))
            .map(|area| {
                let text = div()
                    .relative()
                    .h_full()
                    .child(Textarea::new(&self.input))
                    .when(self.locked, |text| {
                        text.child(locked_input(&self.input, cx))
                    })
                    // After the text, whose places in this frame it goes by.
                    .when(self.column.gutter > px(0.), |text| {
                        text.child(line_numbers(&self.input, self.column.gutter, &theme))
                    });
                self.column.place(area, text)
            })
    }
}

/// Catches every key that changes the text before gpui-base does; [`locked_input`] stops what is
/// typed. gpui-base has a read-only mode of its own, but turning that on throws away what can be
/// undone, and a lock pressed by mistake would cost the user that.
fn refuse_edits(area: Div, cx: &mut Context<Editor>) -> Div {
    macro_rules! refuse {
        ($area:expr, $($action:ty),+ $(,)?) => {
            $area$(.capture_action(cx.listener(|_, _: &$action, _, cx| {
                cx.stop_propagation();
                cx.emit(EditorEvent::Refused);
            })))+
        };
    }
    refuse!(
        area,
        Backspace,
        Cut,
        Delete,
        DeleteToBeginningOfLine,
        DeleteToEndOfLine,
        DeleteToNextWordEnd,
        DeleteToPreviousWordStart,
        Enter,
        Indent,
        IndentInline,
        Outdent,
        OutdentInline,
        Paste,
        Redo,
        Undo,
    )
}

/// Takes what is typed in place of the text while it is locked. Put it after the text: of the
/// handlers for the focused field, GPUI uses the one that was added last.
fn locked_input(input: &Entity<TextareaState>, cx: &Context<Editor>) -> impl IntoElement {
    let (input, editor) = (input.clone(), cx.weak_entity());
    canvas(
        |_, _, _| {},
        move |_, _, window, cx| {
            let focus = input.read(cx).focus_handle(cx);
            window.handle_input(&focus, LockedInput(editor), cx);
        },
    )
    .absolute()
}

struct LockedInput(WeakEntity<Editor>);

impl LockedInput {
    fn refuse(&self, text: &str, cx: &mut App) {
        if !text.is_empty() {
            self.0
                .update(cx, |_, cx| cx.emit(EditorEvent::Refused))
                .ok();
        }
    }
}

impl InputHandler for LockedInput {
    /// Has GPUI turn the IME off, so that keys arrive as they are and no conversion begins that
    /// could go nowhere.
    fn accepts_text_input(&mut self, _: &mut Window, _: &mut App) -> bool {
        false
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut App,
    ) {
        self.refuse(text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut App,
    ) {
        self.refuse(text, cx);
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut App) {}

    // The rest tells an IME about the text, and there is none to tell.

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut App,
    ) -> Option<UTF16Selection> {
        None
    }

    fn marked_text_range(&mut self, _: &mut Window, _: &mut App) -> Option<Range<usize>> {
        None
    }

    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<String> {
        None
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<Bounds<Pixels>> {
        None
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<usize> {
        None
    }
}

/// Room for this many digits is kept in a short text too, so that it does not move sideways
/// as it grows.
const LINE_NUMBER_MIN_DIGITS: u32 = 3;

/// The number of the caret's line. Brighter alone is easy to miss among numbers that are bright
/// enough to read.
const CURRENT_LINE_NUMBER_WEIGHT: FontWeight = FontWeight::SEMIBOLD;

/// How wide the numbers of a text with `lines` lines are, with the gap before the text.
pub fn gutter_width(lines: usize, theme: &Theme, window: &Window) -> Pixels {
    let digits = (lines.max(1).ilog10() + 1).max(LINE_NUMBER_MIN_DIGITS);
    let text_system = window.text_system();
    // The heavier digits are the wider ones, and any line can be the caret's.
    let font = text_system.resolve_font(&Font {
        weight: CURRENT_LINE_NUMBER_WEIGHT,
        ..theme.font.clone()
    });
    let digit = ('0'..='9')
        .map(|digit| text_system.layout_width(font, theme.line_number_size(), digit))
        .fold(px(0.), Pixels::max);
    (digit * digits as f32).ceil() + theme.line_number_gap()
}

/// The numbers of the lines on screen, hanging left of the text in a strip `width` wide, and the
/// rule that sets them off from it. Each number takes the place gpui-base has just laid its line
/// out in, so they cannot drift apart however the text is scrolled, wrapped or zoomed. A wrapped
/// line has its number at its first row.
fn line_numbers(input: &Entity<TextareaState>, width: Pixels, theme: &Theme) -> impl IntoElement {
    let input = input.clone();
    let font = theme.font.clone();
    let (text_size, number_size) = (theme.text_size(), theme.line_number_size());
    let gap = theme.line_number_gap();
    canvas(
        move |bounds, window, cx| {
            let state = input.read(cx);
            let (Some(rows), Some(line_height)) = (state.visible_row_range(), state.line_height())
            else {
                return Vec::new();
            };
            let current = state.text().offset_to_point(state.cursor()).row;
            let shape = |label: SharedString, size: Pixels, color: Rgba, weight: FontWeight| {
                let run = TextRun {
                    len: label.len(),
                    font: Font {
                        weight,
                        ..font.clone()
                    },
                    color: color.into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                window.text_system().shape_line(label, size, &[run], None)
            };
            // How far below the middle of its row a line of text stands. From the shaped lines, as
            // the font's own metrics are off by enough to round to another pixel.
            let below_middle = |line: &ShapedLine| (line.ascent - line.descent) / 2.;
            let body = below_middle(&shape("0".into(), text_size, color::text(), font.weight));
            let right = bounds.right() - gap;
            rows.filter_map(|row| {
                let top = state.row_bounds(row)?.top();
                let (color, weight) = if row == current {
                    (color::line_number_current(), CURRENT_LINE_NUMBER_WEIGHT)
                } else {
                    (color::line_number(), font.weight)
                };
                let line = shape((row + 1).to_string().into(), number_size, color, weight);
                // The smaller digits stand on the line the text stands on.
                let drop = body - below_middle(&line);
                Some((point(right - line.width, top + drop), line_height, line))
            })
            .collect()
        },
        move |bounds, lines: Vec<(Point<Pixels>, Pixels, ShapedLine)>, window, cx| {
            // Down the middle of the gap, on a whole pixel of the screen to stay sharp.
            let rule = point(window.pixel_snap(bounds.right() - gap / 2.), bounds.top());
            let rule = Bounds::new(rule, gpui::size(px(1.), bounds.size.height));
            window.paint_quad(fill(rule, color::line_number_rule()));
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                for (origin, line_height, line) in lines {
                    line.paint(origin, line_height, TextAlign::Left, None, window, cx)
                        .ok();
                }
            });
        },
    )
    .absolute()
    .top_0()
    .bottom_0()
    .left(-width)
    .w(width)
}

/// Rendered Markdown that can be scrolled, selected and copied. [`super::preview`] says what it
/// shows and where it stands.
pub struct MarkdownView {
    state: Entity<TextViewState>,
}

impl MarkdownView {
    pub fn new(cx: &mut App) -> Self {
        Self {
            state: cx.new(|cx| TextViewState::markdown("", cx)),
        }
    }

    pub fn set_source(&self, source: &str, cx: &mut App) {
        self.state.update(cx, |state, cx| {
            // gpui-base would add what comes after the text it was last given to that, without
            // telling when it is done, which [`Self::is_parsing`] has to know.
            state.set_text("", cx);
            state.set_text(source, cx);
        });
    }

    /// The last source is not in the view yet.
    pub fn is_parsing(&self, cx: &App) -> bool {
        self.state.read(cx).is_parsing()
    }

    /// The blocks as they are laid out, one item each, to scroll them by.
    pub fn blocks(&self, cx: &App) -> ListState {
        self.state.read(cx).list_state().clone()
    }

    pub fn redraw(&self, cx: &mut App) {
        self.state.update(cx, |_, cx| cx.notify());
    }

    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.state.read(cx).focus_handle().clone()
    }

    /// Fills its parent. A press on a link goes to `on_link` and nowhere else. No image is ever
    /// loaded: reading a note must not tell a server so. Its description takes its place.
    pub fn element(
        &self,
        theme: &Theme,
        window: &Window,
        on_link: impl Fn(&SharedString, &mut Window, &mut App) + Send + Sync + 'static,
    ) -> impl IntoElement {
        TextView::new(&self.state)
            .scrollable(true)
            .pr(size::PREVIEW_SCROLLBAR_SPACE)
            .style(markdown_style(theme, window))
            .image_source(|_| {
                ImageSource::from(|_: &mut Window, _: &mut App| {
                    Some(Err(ImageCacheError::Asset("not loaded".into())))
                })
            })
            .on_link_click(move |address, click, window, cx| {
                if !click.is_right_click() {
                    on_link(address, window, cx);
                }
            })
            .link_tooltip(|address, _, cx| Tooltip::address(address.clone(), cx))
    }
}

/// What [`MarkdownView`] makes of a source.
#[derive(Default)]
pub struct MarkdownBlocks {
    /// Where each block starts in the source, where that is known.
    pub starts: Vec<Option<usize>>,
    /// The text of every paragraph, those in lists and quotes included, in order.
    pub paragraphs: Vec<Range<usize>>,
}

pub fn markdown_blocks(source: &str) -> MarkdownBlocks {
    fn collect(block: &BlockNode, paragraphs: &mut Vec<Range<usize>>) {
        match block {
            // One made from HTML has no span.
            BlockNode::Paragraph(_) => {
                paragraphs.extend(block.span().map(|span| span.start..span.end));
            }
            BlockNode::Blockquote { children, .. }
            | BlockNode::List { children, .. }
            | BlockNode::ListItem { children, .. } => {
                children.iter().for_each(|child| collect(child, paragraphs));
            }
            _ => {}
        }
    }
    let blocks = parse_markdown(source, Arc::default()).unwrap_or_default();
    let mut paragraphs = Vec::new();
    blocks
        .iter()
        .for_each(|block| collect(block, &mut paragraphs));
    paragraphs.sort_by_key(|range| range.start);
    MarkdownBlocks {
        starts: (blocks.iter())
            .map(|block| block.span().map(|span| span.start))
            .collect(),
        paragraphs,
    }
}

/// Lets rendered text in the window be selected and copied. The window's first child.
pub fn text_selection_layer() -> impl IntoElement {
    TextSelectionLayer
}

fn markdown_style(theme: &Theme, window: &Window) -> TextViewStyle {
    let body = theme.text_size();
    let mut code_block = StyleRefinement::default()
        .font(theme.code_font())
        .text_size(body * text::PREVIEW_CODE)
        .rounded(size::PREVIEW_RADIUS);
    code_block.text.color = Some(color::text().into());
    let table = StyleRefinement::default()
        .bg(color::surface_bg())
        .rounded(size::PREVIEW_RADIUS);
    TextViewStyle::default()
        .with_dark(true)
        .with_foreground(color::text().into())
        .with_muted_foreground(color::text_secondary().into())
        .with_link(color::link().into())
        .with_link_hover(color::link_hover().into())
        .with_selection(color::selection().into())
        .with_code_background(color::code_bg().into())
        .with_border(color::preview_rule().into())
        .with_paragraph_gap(rems(body * text::PREVIEW_PARAGRAPH_GAP / window.rem_size()))
        .with_strong(HighlightStyle {
            color: Some(color::strong().into()),
            ..HighlightStyle::default()
        })
        .with_heading(move |level| {
            let index = usize::from(level.clamp(1, 6)) - 1;
            StyleRefinement::default()
                .text_size(body * text::PREVIEW_HEADINGS[index])
                .font_weight(text::HEADING_WEIGHT)
                .text_color(color::heading())
        })
        .with_inline_code(HighlightStyle {
            color: Some(color::code().into()),
            background_color: Some(color::code_bg().into()),
            ..HighlightStyle::default()
        })
        .with_inline_code_style(StyleRefinement::default().font(theme.code_font()))
        .with_list_style(StyleRefinement::default().text_color(color::markdown_marker()))
        .with_blockquote_style(StyleRefinement::default().text_color(color::quote()))
        .with_code_block(code_block.bg(color::code_block_bg()))
        .with_table(table)
}

pub enum SearchFieldEvent {
    Changed,
    /// Enter, once any IME composition is committed. `shift` is Shift+Enter.
    Submitted {
        shift: bool,
    },
    Up,
    Down,
    /// Tab, or Shift+Tab with `back`.
    Tab {
        back: bool,
    },
    /// Escape.
    Cancelled,
    /// Focus moved somewhere else.
    Blurred,
}

/// A single-line field: the one in the Ctrl+P box and the two in the search bar. It lives
/// here so that gpui-base's input APIs stay in this one module.
pub struct SearchField {
    input: Entity<InputState>,
    _subscriptions: [Subscription; 3],
}

impl EventEmitter<SearchFieldEvent> for SearchField {}

impl SearchField {
    pub fn new(placeholder: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let placeholder = placeholder.to_string();
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(placeholder);
            state.set_editor_style(editor_style());
            state
        });
        let on_event = cx.subscribe(&input, |_, _, event: &InputEvent, cx| match event {
            InputEvent::Change => cx.emit(SearchFieldEvent::Changed),
            InputEvent::PressEnter { shift, .. } => {
                cx.emit(SearchFieldEvent::Submitted { shift: *shift })
            }
            InputEvent::Blur => cx.emit(SearchFieldEvent::Blurred),
            InputEvent::Focus => {}
        });
        // gpui-base types in what the IME was converting, which the IME would then type once
        // more where the focus went, such as into the note. Heard from the window, because a
        // click on a result closes the box, and `Blur` no longer reaches its field.
        let focus = input.read(cx).focus_handle(cx);
        let on_focus_out = window.on_focus_out(&focus, cx, |_, window, _| {
            platform::cancel_ime_composition(window);
        });
        // A closed box may also be gone before the window tells of the focus. Only a field the
        // IME is still converting in counts: the one of a file being renamed goes once the
        // file is renamed, and the user may be typing in a note by then.
        let on_release = cx.on_release_in(window, |this, window, cx| {
            if this.input.read(cx).is_composing() {
                platform::cancel_ime_composition(window);
            }
        });
        Self {
            input,
            _subscriptions: [on_event, on_focus_out, on_release],
        }
    }

    pub fn text(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.input.read(cx).focus_handle(cx).focus(window, cx);
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.input.read(cx).focus_handle(cx).is_focused(window)
    }

    /// Replaces the text without a [`SearchFieldEvent::Changed`] and selects all of it, so
    /// typing starts over.
    pub fn set_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |state, cx| {
            state.set_value(text.to_string(), window, cx);
            state.select_all(window, cx);
        });
    }

    pub fn select_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |state, cx| state.select_all(window, cx));
    }

    /// [`Self::set_text`], selecting only `selected` (byte offsets): a file's name without
    /// its extension, so typing replaces the name and keeps the extension.
    pub fn set_text_selecting(
        &mut self,
        text: &str,
        selected: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.input.update(cx, |state, cx| {
            state.set_value(text.to_string(), window, cx);
            state.set_selected_range(selected, cx);
        });
    }
}

impl Render for SearchField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Up, Down and Escape move through the list instead of the field's own text, so they
        // are caught before the field handles them. An IME keeps these keys while composing.
        div()
            .w_full()
            .capture_action(cx.listener(|_, _: &MoveUp, _, cx| {
                cx.stop_propagation();
                cx.emit(SearchFieldEvent::Up);
            }))
            .capture_action(cx.listener(|_, _: &MoveDown, _, cx| {
                cx.stop_propagation();
                cx.emit(SearchFieldEvent::Down);
            }))
            .capture_action(cx.listener(|_, _: &Escape, _, cx| {
                cx.stop_propagation();
                cx.emit(SearchFieldEvent::Cancelled);
            }))
            // A single-line field passes Tab on; here it moves between fields.
            .capture_action(cx.listener(|_, _: &IndentInline, _, cx| {
                cx.stop_propagation();
                cx.emit(SearchFieldEvent::Tab { back: false });
            }))
            .capture_action(cx.listener(|_, _: &OutdentInline, _, cx| {
                cx.stop_propagation();
                cx.emit(SearchFieldEvent::Tab { back: true });
            }))
            .child(Input::new(&self.input))
    }
}

/// A vertical scrollbar for a list, drawn like the editor's. Put it in a `relative` parent
/// together with the list; it covers that parent. With `always`, it stays shown while the
/// list has more rows than fit, so the rows below are not mistaken for the end of the
/// list. Otherwise it shows only while the list scrolls, as in the editor.
pub fn list_scrollbar(handle: &UniformListScrollHandle, always: bool) -> AnyElement {
    let scrollbar = Scrollbar::vertical(handle);
    if always {
        scrollbar.mode(ScrollbarMode::Always).into_any_element()
    } else {
        scrollbar.into_any_element()
    }
}

/// The same for a pane that scrolls as a whole.
pub fn pane_scrollbar(handle: &ScrollHandle) -> AnyElement {
    Scrollbar::vertical(handle)
        .mode(ScrollbarMode::Always)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "ab ab ab": matches of "ab" at 0, 3 and 6.
    const RANGES: [Range<usize>; 3] = [0..2, 3..5, 6..8];

    #[test]
    fn match_at_or_after_wraps_to_the_first() {
        assert_eq!(match_at_or_after(&RANGES, 0), Some(0));
        assert_eq!(match_at_or_after(&RANGES, 1), Some(1));
        assert_eq!(match_at_or_after(&RANGES, 3), Some(1));
        assert_eq!(match_at_or_after(&RANGES, 7), Some(0));
        assert_eq!(match_at_or_after(&[], 0), None);
    }

    #[test]
    fn next_match_passes_over_the_selected_one() {
        assert_eq!(adjacent_match(&RANGES, &(3..5), true), Some(2));
        assert_eq!(adjacent_match(&RANGES, &(6..8), true), Some(0));
        // A caret right at the start of a match finds that match.
        assert_eq!(adjacent_match(&RANGES, &(3..3), true), Some(1));
        assert_eq!(adjacent_match(&RANGES, &(4..4), true), Some(2));
    }

    #[test]
    fn previous_match_passes_over_the_selected_one() {
        assert_eq!(adjacent_match(&RANGES, &(3..5), false), Some(0));
        assert_eq!(adjacent_match(&RANGES, &(0..2), false), Some(2));
        assert_eq!(adjacent_match(&RANGES, &(5..5), false), Some(1));
        assert_eq!(adjacent_match(&[], &(0..0), false), None);
    }

    #[test]
    fn only_an_exact_match_counts_as_selected() {
        assert!(is_match(&RANGES, &(3..5)));
        assert!(!is_match(&RANGES, &(3..4)));
        assert!(!is_match(&RANGES, &(2..5)));
        assert!(!is_match(&RANGES, &(3..3)));
    }

    #[test]
    fn steps_go_the_shorter_way_round() {
        assert_eq!(match_steps(0, 0, 5), (0, true));
        assert_eq!(match_steps(0, 2, 5), (2, true));
        assert_eq!(match_steps(0, 4, 5), (1, false));
        assert_eq!(match_steps(4, 0, 5), (1, true));
        assert_eq!(match_steps(3, 1, 5), (2, false));
    }

    #[test]
    fn a_replacement_containing_the_query_is_not_found_again() {
        // "a a" with "a" replaced by "aa" at 0: the text is now "aa a", and the search goes
        // on from the end of the new text.
        let after_replace = [0..1, 1..2, 3..4];
        assert_eq!(match_at_or_after(&after_replace, "aa".len()), Some(2));
    }
}
