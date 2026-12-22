//! Ctrl+P in Vault mode: type part of a file's path, pick a match, open it.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FontWeight, HighlightStyle,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render, ScrollStrategy,
    StatefulInteractiveElement as _, Styled as _, StyledText, Subscription, Task,
    UniformListScrollHandle, Window, div, prelude::FluentBuilder, uniform_list,
};

use super::editor::{SearchField, SearchFieldEvent, list_scrollbar};
use super::title_bar;
use super::{MemorWindow, QuickOpenFile, icon, row_accent};
use crate::assets::icon::SEARCH;
use crate::fuzzy::{self, Match};
use crate::theme::{color, size, text};
use crate::workspace;

/// More matches than this are not worth scrolling through; typing more narrows them.
const MATCH_LIMIT: usize = 200;
/// Ctrl+P lists at most this many files, so a huge folder cannot exhaust memory.
const SCAN_LIMIT: usize = 100_000;

impl MemorWindow {
    /// Opens Ctrl+P, or closes it if it is open. Vault mode only.
    pub(super) fn quick_open_file(
        &mut self,
        _: &QuickOpenFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.vault_root.clone() else {
            return;
        };
        if self.quick_open.is_some() {
            self.close_quick_open(window, cx);
            return;
        }
        // The last scan shows at once; a new one runs so files added since then appear.
        let files = self.vault_files.clone();
        let view = cx.new(|cx| QuickOpen::new(root.clone(), files, window, cx));
        let subscription =
            cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
                QuickOpenEvent::Open(path) => {
                    let path = path.clone();
                    this.close_quick_open(window, cx);
                    this.open_paths(vec![path], window, cx);
                }
                QuickOpenEvent::Dismissed => this.close_quick_open(window, cx),
            });
        self.quick_open = Some((view, subscription));
        self.scan_vault(root, cx);
        cx.notify();
    }

    fn close_quick_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((view, _)) = self.quick_open.take() else {
            return;
        };
        // Give focus back to the editor, unless it has already moved on: a confirmation
        // dialog opened by a shortcut must keep it.
        let moved_on = window.focused(cx).is_some() && !view.read(cx).has_focus(window, cx);
        if !moved_on {
            self.focus_active(window, cx);
        }
        cx.notify();
    }

    /// Keeps a new list of the Vault's files for the next Ctrl+P or Vault search, and hands
    /// it to the ones open.
    pub(super) fn share_vault_files(&mut self, files: Arc<Vec<String>>, cx: &mut Context<Self>) {
        self.vault_files = Some(files.clone());
        if let Some((view, _)) = &self.quick_open {
            view.update(cx, |view, cx| view.set_candidates(files.clone(), cx));
        }
        if let Some((view, _)) = &self.vault_search {
            view.update(cx, |view, cx| view.set_files(files, cx));
        }
    }

    /// Lists the Vault's files again, in place of a scan still running. `vault_scan` is set
    /// while it runs.
    pub(super) fn scan_vault(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        let cancel = Arc::new(AtomicBool::new(false));
        if let Some(previous) = self.vault_scan.replace(cancel.clone()) {
            previous.store(true, Ordering::Relaxed);
        }
        let filter = self.file_filter.clone();
        cx.spawn(async move |this, cx| {
            let flag = cancel.clone();
            let files = cx
                .background_executor()
                .spawn(async move { workspace::scan_files(&root, &filter, &flag, SCAN_LIMIT) })
                .await;
            // A stopped scan is incomplete, and a newer one is on its way.
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let files = Arc::new(files);
            this.update(cx, |this, cx| {
                if this
                    .vault_scan
                    .as_ref()
                    .is_some_and(|running| Arc::ptr_eq(running, &cancel))
                {
                    this.vault_scan = None;
                }
                this.share_vault_files(files, cx);
            })
            .ok();
        })
        .detach();
    }
}

pub(super) enum QuickOpenEvent {
    Open(PathBuf),
    Dismissed,
}

pub(super) struct QuickOpen {
    root: PathBuf,
    field: Entity<SearchField>,
    /// The latest scan: files in the Vault, relative to its root with `/` between folders.
    /// `None` until the first scan finishes.
    candidates: Option<Arc<Vec<String>>>,
    /// The matches on screen. They hold indices into the scan they were ranked from, which
    /// may be older than `candidates`, so the two are kept together.
    ranked: Rc<Ranked>,
    selected: usize,
    scroll: UniformListScrollHandle,
    /// Matching runs in the background. Replacing the task drops the older one, so only the
    /// newest query's matches are shown. `None` once the matches are up to date.
    ranking: Option<Task<()>>,
    /// Enter was pressed before the matches for the current text were ready. The top match
    /// opens when they arrive, rather than a match for the text before the last keystroke.
    open_when_ranked: bool,
    _subscription: Subscription,
}

impl EventEmitter<QuickOpenEvent> for QuickOpen {}

#[derive(Default)]
struct Ranked {
    candidates: Arc<Vec<String>>,
    matches: Vec<Match>,
}

impl QuickOpen {
    pub(super) fn new(
        root: PathBuf,
        candidates: Option<Arc<Vec<String>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| SearchField::new("ファイル名やフォルダ名の一部を入力", window, cx));
        let subscription = cx.subscribe(&field, |this, _, event, cx| match event {
            // Typing or moving the selection after Enter means the user is not done yet.
            SearchFieldEvent::Changed => {
                this.open_when_ranked = false;
                this.rank(None, cx);
            }
            SearchFieldEvent::Submitted { .. } => this.submit(cx),
            SearchFieldEvent::Up => {
                this.open_when_ranked = false;
                this.select(this.selected.saturating_sub(1), cx);
            }
            SearchFieldEvent::Down => {
                this.open_when_ranked = false;
                this.select(this.selected + 1, cx);
            }
            // Focus moving elsewhere (another shortcut, a click in the editor) closes it too.
            SearchFieldEvent::Cancelled | SearchFieldEvent::Blurred => {
                cx.emit(QuickOpenEvent::Dismissed)
            }
            SearchFieldEvent::Tab { .. } => {}
        });
        field.update(cx, |field, cx| field.focus(window, cx));
        let mut this = Self {
            root,
            field,
            candidates,
            ranked: Rc::default(),
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            ranking: None,
            open_when_ranked: false,
            _subscription: subscription,
        };
        this.rank(None, cx);
        this
    }

    /// A newer scan of the Vault arrived. The selected file stays selected if it still
    /// matches, so Enter does not open something else the moment the list refreshes. While
    /// the text is being matched, the selection on screen belongs to older text, so the new
    /// matches start from the top instead.
    pub(super) fn set_candidates(&mut self, candidates: Arc<Vec<String>>, cx: &mut Context<Self>) {
        let keep = self
            .ranking
            .is_none()
            .then(|| self.selected_candidate().map(str::to_string))
            .flatten();
        self.candidates = Some(candidates);
        self.rank(keep, cx);
    }

    fn selected_candidate(&self) -> Option<&str> {
        let found = self.ranked.matches.get(self.selected)?;
        self.ranked.candidates.get(found.index).map(String::as_str)
    }

    pub(super) fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.field.read(cx).is_focused(window, cx)
    }

    fn rank(&mut self, keep: Option<String>, cx: &mut Context<Self>) {
        let Some(candidates) = self.candidates.clone() else {
            cx.notify();
            return;
        };
        let query = self.field.read(cx).text(cx);
        self.ranking = Some(cx.spawn(async move |this, cx| {
            let (ranked, selected) = cx
                .background_executor()
                .spawn(async move {
                    let matches = fuzzy::rank(&query, &candidates, MATCH_LIMIT);
                    let selected = keep
                        .and_then(|keep| {
                            matches
                                .iter()
                                .position(|found| candidates[found.index] == keep)
                        })
                        .unwrap_or(0);
                    (
                        Ranked {
                            candidates,
                            matches,
                        },
                        selected,
                    )
                })
                .await;
            this.update(cx, |this, cx| {
                this.ranked = Rc::new(ranked);
                this.selected = selected;
                this.ranking = None;
                this.scroll
                    .scroll_to_item(this.selected, ScrollStrategy::Nearest);
                if std::mem::take(&mut this.open_when_ranked) {
                    this.open_selected(cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        let count = self.ranked.matches.len();
        if count == 0 {
            return;
        }
        self.selected = index.min(count - 1);
        self.scroll
            .scroll_to_item(self.selected, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.ranking.is_none() && self.candidates.is_some() {
            self.open_selected(cx);
        } else if self.candidates.is_some() || !self.field.read(cx).text(cx).trim().is_empty() {
            // Wait for the matches of the text as typed. Before the first scan, Enter in an
            // empty field would open a file the user has not seen, so it does nothing then.
            self.open_when_ranked = true;
        }
    }

    fn open_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(relative) = self.selected_candidate() {
            let path = join_relative(&self.root, relative);
            cx.emit(QuickOpenEvent::Open(path));
        }
    }

    fn open_relative(&mut self, relative: &str, cx: &mut Context<Self>) {
        cx.emit(QuickOpenEvent::Open(join_relative(&self.root, relative)));
    }

    fn message(&self, cx: &App) -> Option<&'static str> {
        let candidates = match &self.candidates {
            None => return Some("Vaultのファイルを読み込んでいます…"),
            Some(candidates) => candidates,
        };
        if candidates.is_empty() {
            Some("Vaultには、開けるファイルがありません。")
        } else if self.ranked.matches.is_empty()
            // While matching, the old matches stay on screen, or nothing until the first
            // results; "no match" would only flash.
            && self.ranking.is_none()
            && !self.field.read(cx).text(cx).trim().is_empty()
        {
            Some("一致するファイルはありません。")
        } else {
            None
        }
    }
}

impl Render for QuickOpen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let message = self.message(cx);
        // In a short window the list ends as far above the bottom as the box starts below
        // the top, and scrolls instead of running off the window.
        let room = window.viewport_size().height
            - size::QUICK_OPEN_TOP * 2.
            - size::QUICK_OPEN_FIELD_HEIGHT
            - size::QUICK_OPEN_LIST_PADDING_Y * 2.;
        let fitting_rows = ((room / size::QUICK_OPEN_ROW_HEIGHT).floor() as usize).max(1);
        let visible_rows = size::QUICK_OPEN_VISIBLE_ROWS.min(fitting_rows);
        let rows = (message.is_none()).then(|| {
            let ranked = self.ranked.clone();
            let selected = self.selected;
            let this = cx.entity();
            let count = ranked.matches.len();
            let list = uniform_list("quick-open-matches", count, move |range, _, _| {
                range
                    .map(|index| {
                        let found = &ranked.matches[index];
                        match_row(
                            index,
                            &ranked.candidates[found.index],
                            &found.positions,
                            index == selected,
                            &this,
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .track_scroll(&self.scroll)
            .w_full()
            .h(size::QUICK_OPEN_ROW_HEIGHT * count.min(visible_rows) as f32);
            div()
                .relative()
                .child(list)
                .child(list_scrollbar(&self.scroll, true))
        });

        // The layer covers the window; a click outside the box closes it.
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_center()
            .items_start()
            .pt(size::QUICK_OPEN_TOP)
            .px(size::EDITOR_MIN_PADDING_X)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(QuickOpenEvent::Dismissed)),
            )
            .child(title_bar::scrim_below(color::quick_open_scrim()))
            .child(
                div()
                    .w(size::QUICK_OPEN_WIDTH)
                    .max_w_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    // The editor color, a step lighter than the window under the light scrim,
                    // so the box stands in front of it.
                    .bg(color::popup_bg())
                    .border_1()
                    .border_color(color::popup_border())
                    .rounded(size::DIALOG_RADIUS)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .h(size::QUICK_OPEN_FIELD_HEIGHT)
                            .px_3()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(text::DIALOG_MESSAGE)
                            .when(
                                message.is_some() || !self.ranked.matches.is_empty(),
                                |field| field.border_b_1().border_color(color::popup_border()),
                            )
                            .child(icon(SEARCH, size::ICON).text_color(color::text_muted()))
                            .child(div().flex_1().min_w_0().child(self.field.clone())),
                    )
                    .children(
                        rows.map(|rows| div().py(size::QUICK_OPEN_LIST_PADDING_Y).child(rows)),
                    )
                    .children(message.map(|message| {
                        div()
                            .h(size::QUICK_OPEN_ROW_HEIGHT)
                            .my(size::QUICK_OPEN_LIST_PADDING_Y)
                            .px_3()
                            .flex()
                            .items_center()
                            .text_color(color::text_muted())
                            .child(message)
                    })),
            )
            .child(title_bar::over_layer())
    }
}

/// Group name for a candidate row, so its folder path can react to the row's hover.
const ROW_GROUP: &str = "quick-open-row";

fn match_row(
    index: usize,
    candidate: &str,
    positions: &[usize],
    selected: bool,
    this: &Entity<QuickOpen>,
) -> AnyElement {
    let (folder, name, folder_marks, name_marks) = split_marks(candidate, positions);
    let mark = HighlightStyle {
        color: Some(color::matched_letters().into()),
        font_weight: Some(FontWeight::BOLD),
        ..HighlightStyle::default()
    };
    let this = this.clone();
    let relative = candidate.to_string();
    div()
        .id(index)
        .group(ROW_GROUP)
        .relative()
        .w_full()
        .h(size::QUICK_OPEN_ROW_HEIGHT)
        .px_3()
        .flex()
        .items_center()
        .gap_3()
        .whitespace_nowrap()
        .cursor_pointer()
        .map(|row| {
            if selected {
                row.bg(color::selected_bg()).child(row_accent())
            } else {
                row.hover(|row| row.bg(color::hover_bg()))
            }
        })
        // Open the file this row shows, even if a newer ranking has just replaced the list.
        .on_click(move |_, _, cx| this.update(cx, |this, cx| this.open_relative(&relative, cx)))
        .child(
            div()
                .flex_none()
                .min_w_0()
                // A file at the root has no folder, so its name may take the whole row.
                .map(|name| {
                    if folder.is_empty() {
                        name.max_w_full()
                    } else {
                        name.max_w_2_3()
                    }
                })
                .truncate()
                .text_color(color::text())
                .child(
                    StyledText::new(name.to_string())
                        .with_highlights(name_marks.into_iter().map(|range| (range, mark))),
                ),
        )
        .when(!folder.is_empty(), |row| {
            row.child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(text::UI_SMALL)
                    // The muted color falls below 4.5:1 on the hover and selection backgrounds,
                    // so the folder brightens with them. The text color is settled when the row
                    // is laid out, from the hover state GPUI keeps only for an element with an id.
                    .id("folder")
                    .text_color(if selected {
                        color::text_secondary()
                    } else {
                        color::text_muted()
                    })
                    .group_hover(ROW_GROUP, |folder| {
                        folder.text_color(color::text_secondary())
                    })
                    .child(
                        StyledText::new(folder.to_string())
                            .with_highlights(folder_marks.into_iter().map(|range| (range, mark))),
                    ),
            )
        })
        .into_any_element()
}

/// Splits a relative path into its folder (without the last `/`) and file name, and turns
/// the matched character positions into byte ranges within each part.
fn split_marks<'a>(
    candidate: &'a str,
    positions: &[usize],
) -> (&'a str, &'a str, Vec<Range<usize>>, Vec<Range<usize>>) {
    let name_start = candidate.rfind('/').map_or(0, |slash| slash + 1);
    let folder = &candidate[..name_start.saturating_sub(1)];
    let name = &candidate[name_start..];
    let (mut folder_marks, mut name_marks) = (Vec::new(), Vec::new());
    let mut positions = positions.iter().copied().peekable();
    for (char_index, (byte, ch)) in candidate.char_indices().enumerate() {
        while positions
            .next_if(|&position| position < char_index)
            .is_some()
        {}
        if positions.next_if_eq(&char_index).is_none() {
            continue;
        }
        let end = byte + ch.len_utf8();
        if byte >= name_start {
            name_marks.push(byte - name_start..end - name_start);
        } else if end <= folder.len() {
            folder_marks.push(byte..end);
        }
    }
    (folder, name, folder_marks, name_marks)
}

/// Turns a scanned path (`/` between folders) back into a path under the Vault root.
pub(super) fn join_relative(root: &Path, relative: &str) -> PathBuf {
    relative
        .split('/')
        .fold(root.to_path_buf(), |path, part| path.join(part))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_split_between_folder_and_name() {
        // "notes/日記.md": n=0 … s=4, /=5, 日=6, 記=7, .=8
        let (folder, name, folder_marks, name_marks) = split_marks("notes/日記.md", &[0, 5, 6, 8]);
        assert_eq!(folder, "notes");
        assert_eq!(name, "日記.md");
        // The `/` between them is not drawn, so its mark is dropped.
        assert_eq!(folder_marks, vec![0..1]);
        assert_eq!(name_marks, vec![0..3, 6..7]);
    }

    #[test]
    fn a_file_at_the_root_has_no_folder() {
        let (folder, name, folder_marks, name_marks) = split_marks("todo.md", &[0, 1]);
        assert_eq!((folder, name), ("", "todo.md"));
        assert!(folder_marks.is_empty());
        assert_eq!(name_marks, vec![0..1, 1..2]);
    }
}
