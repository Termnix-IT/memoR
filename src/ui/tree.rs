//! The sidebar's folder tree. Vault mode shows the Vault root; Notepad mode shows the folder
//! of the active file. A folder is read in the background when it is shown or opened, so
//! the tree never walks the whole Vault (see DESIGN.md §4).
//!
//! The tree also works from the keyboard: Ctrl+Shift+E moves the focus into it, the arrow
//! keys move the selected row and open or close folders, Enter opens the selected file, and
//! Escape goes back to the text.
//!
//! A name for a new note or folder, or a new name for an item, is typed in a field that takes
//! the place of the item's row (see `tree_edit`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, Div, Entity, InteractiveElement as _, IntoElement, KeyDownEvent,
    MouseButton, ParentElement as _, ScrollStrategy, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, TextStyle, UniformListScrollHandle, Window, div, point,
    prelude::FluentBuilder, px, uniform_list,
};

use super::editor::{SearchField, list_scrollbar};
use super::files::{is_within, is_within_key, path_key, rebase, rebase_key};
use super::tree_menu::MenuTarget;
use super::{FocusTree, MemorWindow, icon};
use crate::assets::icon::{
    CHEVRON_DOWN, CHEVRON_RIGHT, FILE_MARKDOWN, FILE_TEXT, FOLDER, FOLDER_OPEN, NOTICE_ERROR,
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
    /// Another file became the open one, or the sidebar has just opened: scroll the open
    /// file's row into view, once the folders down to it are read.
    reveal_active: bool,
    /// The [`path_key`] of the open file the folders were last opened for. Saving it, say,
    /// does not open a folder the user has closed since.
    followed: Option<String>,
    /// The name being typed for a new item or for renaming one, if any.
    pub(super) edit: Option<TreeEdit>,
}

/// A name being typed in the tree, in a field that takes the place of a row.
pub(super) struct TreeEdit {
    pub(super) target: EditTarget,
    pub(super) field: Entity<SearchField>,
    /// The text the field started with. Clicking away from it unchanged does nothing.
    pub(super) initial: String,
    /// Why the name typed cannot be used, shown under the field.
    pub(super) problem: Option<SharedString>,
    /// The change being made on disk, by its number; the field waits for how it went. The
    /// number tells this change's result from that of an earlier field's.
    pub(super) op: Option<u64>,
    /// Scroll the field into view at the next draw.
    pub(super) reveal: bool,
    pub(super) _subscription: Subscription,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum EditTarget {
    /// A new note (`File`) or folder (`Dir`) in `parent`.
    New {
        parent: PathBuf,
        kind: EntryKind,
    },
    Rename {
        path: PathBuf,
        kind: EntryKind,
    },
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
    /// An open folder with nothing to list, which would otherwise look as if it had not
    /// opened.
    Empty { depth: usize },
    /// The field for the name of a new note or folder, where the item will appear.
    Draft { depth: usize, kind: EntryKind },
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
            reveal_active: false,
            followed: None,
            edit: None,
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
        // A new folder's field comes first, before the folders; a new note's comes after
        // them, before the files, where each will sit once made.
        let mut draft = self.draft_in(key);
        let Some(folder) = self.folders.get(key) else {
            rows.extend(draft.map(|kind| Row::Draft { depth, kind }));
            return;
        };
        match &folder.listing {
            Listing::NotRead => rows.extend(draft.map(|kind| Row::Draft { depth, kind })),
            Listing::Failed => {
                rows.extend(draft.map(|kind| Row::Draft { depth, kind }));
                rows.push(Row::Failed { depth });
            }
            // The sidebar's own message stands in for an empty root (see `tree_message`).
            Listing::Read(entries) if entries.is_empty() && draft.is_none() && depth > 0 => {
                rows.push(Row::Empty { depth });
            }
            Listing::Read(entries) => {
                for entry in entries {
                    if let Some(kind) = draft
                        && (kind == EntryKind::Dir || entry.kind == EntryKind::File)
                    {
                        rows.push(Row::Draft { depth, kind });
                        draft = None;
                    }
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
                rows.extend(draft.map(|kind| Row::Draft { depth, kind }));
            }
        }
    }

    /// The kind of the new item whose name is typed in the folder `key`, if any.
    fn draft_in(&self, key: &str) -> Option<EntryKind> {
        match self.edit.as_ref().map(|edit| &edit.target) {
            Some(EditTarget::New { parent, kind }) if path_key(parent) == key => Some(*kind),
            _ => None,
        }
    }

    /// The row of the field the name is typed in.
    fn edit_row(&self, rows: &[Row]) -> Option<usize> {
        match &self.edit.as_ref()?.target {
            EditTarget::New { .. } => rows.iter().position(|row| matches!(row, Row::Draft { .. })),
            EditTarget::Rename { path, .. } => find_row(rows, &path_key(path)),
        }
    }

    /// Replaces a folder's contents with `entries`, just read after changing it. A read of
    /// the folder still in flight started before the change, so its result is dropped.
    pub(super) fn install(&mut self, dir: &Path, entries: Vec<TreeEntry>) {
        let folder = self.folders.entry(path_key(dir)).or_default();
        folder.listing = Listing::Read(entries);
        folder.reading = None;
        self.rows = None;
    }

    /// The names in `dir` as last read, in lower case, as Windows compares them.
    pub(super) fn names_in(&self, dir: &Path) -> Option<Vec<String>> {
        match &self.folders.get(&path_key(dir))?.listing {
            Listing::Read(entries) => Some(
                entries
                    .iter()
                    .map(|entry| entry.name.to_lowercase())
                    .collect(),
            ),
            _ => None,
        }
    }

    /// Whether `dir` was read and lists `path`, which the tree would not if `.gitignore` or
    /// a leading period hides it.
    pub(super) fn lists(&self, dir: &Path, path: &Path) -> bool {
        let key = path_key(path);
        matches!(
            self.folders.get(&path_key(dir)).map(|folder| &folder.listing),
            Some(Listing::Read(entries)) if entries.iter().any(|entry| path_key(&entry.path) == key)
        )
    }

    /// Follows an item renamed from `old` to `new`: the folders open in it stay open, and
    /// what was read in them stays, under the new name.
    pub(super) fn rebase(&mut self, old: &Path, new: &Path) {
        self.expanded = std::mem::take(&mut self.expanded)
            .into_iter()
            .map(|key| rebase_key(&key, old, new).unwrap_or(key))
            .collect();
        self.folders = std::mem::take(&mut self.folders)
            .into_iter()
            .map(|(key, mut folder)| {
                // A read in flight was of the old name; see `read_moved_folders`.
                if is_within_key(&key, old) {
                    folder.reading = None;
                }
                if let Listing::Read(entries) = &mut folder.listing {
                    for entry in entries {
                        if let Some(path) = rebase(&entry.path, old, new) {
                            entry.path = path;
                        }
                    }
                }
                (rebase_key(&key, old, new).unwrap_or(key), folder)
            })
            .collect();
        if let Some(selected) = self
            .selected
            .as_deref()
            .and_then(|path| rebase(path, old, new))
        {
            self.selected = Some(selected);
        }
        self.rows = None;
    }

    /// Forgets an item that is gone, and the folders open in it.
    pub(super) fn forget(&mut self, gone: &Path) {
        self.expanded.retain(|key| !is_within_key(key, gone));
        self.folders.retain(|key, _| !is_within_key(key, gone));
        self.rows = None;
    }

    pub(super) fn set_edit(&mut self, edit: Option<TreeEdit>) {
        self.edit = edit;
        self.rows = None;
    }

    /// Opens the folders that hold `file`, from the top down, and asks for its row to be
    /// scrolled into view. Returns the folders to be read: those that were closed, and those
    /// whose last reading is too old to list the way to the file. A file outside the root
    /// changes nothing.
    fn open_down_to(&mut self, file: &Path) -> Vec<PathBuf> {
        if !is_within(file, &self.root) {
            return Vec::new();
        }
        self.reveal_active = true;
        let root = path_key(&self.root);
        let mut unread: Vec<PathBuf> = Vec::new();
        for item in file.ancestors() {
            let Some(folder) = item.parent().filter(|_| path_key(item) != root) else {
                break;
            };
            let read = (self.folders.get(&path_key(folder)))
                .is_some_and(|folder| !matches!(folder.listing, Listing::NotRead));
            if read && !self.lists(folder, item) {
                unread.push(folder.to_path_buf());
            }
        }
        let mut opened: Vec<PathBuf> = file
            .ancestors()
            .skip(1)
            .take_while(|folder| path_key(folder) != root)
            .filter(|folder| !self.expanded.contains(&path_key(folder)))
            .map(Path::to_path_buf)
            .collect();
        opened.reverse();
        for folder in &opened {
            self.expanded.insert(path_key(folder));
        }
        if !opened.is_empty() {
            self.rows = None;
        }
        opened.extend(unread);
        opened
    }

    pub(super) fn select(&mut self, path: PathBuf) {
        self.selected = Some(path);
    }

    /// Whether the root has been read, so items can be made in it.
    pub(super) fn root_read(&self) -> bool {
        matches!(
            self.folders
                .get(&path_key(&self.root))
                .map(|folder| &folder.listing),
            Some(Listing::Read(_))
        )
    }

    /// The row of `path` as drawn now.
    pub(super) fn row_index(&mut self, path: &Path) -> Option<usize> {
        let rows = self.rows();
        find_row(&rows, &path_key(path))
    }

    /// Selects the item at row `index`, or the nearest one above it: where the keys go on
    /// after the item that was there has gone.
    pub(super) fn select_near(&mut self, index: usize) {
        let rows = self.rows();
        let at = index.min(rows.len().saturating_sub(1));
        let pick = (at..rows.len())
            .find(|&row| rows[row].is_entry())
            .or_else(|| (0..at).rev().find(|&row| rows[row].is_entry()));
        self.selected = pick.and_then(|row| rows[row].path()).map(Path::to_path_buf);
    }

    /// Where a new item goes when nothing names a folder: in the selected folder, beside
    /// the selected file, beside the open file (`active`, a [`path_key`]), or at the top.
    pub(super) fn creation_parent(&mut self, active: Option<&str>) -> PathBuf {
        let rows = self.rows();
        let index = (self.selected.as_deref())
            .and_then(|path| self.shown_ancestor(&rows, path))
            .or_else(|| active.and_then(|key| find_row(&rows, key)));
        match index.map(|index| &rows[index]) {
            Some(Row::Entry { entry, .. }) if entry.kind == EntryKind::Dir => entry.path.clone(),
            Some(Row::Entry { entry, .. }) => entry
                .path
                .parent()
                .map_or_else(|| self.root.clone(), Path::to_path_buf),
            _ => self.root.clone(),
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
            Row::Failed { .. } | Row::Empty { .. } | Row::Draft { .. } => None,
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
    Rename(PathBuf, EntryKind),
    Trash(PathBuf, EntryKind),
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
        "f2" => TreeKey::Rename(entry.path.clone(), entry.kind),
        "delete" => TreeKey::Trash(entry.path.clone(), entry.kind),
        _ => return None,
    })
}

impl MemorWindow {
    /// The active file's [`path_key`], for its row in the tree.
    pub(super) fn active_key(&self) -> Option<String> {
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
        // Keys typed in a name field in the tree pass by here as well.
        if !self.tree_focus.is_focused(window) {
            return;
        }
        let keystroke = &event.keystroke;
        let modifiers = &keystroke.modifiers;
        // Shift+F10 and the menu key open the selected item's menu, as in Explorer.
        let menu_key = match keystroke.key.as_str() {
            "menu" => !modifiers.modified(),
            "f10" => modifiers.shift && !modifiers.control && !modifiers.alt && !modifiers.platform,
            _ => false,
        };
        if menu_key {
            cx.stop_propagation();
            self.open_tree_menu_at_cursor(window, cx);
            return;
        }
        if modifiers.modified() {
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
            TreeKey::Rename(path, kind) => self.start_rename(path, kind, window, cx),
            TreeKey::Trash(path, kind) => self.ask_to_trash(path, kind, window, cx),
        }
    }

    /// Shift+F10 or the menu key: the menu of the row the keys act on, just below the row,
    /// or of the whole tree when it has no rows.
    fn open_tree_menu_at_cursor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = self.active_key();
        let Some(tree) = &mut self.tree else {
            return;
        };
        let rows = tree.rows();
        let (bounds, offset) = {
            let state = tree.scroll.0.borrow();
            (state.base_handle.bounds(), state.base_handle.offset())
        };
        let cursor = tree.cursor(&rows, active.as_deref());
        let row_height = window.pixel_snap(size::TREE_ROW_HEIGHT);
        let (target, depth, index) = match cursor.map(|index| (index, &rows[index])) {
            Some((index, Row::Entry { entry, depth, .. })) => (
                Some(MenuTarget {
                    path: entry.path.clone(),
                    kind: entry.kind,
                }),
                *depth,
                index,
            ),
            _ => (None, 0, 0),
        };
        tree.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        let top = bounds.top() + offset.y + size::TREE_PADDING_TOP;
        let x =
            bounds.left() + size::TREE_PADDING_X + size::TREE_INDENT * depth as f32 + size::ICON;
        let y = if target.is_some() {
            top + row_height * (index + 1) as f32
        } else {
            top
        };
        // A row scrolled out of view comes back into it, so the menu opens by the row.
        if bounds.size.height > row_height {
            let y = y.clamp(bounds.top(), bounds.bottom() - row_height);
            self.open_tree_menu(target, point(x, y), true, window, cx);
            return;
        }
        // With no rows there is no list, and so no bounds: the menu opens under the words
        // shown in place of the tree, lined up with them, one phrase to a line as in a
        // sidebar of the usual width.
        let lines = self.tree_message().map_or(0, <[_]>::len);
        let line = TextStyle {
            font_size: text::UI_SMALL.into(),
            ..window.text_style()
        }
        .line_height_in_pixels(window.rem_size());
        let y = size::TAB_BAR_HEIGHT
            + size::EDITOR_PADDING_TOP
            + line * lines as f32
            + size::MENU_OFFSET;
        self.open_tree_menu(
            target,
            point(size::SIDEBAR_MESSAGE_PADDING_X, y),
            true,
            window,
            cx,
        );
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
        // Same folder: refresh only when the sidebar has just opened.
        let refresh = match &self.tree {
            Some(tree) if path_key(&tree.root) == path_key(&root) => self.tree_stale,
            _ => {
                self.tree = Some(Tree::new(root));
                true
            }
        };
        self.tree_stale = false;
        let active = (self.tabs.get(self.active))
            .and_then(|tab| tab.path.clone())
            .filter(|path| self.file_filter.shows(path));
        let Some(tree) = &mut self.tree else {
            return;
        };
        let mut folders = if refresh {
            tree.shown_folders()
        } else {
            Vec::new()
        };
        // The tree follows the open file, so it can be found there however it was opened.
        let key = active.as_deref().map(path_key);
        let opened = active
            .filter(|_| refresh || tree.followed != key)
            .map(|path| tree.open_down_to(&path))
            .unwrap_or_default();
        tree.followed = key;
        for folder in opened {
            if !folders
                .iter()
                .any(|known| path_key(known) == path_key(&folder))
            {
                folders.push(folder);
            }
        }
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

    pub(super) fn read_folder(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        let Some(tree) = &mut self.tree else {
            return;
        };
        self.tree_reads += 1;
        let read = self.tree_reads;
        let key = path_key(&dir);
        tree.folders.entry(key.clone()).or_default().reading = Some(read);
        let root = tree.root.clone();
        let filter = self.file_filter.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { workspace::list_dir(&root, &dir, &filter) })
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
                // A name typed in this folder before it was read is checked against it now.
                this.check_edit_again(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Reads again the open folders at or inside `dir`, after a rename moved them there: a
    /// read of them in flight was of the old name, and `.gitignore` rules may hold for the
    /// new one differently. Folders left open inside a closed one are read too, as they are
    /// not read again when it opens.
    pub(super) fn read_moved_folders(&mut self, dir: &Path, cx: &mut Context<Self>) {
        let Some(tree) = &self.tree else {
            return;
        };
        let mut moved: Vec<PathBuf> = tree
            .folders
            .values()
            .filter_map(|folder| match &folder.listing {
                Listing::Read(entries) => Some(entries),
                _ => None,
            })
            .flatten()
            .filter(|entry| {
                entry.kind == EntryKind::Dir
                    && is_within(&entry.path, dir)
                    && tree.expanded.contains(&path_key(&entry.path))
            })
            .map(|entry| entry.path.clone())
            .collect();
        moved.sort();
        moved.dedup();
        for folder in moved {
            self.read_folder(folder, cx);
        }
    }

    /// Opens a folder in the tree if it is closed. The root is always open.
    pub(super) fn open_folder(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(tree) = &mut self.tree else {
            return;
        };
        let key = path_key(path);
        if key == path_key(&tree.root) || tree.expanded.contains(&key) {
            return;
        }
        self.toggle_folder(path.to_path_buf(), cx);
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
    /// The words the sidebar shows in place of the tree, when there are no rows to show.
    fn tree_message(&self) -> Option<&'static [&'static str]> {
        let Some(tree) = &self.tree else {
            return Some(if self.vault_root.is_some() {
                &[]
            } else {
                &[
                    "Ctrl+Oで",
                    "ファイルを開くと、",
                    "そのフォルダが",
                    "ここに表示されます。",
                ]
            });
        };
        match tree.folders.get(&path_key(&tree.root)).map(|f| &f.listing) {
            // The first read is quick, so a loading message would only flash.
            None | Some(Listing::NotRead) => Some(&[]),
            Some(Listing::Failed) => Some(&["このフォルダを", "読み込めませんでした。"]),
            Some(Listing::Read(entries))
                if entries.is_empty() && tree.draft_in(&path_key(&tree.root)).is_none() =>
            {
                Some(&[
                    "このフォルダには、",
                    "表示できるファイルや",
                    "フォルダがありません。",
                ])
            }
            Some(Listing::Read(_)) => None,
        }
    }

    pub(super) fn tree_element(
        &mut self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Result<AnyElement, &'static [&'static str]> {
        let active = self.active_key();
        // The selected row is outlined only while the keys go to the tree, or to its menu on
        // that row: the outline shows what the menu will change.
        let focused = self.tree_focus.is_focused(window) && window.is_window_active();
        let menu_on_row =
            (self.tree_menu.as_ref()).is_some_and(|(menu, _)| menu.read(cx).on_item());
        if let Some(message) = self.tree_message() {
            return Err(message);
        }
        let Some(tree) = &mut self.tree else {
            return Err(&[]);
        };
        let rows = tree.rows();
        let cursor = if focused || menu_on_row {
            tree.cursor(&rows, active.as_deref())
        } else {
            None
        };
        if tree.reveal_active && !tree.reading() {
            tree.reveal_active = false;
            if let Some(index) = active.as_deref().and_then(|key| find_row(&rows, key)) {
                tree.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
            }
        }
        if let Some(index) = cursor
            && tree.reveal
            && !tree.reading()
        {
            tree.reveal = false;
            tree.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        }
        let edit_row = tree.edit_row(&rows);
        if let (Some(index), Some(edit)) = (edit_row, &mut tree.edit)
            && edit.reveal
        {
            edit.reveal = false;
            tree.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        }
        let field = edit_row.and_then(|index| {
            let edit = tree.edit.as_ref()?;
            Some(EditRow {
                index,
                field: edit.field.clone(),
                markdown: is_markdown(Path::new(&edit.initial)),
                problem: edit.problem.is_some(),
            })
        });
        let problem = edit_row.and_then(|index| {
            let problem = tree.edit.as_ref()?.problem.clone()?;
            Some(problem_box(index, &tree.scroll, problem, window))
        });
        let this = cx.entity();
        let list = uniform_list("file-tree", rows.len(), move |range, _, _| {
            range
                .map(|index| {
                    let row = &rows[index];
                    let field = field.as_ref().filter(|edit| edit.index == index);
                    tree_row(
                        index,
                        row,
                        active.as_deref(),
                        cursor == Some(index),
                        field,
                        &this,
                    )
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
            .children(problem)
            .into_any_element())
    }
}

/// The row whose name is being typed, and its field.
struct EditRow {
    index: usize,
    field: Entity<SearchField>,
    /// The field started with a Markdown file's name, which picks a new note's icon.
    markdown: bool,
    /// The name in it cannot be used; see `problem_box`.
    problem: bool,
}

/// Why the name typed cannot be used, in a box just under the field, over the rows below;
/// above the field when it is near the bottom of the tree.
fn problem_box(
    index: usize,
    scroll: &UniformListScrollHandle,
    problem: SharedString,
    window: &Window,
) -> AnyElement {
    let (bounds, offset) = {
        let state = scroll.0.borrow();
        (state.base_handle.bounds(), state.base_handle.offset())
    };
    let row = window.pixel_snap(size::TREE_ROW_HEIGHT);
    let top = size::TREE_PADDING_TOP + row * index as f32 + offset.y;
    let near_bottom = top + row * 3. > bounds.size.height;
    // As wide as the rows, however deep the field is: the reason fits on fewer lines, and
    // the box covers the rows it lies over whole rather than leave their icons showing.
    div()
        .absolute()
        .left(size::TREE_ROW_INSET_X)
        .right(size::TREE_ROW_INSET_X)
        .map(|problem_box| {
            if near_bottom {
                problem_box.bottom(bounds.size.height - top + px(1.))
            } else {
                problem_box.top(top + row - px(1.))
            }
        })
        .px(size::MENU_ROW_PADDING_X)
        .py(size::MENU_PADDING)
        .flex()
        .items_start()
        .gap(size::NOTICE_ICON_GAP)
        .bg(color::surface_bg())
        .border_1()
        .border_color(color::notice_error())
        .rounded(size::BUTTON_RADIUS)
        .text_size(text::UI_SMALL)
        .text_color(color::text())
        // A mark, as on the status bar's errors, so it does not rely on color alone.
        .child(
            div()
                .flex_none()
                .h(window.line_height())
                .flex()
                .items_center()
                .child(icon(NOTICE_ERROR, size::ICON).text_color(color::notice_error())),
        )
        .child(div().flex_1().min_w_0().child(problem))
        .into_any_element()
}

fn tree_row(
    index: usize,
    row: &Row,
    active: Option<&str>,
    is_cursor: bool,
    field: Option<&EditRow>,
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
        Row::Failed { depth } | Row::Empty { depth } => base(*depth)
            .text_size(text::UI_SMALL)
            .text_color(color::chrome_text_quiet())
            // Lined up with the names of the items that would be here.
            .child(div().flex_none().w(size::ICON * 2. + size::TREE_ICON_GAP))
            .child(if matches!(row, Row::Failed { .. }) {
                "読み込めませんでした"
            } else {
                "表示できるノートはありません"
            })
            .into_any_element(),
        Row::Draft { depth, kind } => {
            let (chevron, kind_icon) = match kind {
                EntryKind::Dir => (Some(CHEVRON_RIGHT), FOLDER),
                EntryKind::File if field.is_some_and(|field| field.markdown) => {
                    (None, FILE_MARKDOWN)
                }
                EntryKind::File => (None, FILE_TEXT),
            };
            base(*depth)
                .child(row_icons(chevron, kind_icon, false))
                .children(field.map(|field| field_box(&field.field, field.problem)))
                .into_any_element()
        }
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
            if let Some(field) = field {
                return base(*depth)
                    .child(row_icons(chevron, kind_icon, false))
                    .child(field_box(&field.field, field.problem))
                    .into_any_element();
            }
            let path = entry.path.clone();
            let pressed = entry.path.clone();
            let target = MenuTarget {
                path: entry.path.clone(),
                kind: entry.kind,
            };
            let kind = entry.kind;
            let this = this.clone();
            let pressed_in = this.clone();
            let menu_in = this.clone();
            base(*depth)
                .group(ROW_GROUP)
                .relative()
                .cursor_pointer()
                // The shape is drawn inside the row, which takes the pointer from edge to edge.
                .map(|row| {
                    if is_active {
                        row.text_color(color::chrome_text_current())
                            .child(row_shape().bg(color::selected_bg()).child(open_mark()))
                    } else {
                        // A name under the mouse brightens to make up for the lighter ground,
                        // but stays below the open file's.
                        row.text_color(color::chrome_text())
                            .hover(|row| row.text_color(color::chrome_text_hover()))
                            .child(
                                row_shape().group_hover(ROW_GROUP, |shape| {
                                    shape.bg(color::chrome_hover_bg())
                                }),
                            )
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
                .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                    // Not the whole tree's menu, which a press between the rows opens.
                    cx.stop_propagation();
                    let target = target.clone();
                    menu_in.update(cx, |this, cx| {
                        this.open_tree_menu(Some(target), event.position, false, window, cx);
                    });
                })
                .child(row_icons(chevron, kind_icon, is_active))
                .child(
                    div()
                        .min_w_0()
                        .ml(size::TREE_ICON_GAP)
                        .truncate()
                        .child(entry.name.clone()),
                )
                // Over the row rather than its border, so the name does not shift.
                .when(is_cursor, |row| {
                    row.child(row_shape().border_1().border_color(color::focus_outline()))
                })
                .into_any_element()
        }
    }
}

/// The group a row's shape hovers as.
const ROW_GROUP: &str = "tree-row";

/// The rounded shape behind a row, or around it for the row the keys act on.
fn row_shape() -> Div {
    div()
        .absolute()
        .top(size::TREE_ROW_INSET_Y)
        .bottom(size::TREE_ROW_INSET_Y)
        .left(size::TREE_ROW_INSET_X)
        .right(size::TREE_ROW_INSET_X)
        .rounded(size::TREE_ROW_RADIUS)
}

/// The short bar at the left of the open file's shape, as Windows 11 marks the page shown in
/// its own sidebars. It tells the row from one under the mouse by more than the shade.
fn open_mark() -> Div {
    div()
        .absolute()
        .left_0()
        .top(
            (size::TREE_ROW_HEIGHT - size::TREE_ROW_INSET_Y * 2. - size::TREE_ROW_ACCENT_HEIGHT)
                / 2.,
        )
        .h(size::TREE_ROW_ACCENT_HEIGHT)
        .w(size::ROW_ACCENT_WIDTH)
        .rounded_full()
        .bg(color::accent())
}

/// The chevron of a folder and the icon of the item, brighter for the open file. Files keep
/// the chevron's space empty, so all icons in a folder line up.
fn row_icons(
    chevron: Option<&'static str>,
    kind_icon: &'static str,
    open: bool,
) -> impl IntoElement {
    div()
        .flex_none()
        .flex()
        .items_center()
        .child(
            div().flex_none().size(size::ICON).children(
                chevron.map(|path| icon(path, size::ICON).text_color(color::chrome_icon())),
            ),
        )
        .child(icon(kind_icon, size::ICON).text_color(match kind_icon {
            FILE_MARKDOWN | FILE_TEXT if open => {
                color::chrome_icon_current(kind_icon == FILE_MARKDOWN)
            }
            FILE_MARKDOWN => color::chrome_markdown_icon(),
            FILE_TEXT => color::chrome_icon(),
            _ => color::chrome_folder_icon(),
        }))
}

/// The field a name is typed in, where the name would be: framed like the search bar's field
/// with the focus, over the same space the keyboard outline takes.
/// The name field in a row. Its border takes the error color while `problem_box` shows why
/// the name cannot be used.
fn field_box(field: &Entity<SearchField>, problem: bool) -> impl IntoElement {
    div()
        .flex_1()
        .min_w_0()
        .ml(size::TREE_ICON_GAP - size::TREE_FIELD_PADDING_X)
        // Ends where the shapes of the rows around it end.
        .mr(size::TREE_ROW_INSET_X - size::TREE_PADDING_X)
        .h(size::TREE_ROW_HEIGHT - size::TREE_ROW_INSET_Y * 2.)
        .px(size::TREE_FIELD_PADDING_X - size::BORDER)
        .flex()
        .items_center()
        .bg(color::surface_bg())
        .border_1()
        .border_color(if problem {
            color::notice_error()
        } else {
            color::field_focus_border()
        })
        .rounded(size::BUTTON_RADIUS)
        .text_color(color::text())
        .child(field.clone())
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

    fn file_name(path: &str) -> String {
        let name = Path::new(path).file_name().unwrap();
        name.to_string_lossy().into_owned()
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
    fn the_folders_down_to_the_open_file_open_and_an_empty_one_says_so() {
        let mut tree = Tree::new(PathBuf::from(r"C:\v"));
        let folder = |path: &str| TreeEntry {
            name: file_name(path),
            path: PathBuf::from(path),
            kind: EntryKind::Dir,
        };
        assert_eq!(
            tree.open_down_to(Path::new(r"C:\V\a\b\x.md")),
            [PathBuf::from(r"C:\V\a"), PathBuf::from(r"C:\V\a\b")]
        );
        assert!(tree.reveal_active);
        // Folders already open need no reading, and a file elsewhere opens nothing.
        assert!(tree.open_down_to(Path::new(r"C:\v\a\y.md")).is_empty());
        assert!(tree.open_down_to(Path::new(r"C:\other\z.md")).is_empty());

        tree.install(Path::new(r"C:\v"), vec![folder(r"C:\v\a")]);
        tree.install(Path::new(r"C:\v\a"), vec![folder(r"C:\v\a\b")]);
        tree.install(Path::new(r"C:\v\a\b"), Vec::new());
        let rows = tree.rows();
        assert_eq!(rows.len(), 3);
        assert!(matches!(rows[2], Row::Empty { depth: 2 }));
        // The keys pass the notice by.
        assert_eq!(key(&rows, 1, "down"), Some(TreeKey::Select(1)));
        assert_eq!(key(&rows, 1, "right"), Some(TreeKey::Select(1)));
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

    fn listed(path: &str, kind: EntryKind) -> TreeEntry {
        let path = PathBuf::from(path);
        TreeEntry {
            name: path.file_name().unwrap().to_string_lossy().into_owned(),
            path,
            kind,
        }
    }

    /// C:\v holding `a` and `z.md`, with `a` and `a\b` open, and a file selected in `b`.
    fn read_tree() -> Tree {
        let mut tree = Tree::new(PathBuf::from(r"C:\v"));
        tree.install(
            Path::new(r"C:\v"),
            vec![
                listed(r"C:\v\a", EntryKind::Dir),
                listed(r"C:\v\z.md", EntryKind::File),
            ],
        );
        tree.install(
            Path::new(r"C:\v\a"),
            vec![
                listed(r"C:\v\a\b", EntryKind::Dir),
                listed(r"C:\v\a\a1.md", EntryKind::File),
            ],
        );
        tree.install(
            Path::new(r"C:\v\a\b"),
            vec![listed(r"C:\v\a\b\x.md", EntryKind::File)],
        );
        tree.expanded.insert(path_key(Path::new(r"C:\v\a")));
        tree.expanded.insert(path_key(Path::new(r"C:\v\a\b")));
        tree.selected = Some(PathBuf::from(r"C:\v\a\b\x.md"));
        tree
    }

    fn paths(tree: &mut Tree) -> Vec<String> {
        tree.rows()
            .iter()
            .filter_map(Row::path)
            .map(|path| path.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn a_renamed_folder_stays_open_with_what_was_read_in_it() {
        let mut tree = read_tree();
        // The folder holding it is read again first, as after a rename.
        tree.install(
            Path::new(r"C:\v"),
            vec![
                listed(r"C:\v\企画", EntryKind::Dir),
                listed(r"C:\v\z.md", EntryKind::File),
            ],
        );
        tree.rebase(Path::new(r"C:\v\a"), Path::new(r"C:\v\企画"));
        assert_eq!(
            paths(&mut tree),
            [
                r"C:\v\企画",
                r"C:\v\企画\b",
                r"C:\v\企画\b\x.md",
                r"C:\v\企画\a1.md",
                r"C:\v\z.md",
            ]
        );
        assert_eq!(tree.selected, Some(PathBuf::from(r"C:\v\企画\b\x.md")));
        assert!(tree.lists(Path::new(r"C:\v"), Path::new(r"C:\V\企画")));
        assert_eq!(
            tree.names_in(Path::new(r"C:\v\企画")),
            Some(vec!["b".to_string(), "a1.md".to_string()])
        );
    }

    #[test]
    fn a_trashed_folder_is_forgotten_and_the_cursor_moves_to_the_next_row() {
        let mut tree = read_tree();
        let row = tree.row_index(Path::new(r"C:\v\a")).unwrap();
        tree.install(
            Path::new(r"C:\v"),
            vec![listed(r"C:\v\z.md", EntryKind::File)],
        );
        tree.forget(Path::new(r"C:\v\a"));
        assert!(tree.expanded.is_empty());
        assert_eq!(tree.folders.len(), 1);
        tree.select_near(row);
        assert_eq!(tree.selected, Some(PathBuf::from(r"C:\v\z.md")));
        // With the last row gone, the one above it.
        let mut tree = read_tree();
        tree.install(Path::new(r"C:\v"), vec![listed(r"C:\v\a", EntryKind::Dir)]);
        tree.select_near(5);
        assert_eq!(tree.selected, Some(PathBuf::from(r"C:\v\a\a1.md")));
    }

    #[test]
    fn a_new_item_goes_in_the_selected_folder_or_beside_the_selected_file() {
        let mut tree = read_tree();
        assert_eq!(tree.creation_parent(None), PathBuf::from(r"C:\v\a\b"));
        tree.selected = Some(PathBuf::from(r"C:\v\a\b"));
        assert_eq!(tree.creation_parent(None), PathBuf::from(r"C:\v\a\b"));
        tree.selected = None;
        let active = path_key(Path::new(r"C:\v\a\a1.md"));
        assert_eq!(
            tree.creation_parent(Some(&active)),
            PathBuf::from(r"C:\v\a")
        );
        assert_eq!(tree.creation_parent(None), PathBuf::from(r"C:\v"));
    }
}
