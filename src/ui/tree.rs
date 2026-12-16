//! The sidebar's folder tree. Vault mode shows the Vault root; Notepad mode shows the folder
//! of the active file. A folder is read in the background when it is shown or opened, so
//! the tree never walks the whole Vault (see DESIGN.md §4).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, UniformListScrollHandle, Window, div,
    prelude::FluentBuilder, uniform_list,
};

use super::editor::list_scrollbar;
use super::files::path_key;
use super::{MemorWindow, icon};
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
                    rows.push(Row::Entry {
                        depth,
                        entry: entry.clone(),
                        expanded,
                    });
                    if expanded {
                        self.push_rows(&key, depth + 1, rows);
                    }
                }
            }
        }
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

impl MemorWindow {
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
        // An untitled tab has no folder, so the last folder stays in view.
        let Some(root) = self.tree_root() else {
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
        cx: &Context<Self>,
    ) -> Result<AnyElement, &'static [&'static str]> {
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
        let active = self
            .tabs
            .get(self.active)
            .and_then(|tab| tab.path.as_deref())
            .map(path_key);
        let this = cx.entity();
        let list = uniform_list("file-tree", rows.len(), move |range, _, _| {
            range
                .map(|index| tree_row(index, &rows[index], active.as_deref(), &this))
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
            expanded,
        } => {
            let is_active =
                entry.kind == EntryKind::File && Some(path_key(&entry.path).as_str()) == active;
            let (chevron, kind_icon) = match (entry.kind, expanded) {
                (EntryKind::Dir, true) => (Some(CHEVRON_DOWN), FOLDER_OPEN),
                (EntryKind::Dir, false) => (Some(CHEVRON_RIGHT), FOLDER),
                (EntryKind::File, _) if is_markdown(&entry.path) => (None, FILE_MARKDOWN),
                (EntryKind::File, _) => (None, FILE_TEXT),
            };
            let path = entry.path.clone();
            let kind = entry.kind;
            let this = this.clone();
            base(*depth)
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
                .on_click(move |_, window: &mut Window, cx: &mut App| {
                    let path = path.clone();
                    this.update(cx, |this, cx| match kind {
                        EntryKind::Dir => this.toggle_folder(path, cx),
                        EntryKind::File => this.open_paths(vec![path], window, cx),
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
                .into_any_element()
        }
    }
}
