//! Ctrl+Shift+F in Vault mode: search the notes for a piece of text, and open a note at a
//! line that holds it. Every search reads the Vault again; nothing is indexed.

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FontWeight, HighlightStyle,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render, ScrollStrategy,
    StatefulInteractiveElement as _, Styled as _, StyledText, Subscription, Task,
    UniformListScrollHandle, Window, div, prelude::FluentBuilder, uniform_list,
};

use super::editor::{SearchField, SearchFieldEvent, list_scrollbar};
use super::files::path_key;
use super::quick_open::join_relative;
use super::status_bar::group_digits;
use super::title_bar;
use super::{Body, MemorWindow, SearchVault, icon, row_accent};
use crate::assets::icon::{FILE_MARKDOWN, FILE_TEXT, SEARCH};
use crate::markdown;
use crate::search::{self, LineMatch, Query};
use crate::session::SessionStore;
use crate::theme::{color, size, text};
use crate::workspace;

/// The list stops at this many lines: more are not worth scrolling through, and a longer
/// query narrows them.
const LINE_LIMIT: usize = 1000;
/// Typing pauses this long before a search starts, so each keystroke does not read the Vault.
const TYPING_PAUSE: Duration = Duration::from_millis(150);
/// Files one background job reads, and how many jobs run at once.
const CHUNK_FILES: usize = 32;
const PARALLEL_CHUNKS: usize = 4;

/// Where to put the caret in a file once it is open: a line, counted from 1, and the bytes
/// to select in it.
#[derive(Clone, Debug)]
pub(super) struct Spot {
    pub line: usize,
    pub columns: Range<usize>,
}

impl MemorWindow {
    /// Opens the Vault search, or closes it if it is open. Vault mode only.
    pub(super) fn search_vault(
        &mut self,
        _: &SearchVault,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.vault_root.clone() else {
            return;
        };
        if self.vault_search.is_some() {
            self.close_vault_search(window, cx);
            return;
        }
        // Text selected on one line is searched for, as Ctrl+F does; otherwise the last
        // search comes back.
        let query = (self.tabs.get(self.active).and_then(|tab| tab.editor()))
            .and_then(|editor| editor.read(cx).selection_for_search(cx))
            .unwrap_or_else(|| self.last_vault_query.clone());
        let unsaved = Arc::new(self.unsaved_sources(cx));
        let (files, store) = (self.vault_files.clone(), self.store.clone());
        let view =
            cx.new(|cx| VaultSearch::new(root.clone(), files, unsaved, store, &query, window, cx));
        let subscription =
            cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
                VaultSearchEvent::Open(path, spot) => {
                    let (path, spot) = (path.clone(), spot.clone());
                    this.close_vault_search(window, cx);
                    this.open_at(path, spot, window, cx);
                }
                VaultSearchEvent::Dismissed => this.close_vault_search(window, cx),
            });
        self.vault_search = Some((view, subscription));
        // As for Ctrl+P, the last list of files serves at once and a new one is read.
        self.scan_vault(root, cx);
        cx.notify();
    }

    fn close_vault_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((view, _)) = self.vault_search.take() else {
            return;
        };
        self.last_vault_query = view.read(cx).query(cx);
        // As for Ctrl+P: the editor gets the keys back unless something else has taken them.
        let moved_on = window.focused(cx).is_some() && !view.read(cx).has_focus(window, cx);
        if !moved_on {
            self.focus_active(window, cx);
        }
        cx.notify();
    }

    /// Where the search reads files open in tabs with unsaved changes, by [`path_key`], in
    /// place of the files: words just written are found where the user will see them.
    fn unsaved_sources(&self, cx: &App) -> HashMap<String, Unsaved> {
        self.tabs
            .iter()
            .filter_map(|tab| {
                let path = tab.path.as_deref()?;
                let source = match &tab.body {
                    Body::Ready { editor, .. } if tab.dirty => {
                        Unsaved::Text(editor.read(cx).text(cx))
                    }
                    Body::Unloaded {
                        from_buffer: true, ..
                    }
                    | Body::Loading {
                        from_buffer: true, ..
                    } => Unsaved::Buffer(tab.id.clone()),
                    _ => return None,
                };
                Some((path_key(path), source))
            })
            .collect()
    }

    /// Opens `path`, or selects its tab, and puts the caret on `spot` once its text is in.
    pub(super) fn open_at(
        &mut self,
        path: PathBuf,
        spot: Spot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_spot = Some((path_key(&path), spot));
        self.open_paths(vec![path], window, cx);
    }

    /// Puts the caret on the spot waiting for the active tab's file, once the tab has its
    /// text. Called whenever a tab is selected or finishes loading.
    pub(super) fn reveal_pending_spot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((key, _)) = &self.pending_spot else {
            return;
        };
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        // Another tab was chosen first, or this one has no text to show: the spot is not
        // for a later visit.
        let other = tab
            .path
            .as_deref()
            .is_none_or(|path| path_key(path) != *key);
        if other || matches!(tab.body, Body::Unreadable) {
            self.pending_spot = None;
            return;
        }
        // Still being read; `finish_load` comes back here.
        let Some(editor) = tab.editor().cloned() else {
            return;
        };
        let Some((_, spot)) = self.pending_spot.take() else {
            return;
        };
        self.leave_preview(window, cx);
        editor.update(cx, |editor, cx| {
            editor.select_in_line(spot.line, spot.columns, window, cx);
        });
    }
}

/// Where the search reads a file open in a tab with unsaved changes.
enum Unsaved {
    /// The tab's text.
    Text(String),
    /// The session's copy of the text of a tab restored but not shown yet in this run, by
    /// the tab's id.
    Buffer(String),
}

pub(super) enum VaultSearchEvent {
    Open(PathBuf, Spot),
    Dismissed,
}

pub(super) struct VaultSearch {
    root: PathBuf,
    field: Entity<SearchField>,
    /// The latest list of the Vault's files (see `QuickOpen`), `None` until the first one.
    files: Option<Arc<Vec<String>>>,
    unsaved: Arc<HashMap<String, Unsaved>>,
    store: Option<Arc<SessionStore>>,
    results: Rc<Results>,
    /// The row Enter opens: always a line, never a file's name.
    selected: Option<usize>,
    scroll: UniformListScrollHandle,
    /// The search under way, if any. Replacing it drops the older one, whose jobs stop at
    /// the next file through `cancel`.
    search: Option<Task<()>>,
    cancel: Arc<AtomicBool>,
    /// The results on screen are the previous search's: the one under way has not reported.
    stale: bool,
    /// Enter was pressed before any line was found; the first line found opens.
    open_when_found: bool,
    /// When the text was last typed, so a list of files arriving soon after waits out the
    /// rest of the pause.
    typed_at: Option<Instant>,
    _subscription: Subscription,
}

impl EventEmitter<VaultSearchEvent> for VaultSearch {}

impl Drop for VaultSearch {
    /// Closing the box stops the files being read for it.
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone, Default)]
struct Results {
    files: Vec<FileHits>,
    rows: Vec<Row>,
    lines: usize,
    /// More lines held the query than are listed.
    truncated: bool,
}

#[derive(Clone)]
struct FileHits {
    /// Relative to the Vault root, `/` between folders.
    relative: String,
    lines: Vec<LineMatch>,
}

/// A row of the list: a file's name, one of its lines (file, line within it), or the note
/// at the end that more lines were left out.
#[derive(Clone, Copy)]
enum Row {
    File(usize),
    Line(usize, usize),
    More,
}

impl VaultSearch {
    fn new(
        root: PathBuf,
        files: Option<Arc<Vec<String>>>,
        unsaved: Arc<HashMap<String, Unsaved>>,
        store: Option<Arc<SessionStore>>,
        query: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| SearchField::new("Vaultのファイルから探す語を入力", window, cx));
        field.update(cx, |field, cx| {
            field.set_text(query, window, cx);
            field.focus(window, cx);
        });
        let subscription = cx.subscribe(&field, |this, _, event, cx| match event {
            SearchFieldEvent::Changed => {
                this.open_when_found = false;
                this.typed_at = Some(Instant::now());
                this.restart(TYPING_PAUSE, cx);
            }
            SearchFieldEvent::Submitted { .. } => this.submit(cx),
            SearchFieldEvent::Up => this.step(false, cx),
            SearchFieldEvent::Down => this.step(true, cx),
            // As for Ctrl+P, focus moving elsewhere closes it too.
            SearchFieldEvent::Cancelled | SearchFieldEvent::Blurred => {
                cx.emit(VaultSearchEvent::Dismissed)
            }
            SearchFieldEvent::Tab { .. } => {}
        });
        let mut this = Self {
            root,
            field,
            files,
            unsaved,
            store,
            results: Rc::default(),
            selected: None,
            scroll: UniformListScrollHandle::new(),
            search: None,
            cancel: Arc::default(),
            stale: false,
            open_when_found: false,
            typed_at: None,
            _subscription: subscription,
        };
        this.restart(Duration::ZERO, cx);
        this
    }

    pub(super) fn query(&self, cx: &App) -> String {
        self.field.read(cx).text(cx)
    }

    pub(super) fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.field.read(cx).is_focused(window, cx)
    }

    /// A newer list of the Vault's files arrived. The search runs again only if the list
    /// changed, so the results do not start over for nothing.
    pub(super) fn set_files(&mut self, files: Arc<Vec<String>>, cx: &mut Context<Self>) {
        if self.files.as_deref() == Some(&*files) {
            return;
        }
        self.files = Some(files);
        let pause = (self.typed_at).map_or(Duration::ZERO, |typed| {
            TYPING_PAUSE.saturating_sub(typed.elapsed())
        });
        self.restart(pause, cx);
    }

    /// Searches for the text in the field after `delay`, in place of any search under way.
    /// The results on screen stay until the new search has read its first files.
    fn restart(&mut self, delay: Duration, cx: &mut Context<Self>) {
        self.cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        let (Some(query), Some(files)) = (Query::new(&self.query(cx)), self.files.clone()) else {
            self.search = None;
            self.stale = false;
            self.results = Rc::default();
            self.selected = None;
            cx.notify();
            return;
        };
        self.stale = true;
        let root = self.root.clone();
        let (unsaved, store) = (self.unsaved.clone(), self.store.clone());
        self.search = Some(cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            // In the tree's order, so the results read like the tree.
            let files = cx
                .background_spawn(async move {
                    let mut files = (*files).clone();
                    files.sort_by(|a, b| workspace::tree_order(a, b));
                    Arc::new(files)
                })
                .await;
            let chunks = files.len().div_ceil(CHUNK_FILES);
            let mut jobs = VecDeque::new();
            let mut next = 0;
            let mut first = true;
            loop {
                while jobs.len() < PARALLEL_CHUNKS && next < chunks {
                    let range = next * CHUNK_FILES..((next + 1) * CHUNK_FILES).min(files.len());
                    let (files, root, query) = (files.clone(), root.clone(), query.clone());
                    let (unsaved, store, cancel) = (unsaved.clone(), store.clone(), cancel.clone());
                    jobs.push_back(cx.background_spawn(async move {
                        let sources = Sources {
                            root: &root,
                            unsaved: &unsaved,
                            store: store.as_deref(),
                        };
                        search_files(&files[range], &sources, &query, &cancel)
                    }));
                    next += 1;
                }
                let Some(job) = jobs.pop_front() else {
                    break;
                };
                let hits = job.await;
                let more = this
                    .update(cx, |this, cx| this.add_hits(hits, first, cx))
                    .unwrap_or(false);
                first = false;
                if !more {
                    cancel.store(true, Ordering::Relaxed);
                    break;
                }
            }
            this.update(cx, |this, cx| this.finish(first, cx)).ok();
        }));
        cx.notify();
    }

    /// Adds what a job found, after the results of the jobs before it. The first job of a
    /// search replaces the results on screen. Returns whether to go on.
    fn add_hits(&mut self, hits: Vec<FileHits>, first: bool, cx: &mut Context<Self>) -> bool {
        if first {
            self.stale = false;
            self.results = Rc::default();
            self.selected = None;
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        let results = Rc::make_mut(&mut self.results);
        for mut file in hits {
            let room = LINE_LIMIT - results.lines;
            if file.lines.len() > room {
                file.lines.truncate(room);
                results.truncated = true;
            }
            if file.lines.is_empty() {
                break;
            }
            let index = results.files.len();
            results.rows.push(Row::File(index));
            results
                .rows
                .extend((0..file.lines.len()).map(|line| Row::Line(index, line)));
            results.lines += file.lines.len();
            results.files.push(file);
        }
        // The search stops here, so the note goes last once.
        if results.truncated {
            results.rows.push(Row::More);
        }
        let more = !results.truncated;
        if self.selected.is_none() {
            self.selected = self.results.rows.iter().position(Row::is_line);
            if self.selected.is_some() && std::mem::take(&mut self.open_when_found) {
                self.open_selected(cx);
            }
        }
        cx.notify();
        more
    }

    /// The search has ended. `empty` when no job reported, as when the Vault has no files.
    fn finish(&mut self, empty: bool, cx: &mut Context<Self>) {
        if empty {
            self.results = Rc::default();
            self.selected = None;
        }
        self.stale = false;
        self.open_when_found = false;
        self.search = None;
        cx.notify();
    }

    /// Moves the selection to the next or previous line, past the names of files.
    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.open_when_found = false;
        let rows = &self.results.rows;
        let Some(current) = self.selected else {
            return;
        };
        let next = if forward {
            (current + 1..rows.len()).find(|&row| rows[row].is_line())
        } else {
            (0..current).rev().find(|&row| rows[row].is_line())
        };
        if let Some(next) = next {
            self.selected = Some(next);
            // Going up to the first line of a file shows the file's name as well.
            let shown = if !forward && next > 0 && !rows[next - 1].is_line() {
                next - 1
            } else {
                next
            };
            self.scroll.scroll_to_item(shown, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        // Before the first list of files, the search starts once it arrives.
        let waiting = self.files.is_none() && Query::new(&self.query(cx)).is_some();
        if self.selected.is_some() && !self.stale {
            self.open_selected(cx);
        } else if self.search.is_some() || waiting {
            // The selection on screen belongs to older text, or nothing is found yet: the
            // first line found for the text as typed opens instead.
            self.open_when_found = true;
        }
    }

    fn open_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(Row::Line(file, line)) = self.selected.map(|row| self.results.rows[row]) {
            let results = self.results.clone();
            self.open_line(&results, file, line, cx);
        }
    }

    /// Opens a line of `results`: those on screen when it was chosen, which a click keeps
    /// even if newer ones have come in since the list was drawn.
    fn open_line(&mut self, results: &Results, file: usize, line: usize, cx: &mut Context<Self>) {
        let Some(hits) = results.files.get(file) else {
            return;
        };
        let Some(found) = hits.lines.get(line) else {
            return;
        };
        let spot = Spot {
            line: found.line,
            columns: found.columns.clone(),
        };
        cx.emit(VaultSearchEvent::Open(
            join_relative(&self.root, &hits.relative),
            spot,
        ));
    }

    fn message(&self, cx: &App) -> Option<&'static str> {
        let files = match &self.files {
            None => return Some("Vaultのファイルを読み込んでいます…"),
            Some(files) => files,
        };
        if Query::new(&self.query(cx)).is_none() {
            None
        } else if files.is_empty() {
            Some("Vaultには、検索できるファイルがありません。")
        } else if self.search.is_none() && self.results.rows.is_empty() {
            Some("一致する行はありません。")
        } else {
            None
        }
    }

    /// The count beside the field, or that the search is still reading.
    fn status(&self, cx: &App) -> Option<String> {
        if Query::new(&self.query(cx)).is_none() || self.files.is_none() {
            return None;
        }
        let results = &self.results;
        // The count on screen may be the previous search's.
        if self.search.is_some() && (self.stale || !results.truncated) {
            return Some("検索中…".to_string());
        }
        if results.rows.is_empty() {
            return None;
        }
        // Counts are grouped by thousands, as the status bar shows them.
        Some(if results.truncated {
            format!("{}行以上", group_digits(LINE_LIMIT))
        } else {
            format!(
                "{}ファイル・{}行",
                group_digits(results.files.len()),
                group_digits(results.lines)
            )
        })
    }
}

impl Row {
    fn is_line(&self) -> bool {
        matches!(self, Row::Line(..))
    }
}

/// Where a search job reads the files it is given.
struct Sources<'a> {
    root: &'a Path,
    unsaved: &'a HashMap<String, Unsaved>,
    store: Option<&'a SessionStore>,
}

impl Sources<'_> {
    /// The text of a file as the user would see it: a tab's unsaved text when it has some.
    /// `None` for a file that is not text, or that cannot be read.
    fn read(&self, path: &Path) -> Option<Cow<'_, str>> {
        match self.unsaved.get(&path_key(path)) {
            Some(Unsaved::Text(text)) => Some(Cow::Borrowed(text.as_str())),
            Some(Unsaved::Buffer(id)) => self.store?.read_buffer(id).ok().map(Cow::Owned),
            None => search::read_text(path).map(Cow::Owned),
        }
        // Unsaved text is held to the limit for files.
        .filter(|text| text.len() as u64 <= search::MAX_FILE_BYTES)
    }
}

/// Searches `files` in order, stopping early once more lines are found than the list
/// shows or the search is called off.
fn search_files(
    files: &[String],
    sources: &Sources,
    query: &Query,
    cancel: &AtomicBool,
) -> Vec<FileHits> {
    let mut found = Vec::new();
    let mut lines = 0;
    for relative in files {
        if cancel.load(Ordering::Relaxed) || lines > LINE_LIMIT {
            break;
        }
        let Some(text) = sources.read(&join_relative(sources.root, relative)) else {
            continue;
        };
        // One more than the list shows tells that there are more.
        let hits = search::find_lines(&text, query, LINE_LIMIT + 1 - lines);
        if !hits.is_empty() {
            lines += hits.len();
            found.push(FileHits {
                relative: relative.clone(),
                lines: hits,
            });
        }
    }
    found
}

impl Render for VaultSearch {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let message = self.message(cx);
        let status = self.status(cx);
        let room = window.viewport_size().height
            - size::QUICK_OPEN_TOP * 2.
            - size::QUICK_OPEN_FIELD_HEIGHT
            - size::QUICK_OPEN_LIST_PADDING_Y * 2.;
        let fitting_rows = ((room / size::QUICK_OPEN_ROW_HEIGHT).floor() as usize).max(1);
        let visible_rows = size::VAULT_SEARCH_VISIBLE_ROWS.min(fitting_rows);
        let count = self.results.rows.len();
        let rows = (message.is_none() && count > 0).then(|| {
            let results = self.results.clone();
            let selected = self.selected;
            let this = cx.entity();
            let list = uniform_list("vault-search-rows", count, move |range, _, _| {
                range
                    .map(|index| match results.rows[index] {
                        Row::File(file) => file_row(index, file, &results, &this),
                        Row::Line(file, line) => {
                            line_row(index, file, line, &results, selected == Some(index), &this)
                        }
                        Row::More => more_row(),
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

        // As for Ctrl+P, the layer covers the window and a click outside the box closes it.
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
                cx.listener(|_, _, _, cx| cx.emit(VaultSearchEvent::Dismissed)),
            )
            .child(title_bar::scrim_below(color::quick_open_scrim()))
            .child(
                div()
                    .w(size::VAULT_SEARCH_WIDTH)
                    .max_w_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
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
                            .when(message.is_some() || rows.is_some(), |field| {
                                field.border_b_1().border_color(color::popup_border())
                            })
                            .child(icon(SEARCH, size::ICON).text_color(color::text_muted()))
                            .child(div().flex_1().min_w_0().child(self.field.clone()))
                            .children(status.map(|status| {
                                div()
                                    .flex_none()
                                    .text_size(text::UI_SMALL)
                                    .text_color(color::text_muted())
                                    .child(status)
                            })),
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

/// Group name for a line row, so its line number can react to the row's hover.
const ROW_GROUP: &str = "vault-search-row";

/// A file's name above its lines, with its folder; clicking it opens its first line.
fn file_row(
    index: usize,
    file: usize,
    results: &Rc<Results>,
    this: &Entity<VaultSearch>,
) -> AnyElement {
    let relative = results.files[file].relative.as_str();
    let name_start = relative.rfind('/').map_or(0, |slash| slash + 1);
    let (folder, name) = (
        &relative[..name_start.saturating_sub(1)],
        &relative[name_start..],
    );
    let (kind, kind_color) = if markdown::is_markdown(Path::new(name)) {
        (FILE_MARKDOWN, color::markdown_icon())
    } else {
        (FILE_TEXT, color::text_icon())
    };
    let (this, results) = (this.clone(), results.clone());
    div()
        .id(index)
        .group(ROW_GROUP)
        .w_full()
        .h(size::QUICK_OPEN_ROW_HEIGHT)
        .px_3()
        .flex()
        .items_center()
        .gap_2()
        .whitespace_nowrap()
        .cursor_pointer()
        // A line above each file after the first keeps the files' lines apart.
        .when(file > 0, |row| {
            row.border_t_1().border_color(color::popup_border())
        })
        .hover(|row| row.bg(color::hover_bg()))
        .on_click(move |_, _, cx| this.update(cx, |this, cx| this.open_line(&results, file, 0, cx)))
        .child(icon(kind, size::ICON).text_color(kind_color))
        .child(
            div()
                .flex_none()
                .min_w_0()
                .map(|name| {
                    if folder.is_empty() {
                        name.max_w_full()
                    } else {
                        name.max_w_2_3()
                    }
                })
                .truncate()
                // A heading for the lines below, no brighter than they are.
                .text_color(color::text_secondary())
                .child(name.to_string()),
        )
        .when(!folder.is_empty(), |row| {
            row.child(
                div()
                    .id("folder")
                    .min_w_0()
                    .truncate()
                    .text_size(text::UI_SMALL)
                    .text_color(color::text_muted())
                    // As in the Ctrl+P list, so it stays readable on the hover background.
                    .group_hover(ROW_GROUP, |folder| {
                        folder.text_color(color::text_secondary())
                    })
                    .child(folder.to_string()),
            )
        })
        .into_any_element()
}

/// The last row when the list stops at [`LINE_LIMIT`] lines: more lines hold the query, and
/// a longer query finds them. It speaks for the whole list, not for the file above it, so a
/// line sets it apart as between files and it starts where the file names do.
fn more_row() -> AnyElement {
    div()
        .w_full()
        .h(size::QUICK_OPEN_ROW_HEIGHT)
        .px_3()
        .flex()
        .items_center()
        .whitespace_nowrap()
        .border_t_1()
        .border_color(color::popup_border())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(color::text_muted())
                .child("これより後の行は表示していません。検索語を長くすると結果を絞り込めます。"),
        )
        .into_any_element()
}

/// One line of a file: its number, then the line with the matches drawn brighter.
fn line_row(
    index: usize,
    file: usize,
    line: usize,
    results: &Rc<Results>,
    selected: bool,
    this: &Entity<VaultSearch>,
) -> AnyElement {
    let found = &results.files[file].lines[line];
    let mark = HighlightStyle {
        color: Some(color::matched_letters().into()),
        font_weight: Some(FontWeight::BOLD),
        ..HighlightStyle::default()
    };
    let (this, chosen) = (this.clone(), results.clone());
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
        .on_click(move |_, _, cx| {
            this.update(cx, |this, cx| this.open_line(&chosen, file, line, cx))
        })
        .child(
            div()
                .flex_none()
                // A number too long for the column widens its own row only.
                .min_w(size::VAULT_SEARCH_LINE_NUMBER_WIDTH)
                .text_right()
                .text_size(text::UI_SMALL)
                // As in the Ctrl+P list, the muted color brightens on the row backgrounds; the
                // id lets GPUI keep the hover state the color is laid out from.
                .id("line-number")
                .text_color(if selected {
                    color::text_secondary()
                } else {
                    color::text_muted()
                })
                .group_hover(ROW_GROUP, |number| {
                    number.text_color(color::text_secondary())
                })
                .child(group_digits(found.line)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(color::text_found())
                .child(
                    StyledText::new(found.snippet.clone())
                        .with_highlights(found.marks.iter().map(|range| (range.clone(), mark))),
                ),
        )
        .into_any_element()
}
