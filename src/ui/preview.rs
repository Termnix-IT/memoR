//! A tab's Markdown as it reads. The preview follows the text of its editor by itself, so it can
//! take the editor's place or, later, stand beside it.

use gpui::{
    App, AppContext as _, AsyncApp, Context, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, KeyDownEvent, ListOffset, MouseButton, ParentElement as _, Pixels, Render,
    SharedString, Styled as _, Subscription, Task, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px, relative,
};

use super::TextColumn;
use super::editor::{Editor, EditorEvent, MarkdownView, markdown_blocks};
use crate::markdown::{self, BlockLines};
use crate::theme::{Theme, color};

/// A text up to this many bytes is made ready at once, so that it is there in the first frame;
/// a longer one on a background thread. gpui-base draws the same line.
const AT_ONCE_LIMIT: usize = 4 * 1024;
/// From this many bytes the wait may be long enough for a blank page to look like lost text, so
/// it says what is going on. A shorter text is there before such words could be read.
const SLOW_LIMIT: usize = 256 * 1024;
/// Up and Down scroll this many lines, and Page Up and Page Down leave this many in view.
const ARROW_LINES: f32 = 2.;
const PAGE_OVERLAP_LINES: f32 = 2.;

pub enum PreviewEvent {
    /// The user tried to write.
    Typed,
    /// A link that does not lead to the web was pressed.
    LinkRefused,
    /// A link whose address stands elsewhere in the text (`[a][b]`) was pressed. gpui-base does
    /// not say where it leads.
    LinkUnknown,
}

pub struct Preview {
    editor: Entity<Editor>,
    view: MarkdownView,
    blocks: BlockLines,
    /// The text has changed since it was last taken.
    stale: bool,
    /// The text was taken and is being made ready.
    preparing: Option<Task<()>>,
    /// The text taken last is a long one.
    slow: bool,
    /// The line to have at the top once the text is in; the preview stays blank until then.
    goal: Option<usize>,
    /// Where that put the top. Still there means the user has not scrolled.
    settled: Option<ListOffset>,
    column: TextColumn,
    above: Pixels,
    _subscription: Subscription,
}

impl EventEmitter<PreviewEvent> for Preview {}

impl Preview {
    pub fn new(editor: Entity<Editor>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&editor, |this, _, event, cx| {
            if matches!(event, EditorEvent::Changed) && !this.stale {
                this.stale = true;
                cx.notify();
            }
        });
        Self {
            editor,
            view: MarkdownView::new(cx),
            blocks: BlockLines::default(),
            stale: true,
            preparing: None,
            slow: false,
            goal: Some(0),
            settled: None,
            column: TextColumn::centered(Pixels::MAX, px(0.)),
            above: px(0.),
            _subscription: subscription,
        }
    }

    /// Where the preview goes, as [`Editor::set_place`]. The space above does not scroll.
    pub fn set_place(&mut self, column: TextColumn, above: Pixels) {
        self.column = column;
        self.above = above;
    }

    /// Puts what `line` of the text, counted from 0, became at the top.
    pub fn show_line(&mut self, line: usize, cx: &mut Context<Self>) {
        self.goal = Some(line);
        self.settled = None;
        cx.notify();
    }

    /// The line of the text whose place is at the top.
    pub fn top_line(&self, cx: &App) -> usize {
        if let Some(line) = self.goal {
            return line;
        }
        let blocks = self.view.blocks(cx);
        let top = blocks.logical_scroll_top();
        let fraction = blocks
            .bounds_for_item(top.item_ix)
            .filter(|bounds| bounds.size.height > px(0.))
            .map_or(0., |bounds| top.offset_in_item / bounds.size.height);
        self.blocks.line_at(top.item_ix, fraction)
    }

    /// [`Self::top_line`], if the user has scrolled since [`Self::show_line`].
    pub fn scrolled_to(&self, cx: &App) -> Option<usize> {
        let settled = self.settled?;
        (self.view.blocks(cx).logical_scroll_top() != settled).then(|| self.top_line(cx))
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.view.focus_handle(cx).focus(window, cx);
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.view.focus_handle(cx).is_focused(window)
    }

    /// Takes the text of the editor and has it parsed.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.stale = false;
        let text = self.editor.read(cx).text(cx);
        self.slow = text.len() >= SLOW_LIMIT;
        if text.len() <= AT_ONCE_LIMIT {
            let (source, blocks) = prepare(&text);
            self.take(&source, blocks, cx);
            return;
        }
        if self.goal.is_some() {
            // Out of sight until then, but Ctrl+A and Ctrl+C would still copy the old text.
            self.view.set_source("", cx);
        }
        let prepared = cx.background_spawn(async move { prepare(&text) });
        self.preparing = Some(
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                let (source, blocks) = prepared.await;
                this.update(cx, |this, cx| {
                    this.preparing = None;
                    this.take(&source, blocks, cx);
                    cx.notify();
                })
                .ok();
            }),
        );
    }

    fn take(&mut self, source: &str, blocks: BlockLines, cx: &mut Context<Self>) {
        // gpui-base goes back to the top when the number of blocks changes.
        self.goal = Some(self.top_line(cx));
        self.settled = None;
        self.blocks = blocks;
        self.view.set_source(source, cx);
    }

    /// Scrolls to `goal`: first to its block, and once that has a height, down into it.
    fn settle(&mut self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (block, fraction) = self.blocks.block_at(line);
        let list = self.view.blocks(cx);
        // gpui-base would do this next, and lose the place set here.
        if list.item_count() != self.blocks.len() {
            list.reset(self.blocks.len());
        }
        let start = ListOffset {
            item_ix: block,
            offset_in_item: px(0.),
        };
        list.scroll_to(start);
        if line == 0 {
            self.goal = None;
            self.settled = Some(start);
            return;
        }
        cx.on_next_frame(window, move |this, window, cx| {
            // Another text or line has come in between.
            if this.goal != Some(line) || this.stale || this.preparing.is_some() {
                return;
            }
            if let Some(bounds) = list.bounds_for_item(block) {
                list.scroll_to(ListOffset {
                    item_ix: block,
                    offset_in_item: bounds.size.height * fraction,
                });
            }
            this.goal = None;
            this.view.redraw(cx);
            cx.notify();
            // Near the end of the text the list stops short of the line.
            cx.on_next_frame(window, |this, _, cx| {
                if this.goal.is_none() && this.settled.is_none() {
                    this.settled = Some(this.view.blocks(cx).logical_scroll_top());
                }
            });
        });
    }

    fn scroll_by(&mut self, distance: Pixels, cx: &mut Context<Self>) {
        self.view.blocks(cx).scroll_by(distance);
        self.view.redraw(cx);
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        if modifiers.alt || modifiers.platform {
            return;
        }
        let list = self.view.blocks(cx);
        let theme = Theme::global(cx);
        let line = theme.text_size() * theme.line_height;
        let page = (list.viewport_bounds().size.height - line * PAGE_OVERLAP_LINES).max(line);
        match keystroke.key.as_str() {
            "home" => self.scroll_by(-Pixels::MAX, cx),
            "end" => {
                list.scroll_to_end();
                self.view.redraw(cx);
            }
            _ if modifiers.control => return,
            "up" => self.scroll_by(-line * ARROW_LINES, cx),
            "down" => self.scroll_by(line * ARROW_LINES, cx),
            "pageup" => self.scroll_by(-page, cx),
            "pagedown" => self.scroll_by(page, cx),
            "space" if modifiers.shift => self.scroll_by(-page, cx),
            "space" => self.scroll_by(page, cx),
            "enter" | "backspace" | "delete" => cx.emit(PreviewEvent::Typed),
            _ if keystroke.key_char.is_some() => cx.emit(PreviewEvent::Typed),
            _ => return,
        }
        cx.stop_propagation();
    }
}

fn prepare(text: &str) -> (String, BlockLines) {
    let source = markdown::fence_properties(text);
    let blocks = markdown_blocks(&source);
    // The breaks change neither the lines nor the blocks.
    let lines = BlockLines::new(&source, blocks.starts);
    (
        markdown::keep_line_breaks(&source, &blocks.paragraphs),
        lines,
    )
}

impl Render for Preview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.stale && self.preparing.is_none() {
            self.refresh(cx);
        }
        if let Some(line) = self.goal
            && self.preparing.is_none()
            && !self.view.is_parsing(cx)
        {
            self.settle(line, window, cx);
        }
        let theme = Theme::global(cx).clone();
        let this = cx.weak_entity();
        let on_link = move |address: &SharedString, _: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| {
                // A page out of sight still takes the mouse, and may be the old text.
                if this.goal.is_some() {
                } else if markdown::opens_outside(address) {
                    cx.open_url(address);
                } else if address.is_empty() {
                    cx.emit(PreviewEvent::LinkUnknown);
                } else {
                    cx.emit(PreviewEvent::LinkRefused);
                }
            })
            .ok();
        };
        let focus = self.view.focus_handle(cx);
        let page = div()
            .h_full()
            .pt(self.above)
            // Not in sight on its way to the line it opens at.
            .when(self.goal.is_some(), |page| page.opacity(0.))
            .child(self.view.element(&theme, window, on_link));
        let page = div()
            .relative()
            .h_full()
            .when(self.goal.is_some() && self.slow, |page| {
                page.child(
                    div()
                        .absolute()
                        .top(self.above)
                        .left_0()
                        .text_color(color::text_secondary())
                        .child("プレビューを準備しています…"),
                )
            })
            .child(page);
        let area = div()
            .size_full()
            .on_key_down(cx.listener(Self::on_key_down))
            // The margins look like part of the page.
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                if !focus.is_focused(window) {
                    focus.focus(window, cx);
                }
                window.prevent_default();
            })
            .flex()
            .bg(color::surface_bg())
            .text_color(color::text())
            .font(theme.font.clone())
            .text_size(theme.text_size())
            .line_height(relative(theme.line_height));
        self.column.place(area, page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_breaks_between_words_are_kept() {
        let text = "一\n二\n\n- ```\n  abc\n  def\n  ```\n- 三\n  四\n\n> 五\n> 六\n\n    code\n    code\n\n<pre>\nx\ny\n</pre>\n\n七\n八";
        let (source, lines) = prepare(text);
        assert_eq!(
            source,
            "一  \n二\n\n- ```\n  abc\n  def\n  ```\n- 三  \n  四\n\n> 五  \n> 六\n\n    code\n    code\n\n<pre>\nx\ny\n</pre>\n\n七  \n八"
        );
        // The view gets as many blocks from the text it is given.
        assert_eq!(lines.len(), markdown_blocks(&source).starts.len());
        assert_eq!(lines.block_at(21).0, lines.len() - 1);
    }

    #[test]
    fn a_footnote_takes_no_line() {
        let (_, lines) = prepare("本文[^1]\n\n[^1]: 注");
        assert_eq!(lines.block_at(0), (0, 0.));
    }
}
