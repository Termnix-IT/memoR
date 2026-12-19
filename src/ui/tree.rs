//! The sidebar's folder tree. Vault mode shows the Vault root; Notepad mode shows the folder
//! of the active file. A folder is read in the background when it is shown or opened, so
//! the tree never walks the whole Vault (see DESIGN.md §4).
//!
//! The tree also works from the keyboard: Ctrl+Shift+E moves the focus into it, the arrow
//! keys move the selected row and open or close folders, Enter opens the selected file, and
//! Escape goes back to the text.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton,
    ParentElement as _, ScrollStrategy, StatefulInteractiveElement as _, Styled as _,
    UniformListScrollHandle, Window, div, prelude::FluentBuilder, uniform_list,
};

use super::editor::list_scrollbar;
use super::files::path_key;
use super::{FocusTree, MemorWindow, icon};
use crate::assets::icon::{
    CHEVRON_DOWN, CHEVRON_RIGHT, FILE_MARKDOWN, FILE_TEXT, FOLDER, FOLDER_OPEN,
};
use crate::markdown::is_markdown;
use crate::theme::{color, size, text};
use crate::workspace::{self, EntryKind, TreeEntry};

pub(super) struct Tree {
    /// The folder at the top. `.gitignore` files apply from here down.
    root: PathBuf,
    expanded: HashSet<String>,
    folders: HashMap<String, Folder>,
    /// The rows as last drawn. The window redraws on every keystroke, so they are built
    /// again only after a folder is read, opened or closed.
    rows: Option<Rc<Vec<Row>>>,
    scroll: UniformListScrollHandle,
    /// The item the keys act on, kept by path so it stays put when rows above it come or go.
    /// `None` until the tree is first used.
    selected: Option<PathBuf>,
    /// Ctrl+Shift+E asked to scroll the row the keys act on into view. Opening the sidebar
    /// reads its folders again, and the rows above that row can change, so this waits until
    /// every read has ended.
    reveal: bool,
}

#[derive(Default)]
struct Folder {
    listing: Listing,
    /// The read in flight, if any. Only its result is kept, so a slow older read cannot
    /// replace a newer one.
    reading: Option<u64>,
}

#[derive(Default)]
enum Listing {
    #[default]
    NotRead,
    Read(Vec<TreeEntry>),
    Failed,
}

/// One line of the tree as drawn.
#[derive(Clone)]
enum Row {
    Entry {
        depth: usize,
        entry: TreeEntry,
        /// The entry's [`path_key`], made once per build of the rows.
        key: String,
        expanded: bool,
    },
    /// An open folder that could not be read.
    Failed { depth: usize },
}

impl Tree {
    fn new(root: PathBuf) -> Self {
        Self {
            root,
            expanded: HashSet::new(),
            folders: HashMap::new(),
            rows: None,
            scroll: UniformListScrollHandle::new(),
            selected: None,
            reveal: false,
        }
    }

    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    fn rows(&mut self) -> Rc<Vec<Row>> {
        if self.rows.is_none() {
            let mut rows = Vec::new();
            self.push_rows(&path_key(&self.root), 0, &mut rows);
            self.rows = Some(Rc::new(rows));
        }
        self.rows.clone().unwrap_or_default()
    }

    fn push_rows(&self, key: &str, depth: usize, rows: &mut Vec<Row>) {
        let Some(folder) = self.folders.get(key) else {
            return;
        };
        match &folder.listing {
            Listing::NotRead => {}
            Listing::Failed => rows.push(Row::Failed { depth }),
            Listing::Read(entries) => {
                for entry in entries {
                    let key = path_key(&entry.path);
                    let expanded = entry.kind == EntryKind::Dir && self.expanded.contains(&key);
                    if expanded {
                        rows.push(Row::Entry {
                            depth,
                            entry: entry.clone(),
                            key: key.clone(),
                            expanded,
                        });
                        self.push_rows(&key, depth + 1, rows);
                    } else {
                        rows.push(Row::Entry {
                            depth,
                            entry: entry.clone(),
                            key,
                            expanded,
                        });
                    }
                }
            }
        }
    }

    /// The row the keys act on. It follows the selected item; when a folder above the item
    /// was closed or the item is gone, the nearest folder above it that is still shown takes
    /// over. With neither, it starts on the open file's row (`active`, a [`path_key`]), or
    /// else on the first row.
    fn cursor(&mut self, rows: &[Row], active: Option<&str>) -> Option<usize> {
        let index = self
            .selected
            .as_deref()
            .and_then(|path| self.shown_ancestor(rows, path))
            .or_else(|| active.and_then(|key| find_row(rows, key)))
            .or_else(|| rows.iter().position(Row::is_entry))?;
        self.selected = rows[index].path().map(Path::to_path_buf);
        Some(index)
    }

    /// The row of `path`, or else of the nearest folder above it that has a row.
    fn shown_ancestor(&self, rows: &[Row], path: &Path) -> Option<usize> {
        let root = path_key(&self.root);
        path.ancestors()
            .map(path_key)
            .take_while(|key| *key != root)
            .find_map(|key| find_row(rows, &key))
    }

    /// How many rows Page Up and Page Down move: a screenful less one, so the row the
    /// selection left stays in view. The list's padding (a row's height below the last row)
    /// holds no rows. GPUI rounds each length to whole device pixels, so at 125% a row takes
    /// 25.6px, not 26px.
    fn page_rows(&self, window: &Window) -> usize {
        let row = window.pixel_snap(size::TREE_ROW_HEIGHT);
        let height = self.scroll.0.borrow().base_handle.bounds().size.height
            - window.pixel_snap(size::TREE_PADDING_TOP)
            - row;
        let shown = (height / row).floor() as usize;
        shown.saturating_sub(1).max(1)
    }

    /// Whether a folder on screen is being read, whose rows may still move the others. A
    /// read in a closed folder moves nothing.
    fn reading(&self) -> bool {
        self.shown_folders().iter().any(|path| {
            (self.folders.get(&path_key(path))).is_some_and(|folder| folder.reading.is_some())
        })
    }

    /// Folders whose contents are on screen: the root and every open folder.
    fn shown_folders(&self) -> Vec<PathBuf> {
        let mut folders = vec![self.root.clone()];
        let mut index = 0;
        while index < folders.len() {
            if let Some(Folder {
                listing: Listing::Read(entries),
                ..
            }) = self.folders.get(&path_key(&folders[index]))
            {
                folders.extend(
                    entries
                        .iter()
                        .filter(|entry| entry.kind == EntryKind::Dir)
                        .filter(|entry| self.expanded.contains(&path_key(&entry.path)))
                        .map(|entry| entry.path.clone()),
                );
            }
            index += 1;
        }
        folders
    }
}

impl Row {
    fn is_entry(&self) -> bool {
        matches!(self, Row::Entry { .. })
    }

    fn path(&self) -> Option<&Path> {
        match self {
            Row::Entry { entry, .. } => Some(&entry.path),
            Row::Failed { .. } => None,
        }
    }
}

fn find_row(rows: &[Row], key: &str) -> Option<usize> {
    rows.iter()
        .position(|row| matches!(row, Row::Entry { key: k, .. } if k == key))
}

/// The nearest row after `from` (or before it, if not `forward`) that is an item; a notice
/// that a folder could not be read is skipped.
fn next_entry(rows: &[Row], from: usize, forward: bool) -> Option<usize> {
    if forward {
        (from + 1..rows.len()).find(|&index| rows[index].is_entry())
    } else {
        (0..from).rev().find(|&index| rows[index].is_entry())
    }
}

/// The row `rows_per_page` rows from `from`, kept within the rows. A notice that a folder
/// could not be read gives way to the nearest item, back towards `from` first.
fn row_after_page(rows: &[Row], from: usize, rows_per_page: usize, forward: bool) -> usize {
    let last = rows.len().saturating_sub(1);
    let target = if forward {
        (from + rows_per_page).min(last)
    } else {
        from.saturating_sub(rows_per_page)
    };
    if rows.get(target).is_some_and(Row::is_entry) {
        target
    } else {
        next_entry(rows, target, !forward)
            .or_else(|| next_entry(rows, target, forward))
            .unwrap_or(from)
    }
}

/// The folder that holds the item at `index`: the nearest row above it one level up.
fn parent_row(rows: &[Row], index: usize) -> Option<usize> {
    let Row::Entry { depth, .. } = rows.get(index)? else {
        return None;
    };
    let parent = depth.checked_sub(1)?;
    (0..index)
        .rev()
        .find(|&row| matches!(rows[row], Row::Entry { depth, .. } if depth == parent))
}

/// The first item in the open folder at `index`, once its contents are read.
fn first_child_row(rows: &[Row], index: usize) -> Option<usize> {
    let Row::Entry { depth, .. } = rows.get(index)? else {
        return None;
    };
    match rows.get(index + 1)? {
        Row::Entry { depth: child, .. } if *child == depth + 1 => Some(index + 1),
        _ => None,
    }
}

/// What a key pressed in the tree does.
#[derive(Debug, PartialEq)]
enum TreeKey {
    Select(usize),
    Toggle(PathBuf),
    Open(PathBuf),
}

/// The effect of `key` with the row at `current` selected, or `None` for a key the tree
/// does not use.
fn tree_key(rows: &[Row], current: usize, key: &str, rows_per_page: usize) -> Option<TreeKey> {
    let Row::Entry {
        entry, expanded, ..
    } = rows.get(current)?
    else {
        return None;
    };
    let folder = entry.kind == EntryKind::Dir;
    let select = |index: Option<usize>| TreeKey::Select(index.unwrap_or(current));
    Some(match key {
        "up" => select(next_entry(rows, current, false)),
        "down" => select(next_entry(rows, current, true)),
        "home" => select(rows.iter().position(Row::is_entry)),
        "end" => select(rows.iter().rposition(Row::is_entry)),
        "pageup" => TreeKey::Select(row_after_page(rows, current, rows_per_page, false)),
        "pagedown" => TreeKey::Select(row_after_page(rows, current, rows_per_page, true)),
        // Left closes an open folder, and otherwise goes up to the folder that holds the item;
        // right opens a closed folder, and otherwise goes down into it.
        "left" if folder && *expanded => TreeKey::Toggle(entry.path.clone()),
        "left" => select(parent_row(rows, current)),
        "right" if folder && !*expanded => TreeKey::Toggle(entry.path.clone()),
        "right" => select(first_child_row(rows, current)),
        "enter" if folder => TreeKey::Toggle(entry.path.clone()),
        "enter" => TreeKey::Open(entry.path.clone()),
        _ => return None,
    })
}

impl MemorWindow {
    /// The active file's [`path_key`], for its row in the tree.
    fn active_key(&self) -> Option<String> {
        let path = self.tabs.get(self.active)?.path.as_deref()?;
        Some(path_key(path))
    }

    /// Ctrl+Shift+E: moves the focus into the tree, opening the sidebar if it is closed, and
    /// back to the text when the tree already has it.
    pub(super) fn focus_tree(
        &mut self,
        _: &FocusTree,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tree_focus.is_focused(window) {
            self.focus_active(window, cx);
            self.close_sidebar_overlay(window, cx);
            return;
        }
        if !self.sidebar_shown(window) {
            self.set_sidebar_open(true, window, cx);
        }
        self.tree_focus.focus(window, cx);
        if let Some(tree) = &mut self.tree {
            tree.reveal = true;
        }
        cx.notify();
    }

    /// The keys pressed while the tree has the focus.
    pub(super) fn on_tree_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keystroke = &event.keystroke;
        if keystroke.modifiers.modified() {
            return;
        }
        if keystroke.key == "escape" {
            cx.stop_propagation();
            self.focus_active(window, cx);
            self.close_sidebar_overlay(window, cx);
            return;
        }
        let active = self.active_key();
        let Some(tree) = &mut self.tree else {
            return;
        };
        let rows = tree.rows();
        let Some(current) = tree.cursor(&rows, active.as_deref()) else {
            return;
        };
        let page = tree.page_rows(window);
        let Some(effect) = tree_key(&rows, current, &keystroke.key, page) else {
            return;
        };
        cx.stop_propagation();
        match effect {
            TreeKey::Select(index) => {
                tree.selected = rows[index].path().map(Path::to_path_buf);
                tree.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
                cx.notify();
            }
            TreeKey::Toggle(path) => self.toggle_folder(path, cx),
            TreeKey::Open(path) => {
                self.open_paths(vec![path], window, cx);
                self.close_sidebar_overlay(window, cx);
            }
        }
    }

    /// A press on a row selects it.
    fn select_tree_row(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if let Some(tree) = &mut self.tree {
            tree.selected = Some(path);
            cx.notify();
        }
    }

    /// The folder the tree should show now, if any.
    fn tree_root(&self) -> Option<PathBuf> {
        if let Some(root) = &self.vault_root {
            return Some(root.clone());
        }
        let path = self.tabs.get(self.active)?.path.as_deref()?;
        path.parent().map(Path::to_path_buf)
    }

    /// Points the tree at the right folder and reads what it shows again. Called when the
    /// sidebar opens and when another file becomes active; does nothing while it is closed.
    pub(super) fn sync_tree(&mut self, cx: &mut Context<Self>) {
        if !self.sidebar_open {
            return;
        }
        // An untitled tab has no folder, so the last folder stays in view, read again when
        // the sidebar has just opened.
        let Some(root) = (self.tree_root()).or_else(|| Some(self.tree.as_ref()?.root.clone()))
        else {
            return;
        };
        match &self.tree {
            Some(tree) if path_key(&tree.root) == path_key(&root) => {
                // Same folder: refresh only when the sidebar has just opened.
                if !self.tree_stale {
                    return;
                }
            }
            _ => self.tree = Some(Tree::new(root)),
        }
        self.tree_stale = false;
        let folders = self
            .tree
            .as_ref()
            .map(Tree::shown_folders)
            .unwrap_or_default();
        for folder in folders {
            self.read_folder(folder, cx);
        }
    }

    /// A saved file may be new to its folder, so read the folder again if it is on screen.
    /// While the sidebar is closed, opening it reads the folders again anyway.
    pub(super) fn refresh_tree_folder_of(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(parent) = path.parent().filter(|_| self.sidebar_open) else {
            return;
        };
        let shown = self.tree.as_ref().is_some_and(|tree| {
            let key = path_key(parent);
            tree.shown_folders()
                .iter()
                .any(|folder| path_key(folder) == key)
        });
        if shown {
            self.read_folder(parent.to_path_buf(), cx);
        }
    }

    fn read_folder(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        let Some(tree) = &mut self.tree else {
            return;
        };
        self.tree_reads += 1;
        let read = self.tree_reads;
        let key = path_key(&dir);
        tree.folders.entry(key.clone()).or_default().reading = Some(read);
        let root = tree.root.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { workspace::list_dir(&root, &dir) })
                .await;
            this.update(cx, |this, cx| {
                let Some(folder) = this
                    .tree
                    .as_mut()
                    .and_then(|tree| tree.folders.get_mut(&key))
                    .filter(|folder| folder.reading == Some(read))
                else {
                    return;
                };
                folder.reading = None;
                folder.listing = match result {
                    Ok(entries) => Listing::Read(entries),
                    Err(_) => Listing::Failed,
                };
                if let Some(tree) = &mut this.tree {
                    tree.rows = None;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn toggle_folder(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(tree) = &mut self.tree else {
            return;
        };
        let key = path_key(&path);
        tree.rows = None;
        if !tree.expanded.remove(&key) {
            tree.expanded.insert(key);
            // Read it each time it opens, so files added since then show up.
            self.read_folder(path, cx);
        }
        cx.notify();
    }

    /// The tree for the sidebar, or a message when there is nothing to list. Messages come
    /// in phrases, so Japanese wraps between them rather than mid-word.
    pub(super) fn tree_element(
        &mut self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Result<AnyElement, &'static [&'static str]> {
        let active = self.active_key();
        // The selected row is outlined only while the keys go to the tree.
        let focused = self.tree_focus.is_focused(window) && window.is_window_active();
        let Some(tree) = &mut self.tree else {
            return Err(if self.vault_root.is_some() {
                &[]
            } else {
                &[
                    "ファイルを保存すると、",
                    "保存先のフォルダが",
                    "ここに表示されます。",
                ]
            });
        };
        match tree.folders.get(&path_key(&tree.root)).map(|f| &f.listing) {
            // The first read is quick, so a loading message would only flash.
            None | Some(Listing::NotRead) => return Err(&[]),
            Some(Listing::Failed) => return Err(&["このフォルダを", "読み込めませんでした。"]),
            Some(Listing::Read(entries)) if entries.is_empty() => {
                return Err(&[
                    "このフォルダには、",
                    "表示できるファイルや",
                    "フォルダがありません。",
                ]);
            }
            Some(Listing::Read(_)) => {}
        }
        let rows = tree.rows();
        let cursor = if focused {
            tree.cursor(&rows, active.as_deref())
        } else {
            None
        };
        if let Some(index) = cursor
            && tree.reveal
            && !tree.reading()
        {
            tree.reveal = false;
            tree.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        }
        let this = cx.entity();
        let list = uniform_list("file-tree", rows.len(), move |range, _, _| {
            range
                .map(|index| {
                    let row = &rows[index];
                    tree_row(index, row, active.as_deref(), cursor == Some(index), &this)
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(&tree.scroll)
        .size_full()
        .pt(size::TREE_PADDING_TOP)
        .pb(size::TREE_ROW_HEIGHT);
        Ok(div()
            .relative()
            .size_full()
            .child(list)
            .child(list_scrollbar(&tree.scroll, false))
            .into_any_element())
    }
}

fn tree_row(
    index: usize,
    row: &Row,
    active: Option<&str>,
    is_cursor: bool,
    this: &gpui::Entity<MemorWindow>,
) -> AnyElement {
    let base = |depth: usize| {
        div()
            .id(index)
            .h(size::TREE_ROW_HEIGHT)
            .w_full()
            .flex()
            .items_center()
            .pl(size::TREE_PADDING_X + size::TREE_INDENT * depth as f32)
            .pr(size::TREE_PADDING_X)
            .whitespace_nowrap()
    };
    match row {
        Row::Failed { depth } => base(depth + 1)
            .text_size(text::UI_SMALL)
            .text_color(color::text_muted())
            .child("読み込めませんでした")
            .into_any_element(),
        Row::Entry {
            depth,
            entry,
            key,
            expanded,
        } => {
            let is_active = entry.kind == EntryKind::File && Some(key.as_str()) == active;
            let (chevron, kind_icon) = match (entry.kind, expanded) {
                (EntryKind::Dir, true) => (Some(CHEVRON_DOWN), FOLDER_OPEN),
                (EntryKind::Dir, false) => (Some(CHEVRON_RIGHT), FOLDER),
                (EntryKind::File, _) if is_markdown(&entry.path) => (None, FILE_MARKDOWN),
                (EntryKind::File, _) => (None, FILE_TEXT),
            };
            let path = entry.path.clone();
            let pressed = entry.path.clone();
            let kind = entry.kind;
            let this = this.clone();
            let pressed_in = this.clone();
            base(*depth)
                .relative()
                .cursor_pointer()
                .map(|row| {
                    if is_active {
                        row.bg(color::selected_bg()).text_color(color::text())
                    } else {
                        // Hover only tints the row; the open file alone gets bright text,
                        // so the two stay apart while the pointer moves over the tree.
                        row.text_color(color::text_secondary())
                            .hover(|row| row.bg(color::hover_bg()))
                    }
                })
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    // A file opens and the keys go to its text, so the tree does not take the
                    // focus on the way; a folder only opens or closes, and the tree takes it.
                    if kind == EntryKind::File {
                        window.prevent_default();
                    }
                    let path = pressed.clone();
                    pressed_in.update(cx, |this, cx| this.select_tree_row(path, cx));
                })
                .on_click(move |_, window: &mut Window, cx: &mut App| {
                    let path = path.clone();
                    this.update(cx, |this, cx| match kind {
                        EntryKind::Dir => this.toggle_folder(path, cx),
                        EntryKind::File => {
                            this.open_paths(vec![path], window, cx);
                            this.close_sidebar_overlay(window, cx);
                        }
                    });
                })
                // Files keep the chevron's space empty, so all icons in a folder line up.
                .child(div().flex_none().size(size::ICON).children(
                    chevron.map(|path| icon(path, size::ICON).text_color(color::text_muted())),
                ))
                .child(icon(kind_icon, size::ICON).text_color(color::text_muted()))
                .child(
                    div()
                        .min_w_0()
                        .ml(size::TREE_ICON_GAP)
                        .truncate()
                        .child(entry.name.clone()),
                )
                // Over the row rather than its border, so the name does not shift.
                .when(is_cursor, |row| {
                    row.child(
                        div()
                            .absolute()
                            .top(size::TREE_OUTLINE_INSET_Y)
                            .bottom(size::TREE_OUTLINE_INSET_Y)
                            .left(size::TREE_OUTLINE_INSET_X)
                            .right(size::TREE_OUTLINE_INSET_X)
                            .rounded(size::BUTTON_RADIUS)
                            .border_1()
                            .border_color(color::focus_outline()),
                    )
                })
                .into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(depth: usize, path: &str, kind: EntryKind, expanded: bool) -> Row {
        let path = PathBuf::from(path);
        Row::Entry {
            depth,
            key: path_key(&path),
            entry: TreeEntry {
                name: path.file_name().unwrap().to_string_lossy().into_owned(),
                path,
                kind,
            },
            expanded,
        }
    }

    /// C:\v with `a` open (holding `b`, open but unreadable, and two files), `c` closed, and
    /// a file at the top level.
    fn rows() -> Vec<Row> {
        vec![
            entry(0, r"C:\v\a", EntryKind::Dir, true),
            entry(1, r"C:\v\a\b", EntryKind::Dir, true),
            Row::Failed { depth: 2 },
            entry(1, r"C:\v\a\a1.md", EntryKind::File, false),
            entry(1, r"C:\v\a\a2.md", EntryKind::File, false),
            entry(0, r"C:\v\c", EntryKind::Dir, false),
            entry(0, r"C:\v\z.md", EntryKind::File, false),
        ]
    }

    fn key(rows: &[Row], current: usize, key: &str) -> Option<TreeKey> {
        tree_key(rows, current, key, 2)
    }

    #[test]
    fn up_and_down_move_over_the_items_and_stop_at_the_ends() {
        let rows = rows();
        assert_eq!(key(&rows, 1, "down"), Some(TreeKey::Select(3)));
        assert_eq!(key(&rows, 3, "up"), Some(TreeKey::Select(1)));
        assert_eq!(key(&rows, 0, "up"), Some(TreeKey::Select(0)));
        assert_eq!(key(&rows, 6, "down"), Some(TreeKey::Select(6)));
        assert_eq!(key(&rows, 3, "home"), Some(TreeKey::Select(0)));
        assert_eq!(key(&rows, 3, "end"), Some(TreeKey::Select(6)));
    }

    #[test]
    fn page_keys_move_a_screenful_and_skip_the_notice() {
        let rows = rows();
        // Two rows down is the notice; the item before it takes its place.
        assert_eq!(key(&rows, 0, "pagedown"), Some(TreeKey::Select(1)));
        assert_eq!(key(&rows, 5, "pageup"), Some(TreeKey::Select(3)));
        assert_eq!(key(&rows, 5, "pagedown"), Some(TreeKey::Select(6)));
        assert_eq!(key(&rows, 1, "pageup"), Some(TreeKey::Select(0)));
    }

    #[test]
    fn left_closes_a_folder_or_goes_up_to_the_one_that_holds_the_item() {
        let rows = rows();
        assert_eq!(
            key(&rows, 0, "left"),
            Some(TreeKey::Toggle(PathBuf::from(r"C:\v\a")))
        );
        assert_eq!(key(&rows, 4, "left"), Some(TreeKey::Select(0)));
        // An item at the top level has no folder row above it.
        assert_eq!(key(&rows, 5, "left"), Some(TreeKey::Select(5)));
    }

    #[test]
    fn right_opens_a_folder_or_goes_down_into_it() {
        let rows = rows();
        assert_eq!(
            key(&rows, 5, "right"),
            Some(TreeKey::Toggle(PathBuf::from(r"C:\v\c")))
        );
        assert_eq!(key(&rows, 0, "right"), Some(TreeKey::Select(1)));
        // Nothing to go into: the folder could not be read, or the item is a file.
        assert_eq!(key(&rows, 1, "right"), Some(TreeKey::Select(1)));
        assert_eq!(key(&rows, 6, "right"), Some(TreeKey::Select(6)));
    }

    #[test]
    fn enter_opens_a_file_and_opens_or_closes_a_folder() {
        let rows = rows();
        assert_eq!(
            key(&rows, 6, "enter"),
            Some(TreeKey::Open(PathBuf::from(r"C:\v\z.md")))
        );
        assert_eq!(
            key(&rows, 5, "enter"),
            Some(TreeKey::Toggle(PathBuf::from(r"C:\v\c")))
        );
        assert_eq!(key(&rows, 6, "a"), None);
    }

    #[test]
    fn the_cursor_starts_on_the_open_file_or_else_the_first_row() {
        let rows = rows();
        let mut tree = Tree::new(PathBuf::from(r"C:\v"));
        let active = path_key(Path::new(r"C:\v\a\a2.md"));
        assert_eq!(tree.cursor(&rows, Some(&active)), Some(4));
        assert_eq!(tree.selected, Some(PathBuf::from(r"C:\v\a\a2.md")));
        // Once something is selected, it stays even when another file is open.
        let other = path_key(Path::new(r"C:\v\z.md"));
        assert_eq!(tree.cursor(&rows, Some(&other)), Some(4));

        let mut tree = Tree::new(PathBuf::from(r"C:\v"));
        assert_eq!(tree.cursor(&rows, None), Some(0));
    }

    #[test]
    fn a_hidden_or_removed_item_hands_the_cursor_to_its_nearest_shown_folder() {
        let rows = rows();
        let mut tree = Tree::new(PathBuf::from(r"C:\v"));
        tree.selected = Some(PathBuf::from(r"C:\v\c\deep\note.md"));
        assert_eq!(tree.cursor(&rows, None), Some(5));
        assert_eq!(tree.selected, Some(PathBuf::from(r"C:\v\c")));

        tree.selected = Some(PathBuf::from(r"C:\v\a\gone.md"));
        assert_eq!(tree.cursor(&rows, None), Some(0));
        // A top-level item that is gone has no folder row above it.
        tree.selected = Some(PathBuf::from(r"C:\v\gone.md"));
        let active = path_key(Path::new(r"C:\v\z.md"));
        assert_eq!(tree.cursor(&rows, Some(&active)), Some(6));
    }
}
