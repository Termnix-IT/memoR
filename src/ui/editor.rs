//! Centered editor column, the Ctrl+P search field, and list scrollbars. This is the only
//! module that calls gpui-base APIs, so a gpui-base upgrade only has to be absorbed here
//! (see DESIGN.md §5).

use gpui::{
    AnyElement, App, AppContext as _, Context, Edges, Entity, EventEmitter, Focusable as _,
    HighlightStyle, Hsla, InteractiveElement as _, IntoElement, KeyBinding, MouseButton,
    ParentElement as _, Render, Styled as _, Subscription, UniformListScrollHandle, Window, div,
    px, relative, transparent_black,
};
use gpui_base::input::{
    Escape, Input, InputEditorStyle, InputEvent, InputState, MoveDown, MoveUp, Redo, RopeExt as _,
    TextDecoration, Textarea, TextareaState,
};
use gpui_base::{Scrollbar, ScrollbarMode, ScrollbarStyles, Theme as BaseTheme};

use crate::markdown;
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

/// Markdown files larger than this many bytes get no heading highlights.
const HEADING_SCAN_LIMIT: usize = 2 * 1024 * 1024;
/// Nor do files with more headings than this.
const HEADING_COUNT_LIMIT: usize = 10_000;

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
}

pub struct Editor {
    input: Entity<TextareaState>,
    stats: TextStats,
    /// Markdown headings are tinted.
    markdown: bool,
    /// The text has heading decorations, so clearing them needs a call.
    decorated: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<EditorEvent> for Editor {}

impl Editor {
    /// `text` uses LF line breaks; `cursor` is a UTF-8 byte offset into it. With `markdown`,
    /// headings are tinted.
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
            // Paddings sit outside the scrolled text, so only the top gets breathing room.
            state.set_editor_paddings(Edges {
                top: size::EDITOR_PADDING_TOP,
                bottom: px(0.),
                left: px(0.),
                right: px(0.),
            });
            if !text.is_empty() {
                state.set_value(text, window, cx);
            }
            state
        });
        let subscription = cx.subscribe(&input, |this: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.refresh_stats(cx);
                this.refresh_headings(cx);
                cx.emit(EditorEvent::Changed);
            }
        });
        // The file may have changed since the cursor was saved, so keep it inside the text.
        let cursor = text.floor_char_boundary(cursor);
        if cursor > 0 {
            // Scrolling to the caret needs a laid-out frame, so restore it after the first one.
            let input = input.clone();
            window.on_next_frame(move |window, cx| {
                input.update(cx, |state, cx| {
                    let position = state.text().offset_to_position(cursor);
                    state.set_cursor_position(position, window, cx);
                });
            });
        }
        let mut editor = Self {
            input,
            stats: TextStats::default(),
            markdown,
            decorated: false,
            _subscriptions: vec![subscription],
        };
        editor.refresh_stats(cx);
        editor.refresh_headings(cx);
        editor
    }

    /// The whole text with LF line breaks. Copies the buffer, so call it only when saving.
    pub fn text(&self, cx: &App) -> String {
        self.input.read(cx).text().to_string()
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

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.input.read(cx).focus_handle(cx).focus(window, cx);
    }

    /// Saving under another name can turn a file into Markdown or out of it.
    pub fn set_markdown(&mut self, markdown: bool, cx: &mut Context<Self>) {
        if self.markdown != markdown {
            self.markdown = markdown;
            self.refresh_headings(cx);
        }
    }

    /// Scans the whole text on every edit, which needs no bookkeeping of which lines an edit
    /// touched: about 1 ms per MB in a release build, plus 0.2 to 0.3 ms per thousand
    /// headings to hand the decorations over, so about 4 ms at both limits. Past
    /// [`HEADING_SCAN_LIMIT`] or [`HEADING_COUNT_LIMIT`] typing would slow down, so headings
    /// stay plain.
    fn refresh_headings(&mut self, cx: &mut Context<Self>) {
        let buffer = self.input.read(cx).text();
        let decorations: Vec<TextDecoration> =
            if self.markdown && buffer.len() <= HEADING_SCAN_LIMIT {
                let marker = HighlightStyle {
                    color: Some(color::heading_marker().into()),
                    ..HighlightStyle::default()
                };
                let title = HighlightStyle {
                    font_weight: Some(text::HEADING_WEIGHT),
                    ..HighlightStyle::default()
                };
                markdown::headings(buffer.chunks(), HEADING_COUNT_LIMIT)
                    .unwrap_or_default()
                    .into_iter()
                    .flat_map(|heading| {
                        [
                            TextDecoration::new(heading.marker, marker),
                            TextDecoration::new(heading.title, title),
                        ]
                    })
                    .filter(|decoration| !decoration.range.is_empty())
                    .collect()
            } else {
                Vec::new()
            };
        // Most edits in a plain text file have nothing to add or clear.
        if decorations.is_empty() && !self.decorated {
            return;
        }
        self.decorated = !decorations.is_empty();
        self.input
            .update(cx, |state, cx| state.set_decorations(decorations, cx));
    }

    fn refresh_stats(&mut self, cx: &App) {
        let text = self.input.read(cx).text();
        // Line breaks are LF inside the editor, one per line after the first.
        let lines = text.lines_len().max(1);
        let chars = text.len_chars().saturating_sub(lines - 1);
        self.stats = TextStats { chars, lines };
    }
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
        let theme = Theme::global(cx);
        let input = self.input.clone();
        div()
            .size_full()
            // The margins look like part of the page, so a click there returns to the text.
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                let focus = input.read(cx).focus_handle(cx);
                if !focus.contains_focused(window, cx) {
                    focus.focus(window, cx);
                }
            })
            .flex()
            .justify_center()
            .px(size::EDITOR_MIN_PADDING_X)
            .bg(color::surface_bg())
            .text_color(color::text())
            .font(theme.font.clone())
            .text_size(theme.font_size)
            .line_height(relative(theme.line_height))
            .child(
                div()
                    .h_full()
                    .w_full()
                    .max_w(theme.editor_max_width)
                    .child(Textarea::new(&self.input)),
            )
    }
}

pub enum SearchFieldEvent {
    Changed,
    /// Enter, once any IME composition is committed.
    Submitted,
    Up,
    Down,
    /// Escape.
    Cancelled,
    /// Focus moved somewhere else.
    Blurred,
}

/// The single-line field of the Ctrl+P box. It lives here so that gpui-base's input APIs
/// stay in this one module.
pub struct SearchField {
    input: Entity<InputState>,
    _subscription: Subscription,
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
        let subscription = cx.subscribe(&input, |_, _, event: &InputEvent, cx| match event {
            InputEvent::Change => cx.emit(SearchFieldEvent::Changed),
            InputEvent::PressEnter { .. } => cx.emit(SearchFieldEvent::Submitted),
            InputEvent::Blur => cx.emit(SearchFieldEvent::Blurred),
            InputEvent::Focus => {}
        });
        Self {
            input,
            _subscription: subscription,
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
