//! Ctrl+F and Ctrl+H: the search bar over the top right corner of the editor. gpui-base finds
//! and highlights the matches (through `editor.rs`); this module draws the bar and decides
//! where each search goes.

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, WeakEntity, Window, div, prelude::FluentBuilder, transparent_black,
};

use super::editor::{Editor, SearchField, SearchFieldEvent, SearchShortcut, SearchStatus};
use super::status_bar::Notice;
use super::tooltip::Tooltip;
use super::{Find, FindAndReplace, FindNext, FindPrevious, MemorWindow, icon};
use crate::assets::icon::{ARROW_DOWN, ARROW_UP, CHEVRON_DOWN, CHEVRON_RIGHT, TAB_CLOSE};
use crate::theme::{color, size, text};

/// Group name for a search bar button, so its icon can react to the button's hover.
const BUTTON_GROUP: &str = "find-bar-button";

pub(super) struct FindBar {
    query: Entity<SearchField>,
    replacement: Entity<SearchField>,
    open: bool,
    replace_open: bool,
    case_sensitive: bool,
    /// The editor whose matches are highlighted. When another tab becomes active, this one's
    /// search ends and the new tab's begins.
    searching: Option<WeakEntity<Editor>>,
    /// A match was just selected. Once it is drawn, the text scrolls if the match is under
    /// the bar.
    reveal: bool,
    _subscriptions: [Subscription; 2],
}

impl FindBar {
    fn query(&self, cx: &App) -> String {
        self.query.read(cx).text(cx)
    }

    fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.query.read(cx).is_focused(window, cx)
            || self.replacement.read(cx).is_focused(window, cx)
    }
}

impl MemorWindow {
    pub(super) fn find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        self.open_find(false, window, cx);
    }

    pub(super) fn find_and_replace(
        &mut self,
        _: &FindAndReplace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_find(true, window, cx);
    }

    pub(super) fn find_next(&mut self, _: &FindNext, window: &mut Window, cx: &mut Context<Self>) {
        self.step_find(true, window, cx);
    }

    pub(super) fn find_previous(
        &mut self,
        _: &FindPrevious,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_find(false, window, cx);
    }

    /// Ctrl+F or Ctrl+H pressed in the text or in one of the bar's fields.
    pub(super) fn on_search_shortcut(
        &mut self,
        shortcut: SearchShortcut,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_find(shortcut == SearchShortcut::Replace, window, cx);
    }

    fn active_editor(&self) -> Option<Entity<Editor>> {
        self.tabs
            .get(self.active)
            .and_then(|tab| tab.editor())
            .cloned()
    }

    /// Shows the bar, with the replace row for Ctrl+H. Text selected on one line becomes the
    /// query; otherwise the last query is selected, so typing replaces it.
    fn open_find(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        // The matches are marked in the text itself.
        let place = self.leave_preview(window, cx);
        if self.find.is_none() {
            self.find = Some(self.new_find_bar(window, cx));
        }
        let editor = self.active_editor();
        let Some(bar) = self.find.as_mut() else {
            return;
        };
        // Pressed again inside the bar, the keys only select the query.
        let selection = if bar.has_focus(window, cx) {
            None
        } else {
            editor.and_then(|editor| editor.read(cx).selection_for_search(cx))
        };
        bar.open = true;
        bar.replace_open = replace;
        let (query, replacement) = (bar.query.clone(), bar.replacement.clone());
        query.update(cx, |field, cx| match &selection {
            Some(text) => field.set_text(text, window, cx),
            None => field.select_all(window, cx),
        });
        // With something to look for already, Ctrl+H goes straight to the replacement.
        if replace && !query.read(cx).text(cx).is_empty() {
            replacement.update(cx, |field, cx| {
                field.select_all(window, cx);
                field.focus(window, cx);
            });
        } else {
            query.update(cx, |field, cx| field.focus(window, cx));
        }
        self.search_in_active(true, cx);
        let found = (self.active_editor())
            .is_some_and(|editor| editor.read(cx).search_status(cx).total > 0);
        if !found {
            self.scroll_text_to(place, window, cx);
        }
    }

    fn new_find_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> FindBar {
        let query = cx.new(|cx| SearchField::new("検索", window, cx));
        let replacement = cx.new(|cx| SearchField::new("置換後の文字列", window, cx));
        let on_query = cx.subscribe_in(&query, window, |this, _, event, window, cx| match event {
            SearchFieldEvent::Changed => this.search_in_active(true, cx),
            SearchFieldEvent::Submitted { shift } => this.step_find(!shift, window, cx),
            SearchFieldEvent::Tab { back: false } => this.focus_replacement(window, cx),
            SearchFieldEvent::Cancelled => this.close_find(window, cx),
            _ => {}
        });
        let on_replacement =
            cx.subscribe_in(
                &replacement,
                window,
                |this, _, event, window, cx| match event {
                    SearchFieldEvent::Submitted { .. } => this.replace_one(window, cx),
                    SearchFieldEvent::Tab { back: true } => this.focus_query(window, cx),
                    SearchFieldEvent::Cancelled => this.close_find(window, cx),
                    _ => {}
                },
            );
        FindBar {
            query,
            replacement,
            open: false,
            replace_open: false,
            case_sensitive: false,
            searching: None,
            reveal: false,
            _subscriptions: [on_query, on_replacement],
        }
    }

    fn focus_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(bar) = &self.find {
            bar.query.update(cx, |field, cx| field.focus(window, cx));
        }
    }

    fn focus_replacement(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(bar) = self.find.as_ref().filter(|bar| bar.replace_open) {
            bar.replacement
                .update(cx, |field, cx| field.focus(window, cx));
        }
    }

    /// Searches the active tab for the bar's query and ends the search in the tab that had it
    /// before. With `select`, the first match at or after the caret is selected, so typing a
    /// query moves on from where the user was.
    fn search_in_active(&mut self, select: bool, cx: &mut Context<Self>) {
        let editor = self.active_editor();
        let Some(bar) = self.find.as_mut().filter(|bar| bar.open) else {
            return;
        };
        let query = bar.query(cx);
        let case_sensitive = bar.case_sensitive;
        let previous = bar.searching.take().and_then(|weak| weak.upgrade());
        if let Some(previous) = previous.filter(|previous| Some(previous) != editor.as_ref()) {
            previous.update(cx, |editor, cx| editor.end_search(cx));
        }
        if let Some(editor) = &editor {
            editor.update(cx, |editor, cx| {
                editor.set_search(&query, case_sensitive, cx);
                if select && !query.is_empty() {
                    editor.select_match_from_caret(cx);
                }
            });
            bar.reveal |= select;
        }
        bar.searching = editor.as_ref().map(Entity::downgrade);
        cx.notify();
    }

    /// The active tab changed while the bar is open: carry the search over. Called while
    /// drawing, so the work waits until the frame is done.
    pub(super) fn follow_active_tab(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(bar) = self.find.as_ref().filter(|bar| bar.open) else {
            return;
        };
        let searching = bar.searching.as_ref().and_then(WeakEntity::upgrade);
        if searching != self.active_editor() {
            cx.defer_in(window, |this, _, cx| this.search_in_active(false, cx));
        }
    }

    /// F3, Shift+F3, Enter in the query and the arrow buttons: selects the next or previous
    /// match from the caret. With nothing to look for yet, opens the bar instead.
    fn step_find(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bar) = self.find.as_ref() else {
            self.open_find(false, window, cx);
            return;
        };
        let query = bar.query(cx);
        if query.is_empty() {
            self.open_find(false, window, cx);
            return;
        }
        let (open, case_sensitive) = (bar.open, bar.case_sensitive);
        let place = self.leave_preview(window, cx);
        if open {
            self.search_in_active(false, cx);
        }
        let Some(editor) = self.active_editor() else {
            return;
        };
        let found = editor.update(cx, |editor, cx| {
            if !open {
                editor.set_search(&query, case_sensitive, cx);
            }
            let found = editor.select_adjacent_match(forward, cx);
            // F3 with the bar closed selects the match without highlighting the others.
            if !open {
                editor.end_search(cx);
            }
            found
        });
        if let Some(bar) = self.find.as_mut().filter(|_| open) {
            bar.reveal |= found;
        }
        if !found {
            self.scroll_text_to(place, window, cx);
        }
        // With the bar open, its count already says so.
        if !found && !open {
            self.show_notice(
                Notice::info(format!("「{query}」は見つかりませんでした。")),
                cx,
            );
        }
        cx.notify();
    }

    fn replace_one(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bar) = self.find.as_ref().filter(|bar| bar.open) else {
            return;
        };
        let replacement = bar.replacement.read(cx).text(cx);
        if bar.query(cx).is_empty() {
            return;
        }
        self.search_in_active(false, cx);
        if let Some(editor) = self.active_editor() {
            editor.update(cx, |editor, cx| {
                editor.replace_match(&replacement, window, cx)
            });
            if let Some(bar) = self.find.as_mut() {
                bar.reveal = true;
            }
        }
        cx.notify();
    }

    fn replace_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bar) = self.find.as_ref().filter(|bar| bar.open) else {
            return;
        };
        let replacement = bar.replacement.read(cx).text(cx);
        if bar.query(cx).is_empty() {
            return;
        }
        self.search_in_active(false, cx);
        let Some(editor) = self.active_editor() else {
            return;
        };
        let count = editor.update(cx, |editor, cx| {
            editor.replace_all_matches(&replacement, window, cx)
        });
        if count > 0 {
            self.show_notice(Notice::info(format!("{count}件を置き換えました。")), cx);
        }
        cx.notify();
    }

    fn toggle_case(&mut self, cx: &mut Context<Self>) {
        if let Some(bar) = self.find.as_mut() {
            bar.case_sensitive = !bar.case_sensitive;
        }
        self.search_in_active(true, cx);
    }

    fn toggle_replace(&mut self, cx: &mut Context<Self>) {
        if let Some(bar) = self.find.as_mut() {
            bar.replace_open = !bar.replace_open;
        }
        cx.notify();
    }

    /// Escape or the close button: hides the bar and the highlights, and returns to the text
    /// if the bar had focus. The query stays for F3 and the next Ctrl+F.
    pub(super) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let had_focus = self
            .find
            .as_ref()
            .is_some_and(|bar| bar.has_focus(window, cx));
        self.hide_find(cx);
        if had_focus {
            self.focus_active(window, cx);
        }
    }

    /// Hides the bar without moving focus: Escape pressed in the text.
    pub(super) fn hide_find(&mut self, cx: &mut Context<Self>) {
        let Some(bar) = self.find.as_mut().filter(|bar| bar.open) else {
            return;
        };
        bar.open = false;
        if let Some(editor) = bar.searching.take().and_then(|weak| weak.upgrade()) {
            editor.update(cx, |editor, cx| editor.end_search(cx));
        }
        cx.notify();
    }

    /// After a match is selected, checks once the frame is drawn that the match is not under
    /// the bar, and scrolls the text down if it is.
    pub(super) fn reveal_selected_match(&mut self, window: &Window) {
        let top = self.find_bar_top();
        let editor = self.active_editor();
        let Some(bar) = self.find.as_mut().filter(|bar| bar.open && bar.reveal) else {
            return;
        };
        bar.reveal = false;
        let covered = covered_height(top, bar.replace_open);
        if let Some(editor) = editor.map(|editor| editor.downgrade()) {
            window.on_next_frame(move |_, cx| {
                editor
                    .update(cx, |editor, cx| editor.reveal_caret_below(covered, cx))
                    .ok();
            });
        }
    }

    /// Between the top of the editor and the bar. In Notepad mode the row of the action bar is
    /// empty but for its buttons, and makes gap enough.
    fn find_bar_top(&self) -> Pixels {
        if self.vault_root.is_some() {
            size::FIND_BAR_MARGIN
        } else {
            Pixels::ZERO
        }
    }

    /// The bar, while it is open and the text it searches is shown. It floats over the top right corner of the editor and
    /// narrows with the window.
    pub(super) fn find_bar_element(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let bar = self.find.as_ref().filter(|bar| bar.open)?;
        (self.tabs.get(self.active)).filter(|tab| tab.mode().shows_text())?;
        let status = self
            .active_editor()
            .map(|editor| editor.read(cx).search_status(cx))
            .unwrap_or_default();
        let count = count_label(bar.query(cx).is_empty(), status);
        let has_matches = status.total > 0;
        let locked = (self.tabs.get(self.active)).is_some_and(|tab| tab.view.locked);
        let can_replace = has_matches && !locked;
        let query_focused = bar.query.read(cx).is_focused(window, cx);
        let replacement_focused = bar.replacement.read(cx).is_focused(window, cx);

        let first_row = div()
            .flex()
            .items_center()
            .gap(size::FIND_BAR_GAP)
            .child(icon_button(
                "find-toggle-replace",
                if bar.replace_open {
                    CHEVRON_DOWN
                } else {
                    CHEVRON_RIGHT
                },
                if bar.replace_open {
                    "置換を隠す"
                } else {
                    "置換を表示する（Ctrl+H）"
                },
                true,
                cx.listener(|this, _, _, cx| this.toggle_replace(cx)),
            ))
            .child(field(bar.query.clone(), query_focused).children(count.map(
                |(label, missing)| {
                    // In a narrow editor the count gives way to the query, cut short with "…".
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(text::UI_SMALL)
                        .text_color(if missing {
                            color::notice_error()
                        } else {
                            color::text_muted()
                        })
                        .child(label)
                },
            )))
            .child(
                div()
                    .id("find-case")
                    .group(BUTTON_GROUP)
                    .flex_none()
                    .size(size::FIND_BUTTON)
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(size::BUTTON_RADIUS)
                    .border_1()
                    .cursor_pointer()
                    .text_size(text::UI_SMALL)
                    .map(|button| {
                        if bar.case_sensitive {
                            button
                                .bg(color::toggle_on_bg())
                                .border_color(color::toggle_on_border())
                                .text_color(color::text())
                        } else {
                            // The border stays, unseen, so "Aa" does not shift when toggled.
                            button
                                .border_color(transparent_black())
                                .text_color(color::text_muted())
                                .hover(|button| button.bg(color::hover_bg()))
                        }
                    })
                    .group_hover(BUTTON_GROUP, |button| button.text_color(color::text()))
                    .tooltip(Tooltip::text("大文字と小文字を区別する"))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_case(cx)))
                    .child("Aa"),
            )
            .child(icon_button(
                "find-previous",
                ARROW_UP,
                "前を検索（Shift+F3）",
                has_matches,
                cx.listener(|this, _, window, cx| this.step_find(false, window, cx)),
            ))
            .child(icon_button(
                "find-next",
                ARROW_DOWN,
                "次を検索（F3）",
                has_matches,
                cx.listener(|this, _, window, cx| this.step_find(true, window, cx)),
            ))
            // A wider gap before the close button, so clicking the down arrow again and again
            // does not close the bar by a slip.
            .child(
                div()
                    .flex_none()
                    .pl(size::FIND_CLOSE_GAP - size::FIND_BAR_GAP)
                    .child(icon_button(
                        "find-close",
                        TAB_CLOSE,
                        "閉じる（Esc）",
                        true,
                        cx.listener(|this, _, window, cx| this.close_find(window, cx)),
                    )),
            );

        let second_row = bar.replace_open.then(|| {
            div()
                .flex()
                .items_center()
                .gap(size::FIND_BAR_GAP)
                // Lines the field up with the query above it.
                .child(div().flex_none().w(size::FIND_BUTTON))
                .child(field(bar.replacement.clone(), replacement_focused))
                // The same extra gap as before the close button above, so both fields end at
                // the same place.
                .child(
                    div()
                        .flex_none()
                        .pl(size::FIND_CLOSE_GAP - size::FIND_BAR_GAP)
                        .child(text_button(
                            "find-replace-one",
                            "置換",
                            can_replace,
                            cx.listener(|this, _, window, cx| this.replace_one(window, cx)),
                        )),
                )
                .child(text_button(
                    "find-replace-all",
                    "すべて置換",
                    can_replace,
                    cx.listener(|this, _, window, cx| this.replace_all(window, cx)),
                ))
        });

        // The outer layer only places the bar; it takes no clicks, so the text around the bar
        // stays usable.
        Some(
            div()
                .absolute()
                .top(self.find_bar_top())
                .left(size::FIND_BAR_MARGIN)
                .right(size::FIND_BAR_MARGIN)
                .flex()
                .justify_end()
                .child(
                    div()
                        .id("find-bar")
                        .occlude()
                        .w(size::FIND_BAR_WIDTH)
                        .max_w_full()
                        .flex()
                        .flex_col()
                        .gap(size::FIND_BAR_GAP)
                        .p(size::FIND_BAR_PADDING)
                        .bg(color::popup_bg())
                        .border_1()
                        .border_color(color::popup_border())
                        .rounded(size::FIND_BAR_RADIUS)
                        .text_size(text::UI)
                        .child(first_row)
                        .children(second_row),
                )
                .into_any_element(),
        )
    }
}

/// How far down the editor a bar that starts at `top` reaches: one row of controls, or two with
/// the replace row.
fn covered_height(top: Pixels, replace_open: bool) -> Pixels {
    let rows = if replace_open { 2. } else { 1. };
    top + size::BORDER * 2.
        + size::FIND_BAR_PADDING * 2.
        + size::FIND_FIELD_HEIGHT * rows
        + size::FIND_BAR_GAP * (rows - 1.)
}

/// The text after the query: "2/5", or that nothing matches (`true`, shown as an error).
/// Nothing while the query is empty.
fn count_label(query_empty: bool, status: SearchStatus) -> Option<(SharedString, bool)> {
    if query_empty {
        None
    } else if status.total == 0 {
        Some(("0件".into(), true))
    } else {
        let current = status.current.map_or(0, |index| index + 1);
        Some((format!("{current}/{}", status.total).into(), false))
    }
}

/// A text field of the bar, with a border that brightens while it has focus.
fn field(input: Entity<SearchField>, focused: bool) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .h(size::FIND_FIELD_HEIGHT)
        .px(size::FIND_FIELD_PADDING_X)
        .flex()
        .items_center()
        .gap(size::FIND_BAR_GAP)
        .bg(color::surface_bg())
        .border_1()
        .border_color(if focused {
            color::field_focus_border()
        } else {
            color::popup_border()
        })
        .rounded(size::BUTTON_RADIUS)
        .child(div().flex_1().min_w(size::FIND_FIELD_MIN_TEXT).child(input))
}

fn icon_button(
    id: &'static str,
    path: &'static str,
    tooltip: &'static str,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .group(id)
        .flex_none()
        .size(size::FIND_BUTTON)
        .flex()
        .items_center()
        .justify_center()
        .rounded(size::BUTTON_RADIUS)
        .tooltip(Tooltip::text(tooltip))
        .when(enabled, |button| {
            button
                .cursor_pointer()
                .hover(|button| button.bg(color::hover_bg()))
                .on_click(on_click)
        })
        .child(icon(path, size::ICON).map(|glyph| {
            if enabled {
                glyph
                    .text_color(color::text_muted())
                    .group_hover(id, |glyph| glyph.text_color(color::text()))
            } else {
                glyph.text_color(color::text_disabled())
            }
        }))
}

fn text_button(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex_none()
        .h(size::FIND_FIELD_HEIGHT)
        .px(size::FIND_FIELD_PADDING_X)
        .flex()
        .items_center()
        .rounded(size::BUTTON_RADIUS)
        .border_1()
        .text_size(text::UI_SMALL)
        .whitespace_nowrap()
        .map(|button| {
            if enabled {
                button
                    .border_color(color::popup_border())
                    .cursor_pointer()
                    .text_color(color::text_secondary())
                    .hover(|button| button.bg(color::hover_bg()).text_color(color::text()))
                    .on_click(on_click)
            } else {
                // The border steps back along with the label.
                button
                    .border_color(color::border())
                    .text_color(color::text_disabled())
            }
        })
        .child(label)
}

#[cfg(test)]
mod tests {
    use gpui::px;

    use super::*;

    #[test]
    fn covered_height_grows_with_the_replace_row() {
        assert_eq!(covered_height(px(12.), false), px(52.));
        assert_eq!(covered_height(px(12.), true), px(82.));
    }

    /// The first row holds five buttons beside the search field. In the narrowest editor,
    /// beside a sidebar that a narrow window has narrowed as far as it goes, the field must
    /// still fit its typed text.
    #[test]
    fn search_field_fits_the_narrowest_editor() {
        let border = px(1.);
        let editor = super::super::tab_bar::title_row_min_width();
        let bar = editor - size::FIND_BAR_MARGIN * 2.;
        let row = bar - border * 2. - size::FIND_BAR_PADDING * 2.;
        let field = row
            - (size::FIND_BUTTON + size::FIND_BAR_GAP) * 5.
            - (size::FIND_CLOSE_GAP - size::FIND_BAR_GAP);
        let text = field - border * 2. - size::FIND_FIELD_PADDING_X * 2. - size::FIND_BAR_GAP;
        assert!(text >= size::FIND_FIELD_MIN_TEXT, "{text:?}");
    }

    #[test]
    fn count_label_shows_position_or_no_match() {
        let found = SearchStatus {
            current: Some(1),
            total: 5,
        };
        assert_eq!(count_label(true, found), None);
        assert_eq!(count_label(false, found), Some(("2/5".into(), false)));
        assert_eq!(
            count_label(false, SearchStatus::default()),
            Some(("0件".into(), true))
        );
    }
}
