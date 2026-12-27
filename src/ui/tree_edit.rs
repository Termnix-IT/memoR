//! Making notes and folders, renaming items and moving them to the Recycle Bin from the
//! tree, and what that does to the tabs that show them. The disk is changed in the
//! background, and the folder is read again in the same task, so the tree shows the change
//! as soon as it is made.
//!
//! While an item is being renamed or moved to the Recycle Bin, saves of the files at or
//! inside it wait (see `files`), so that no save writes a file back under the old name or
//! makes a tab look saved while its file goes away.

use std::collections::HashMap;
use std::io;
use std::ops::Range;

use gpui::{PromptButton, PromptLevel};

use super::editor::{SearchField, SearchFieldEvent};
use super::files::{is_within, rebase};
use super::tree::{EditTarget, Tree, TreeEdit};
use super::*;
use crate::document::{self, DiskState, FileStamp};
use crate::file_ops::{self, BAD_CHARACTERS, NameProblem, TrashError};
use crate::markdown::is_markdown;
use crate::workspace::{EntryKind, TreeEntry};

/// The name a new note starts with, before its extension.
const NEW_NOTE: &str = "無題";
const NEW_FOLDER: &str = "新しいフォルダ";
const TAKEN: &str = "同じ名前がすでにあります。";

/// A tab as it was when its file was checked: its id, and its `generation`, which changes
/// when the file is read into it again.
type Shown = (String, u64);

/// What a finished change did, for the Ctrl+P list.
enum VaultChange<'a> {
    Added(&'a Path),
    Moved(&'a Path, &'a Path),
    Removed(&'a Path),
}

impl MemorWindow {
    /// The sidebar header's buttons: a new note or folder in the folder the selection
    /// points at.
    pub(super) fn start_new_here(
        &mut self,
        kind: EntryKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active = self.active_key();
        let Some(parent) = self
            .tree
            .as_mut()
            .map(|tree| tree.creation_parent(active.as_deref()))
        else {
            return;
        };
        self.start_new(kind, parent, window, cx);
    }

    /// Opens a field for the name of a new note (`File`) or folder (`Dir`) in `parent`,
    /// filled in with a name not taken there yet, the part before the extension selected.
    pub(super) fn start_new(
        &mut self,
        kind: EntryKind,
        parent: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The folder opens, so the field shows where the item will be.
        self.open_folder(&parent, cx);
        let Some(tree) = &self.tree else {
            return;
        };
        let taken = tree.names_in(&parent).unwrap_or_default();
        let is_taken = |name: &str| taken.contains(&name.to_lowercase());
        let initial = match kind {
            // Vault mode keeps notes in Markdown; Notepad mode saves as `無題.txt`.
            EntryKind::File => {
                let extension = if self.vault_root.is_some() {
                    "md"
                } else {
                    "txt"
                };
                file_ops::unused_name(NEW_NOTE, Some(extension), is_taken)
            }
            EntryKind::Dir => file_ops::unused_name(NEW_FOLDER, None, is_taken),
        };
        let selected = 0..file_ops::stem_len(&initial, kind == EntryKind::File);
        self.begin_edit(
            EditTarget::New { parent, kind },
            initial,
            selected,
            window,
            cx,
        );
    }

    /// F2: opens a field over the item's name, the part before the extension selected.
    pub(super) fn start_rename(
        &mut self,
        path: PathBuf,
        kind: EntryKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = file_label(&path);
        let selected = 0..file_ops::stem_len(&name, kind == EntryKind::File);
        if let Some(tree) = &mut self.tree {
            tree.select(path.clone());
        }
        self.begin_edit(
            EditTarget::Rename { path, kind },
            name,
            selected,
            window,
            cx,
        );
    }

    fn begin_edit(
        &mut self,
        target: EditTarget,
        initial: String,
        selected: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.closing || window.has_active_prompt() {
            return;
        }
        // A field still open (the header's buttons leave the keys in it) keeps a changed,
        // usable name, as a click elsewhere would.
        if self
            .tree
            .as_ref()
            .is_some_and(|tree| tree.edit.as_ref().is_some_and(|edit| edit.op.is_none()))
        {
            self.commit_edit(true, window, cx);
        }
        let Some(tree) = &mut self.tree else {
            return;
        };
        // A change on its way to the disk finishes first.
        if tree.edit.as_ref().is_some_and(|edit| edit.op.is_some()) {
            return;
        }
        let field = cx.new(|cx| {
            let mut field = SearchField::new("", window, cx);
            field.set_text_selecting(&initial, selected, window, cx);
            field
        });
        let subscription = cx.subscribe_in(&field, window, |this, field, event, window, cx| {
            this.on_edit_event(field, event, window, cx);
        });
        tree.set_edit(Some(TreeEdit {
            target,
            field: field.clone(),
            initial,
            problem: None,
            op: None,
            reveal: true,
            _subscription: subscription,
        }));
        field.update(cx, |field, cx| field.focus(window, cx));
        cx.notify();
    }

    fn on_edit_event(
        &mut self,
        field: &Entity<SearchField>,
        event: &SearchFieldEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tree) = &mut self.tree else {
            return;
        };
        let Some(edit) = tree.edit.as_ref().filter(|edit| edit.field == *field) else {
            return;
        };
        let busy = edit.op.is_some();
        match event {
            SearchFieldEvent::Changed => {
                if !busy {
                    self.check_edit_again(cx);
                }
            }
            SearchFieldEvent::Submitted { .. } => self.commit_edit(false, window, cx),
            // A change already on its way to the disk is not called off; its field closes
            // when it is done.
            SearchFieldEvent::Cancelled if busy => {}
            SearchFieldEvent::Cancelled => self.end_edit(true, window, cx),
            // Clicking elsewhere keeps a name that was changed, as in Explorer.
            SearchFieldEvent::Blurred => self.commit_edit(true, window, cx),
            SearchFieldEvent::Up | SearchFieldEvent::Down | SearchFieldEvent::Tab { .. } => {}
        }
    }

    /// Checks the name in the field again: as it is typed, and when the folder it goes in has
    /// been read.
    pub(super) fn check_edit_again(&mut self, cx: &mut Context<Self>) {
        let Some(tree) = &mut self.tree else {
            return;
        };
        let Some(edit) = tree.edit.as_ref().filter(|edit| edit.op.is_none()) else {
            return;
        };
        let name = edit.field.read(cx).text(cx);
        let problem = problem_for(tree, &edit.target, &name);
        if let Some(edit) = &mut tree.edit
            && edit.problem != problem
        {
            edit.problem = problem;
            cx.notify();
        }
    }

    /// Whether a save of `path` must wait: the file, or a folder holding it, is being
    /// renamed or moved to the Recycle Bin.
    pub(super) fn file_op_covers(&self, path: &Path) -> bool {
        let renaming = self.renaming.iter().flat_map(|(from, to)| [from, to]);
        renaming
            .chain(&self.trashing)
            .any(|item| is_within(path, item))
    }

    /// Whether an item is being renamed or moved to the Recycle Bin: the next waits for it.
    fn file_op_running(&self) -> bool {
        self.renaming.is_some() || self.trashing.is_some()
    }

    /// Closes the window if it was asked to close while an item was being renamed or moved
    /// to the Recycle Bin.
    fn close_if_asked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.renaming.is_none() && self.trashing.is_none() && self.close_after_file_op {
            self.close_after_file_op = false;
            self.close_window(window, cx);
        }
    }

    /// Closes the field without changing anything, and gives the keys back to the tree if
    /// `refocus` (Escape, or Enter on an unchanged name).
    fn end_edit(&mut self, refocus: bool, window: &mut Window, cx: &mut Context<Self>) {
        if refocus {
            self.tree_focus.focus(window, cx);
        }
        if let Some(tree) = &mut self.tree {
            tree.set_edit(None);
        }
        cx.notify();
    }

    /// Makes the item, or renames it, with the name typed. A name that cannot be used stays
    /// in the field with the reason under it; after a click elsewhere (`from_blur`) the field
    /// just closes, and only a changed, usable name is acted on.
    fn commit_edit(&mut self, from_blur: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        let Some(tree) = &mut self.tree else {
            return;
        };
        let Some(edit) = tree.edit.as_ref().filter(|edit| edit.op.is_none()) else {
            return;
        };
        let name = edit.field.read(cx).text(cx);
        let target = edit.target.clone();
        let unchanged = name == edit.initial;
        if unchanged && (from_blur || matches!(target, EditTarget::Rename { .. })) {
            self.end_edit(!from_blur, window, cx);
            return;
        }
        let mut problem = problem_for(tree, &target, &name);
        if let EditTarget::Rename { path, .. } = &target {
            // A rename still on its way to the disk (in another folder, in Notepad mode) or
            // an item on its way to the Recycle Bin finishes first. The field stays, for
            // Enter again in a moment.
            if self.file_op_running() {
                if from_blur {
                    self.end_edit(false, window, cx);
                }
                return;
            }
            let renamed = path.with_file_name(&name);
            // A save of the file would put it back under the old name, and a save as a new
            // file could be writing, or about to write after a question, to the new one.
            if self.saves_running.get() > 0 {
                problem = Some("保存が終わるまで、名前を変えられません。".into());
            }
            // A tab kept open for a file gone to the Recycle Bin would share its path with
            // the renamed file.
            if problem.is_none()
                && self.tabs.iter().any(|tab| {
                    tab.path
                        .as_deref()
                        .is_some_and(|file| is_within(file, &renamed) && !is_within(file, path))
                })
            {
                problem = Some("同じ名前のファイルをタブで開いています。".into());
            }
        }
        if let Some(problem) = problem {
            if from_blur {
                self.end_edit(false, window, cx);
            } else if let Some(edit) = self.tree.as_mut().and_then(|tree| tree.edit.as_mut()) {
                edit.problem = Some(problem);
                cx.notify();
            }
            return;
        }
        let Some(tree) = &mut self.tree else {
            return;
        };
        let root = tree.root().to_path_buf();
        self.file_op_serial += 1;
        let op = self.file_op_serial;
        if let Some(edit) = &mut tree.edit {
            edit.op = Some(op);
            edit.problem = None;
        }
        if let EditTarget::Rename { path, .. } = &target {
            self.renaming = Some((path.clone(), path.with_file_name(&name)));
        }
        let job_target = target.clone();
        let filter = self.file_filter.clone();
        let rules = self.listing_rules;
        cx.spawn_in(window, async move |this, cx| {
            let (path, result, listing) = cx
                .background_spawn(async move {
                    let (path, result) = match &job_target {
                        EditTarget::New { parent, kind } => {
                            let path = parent.join(&name);
                            let result = match kind {
                                EntryKind::File => file_ops::create_file(&path),
                                EntryKind::Dir => file_ops::create_dir(&path),
                            };
                            (path, result)
                        }
                        EditTarget::Rename { path, .. } => {
                            let renamed = path.with_file_name(&name);
                            let result = file_ops::rename(path, &renamed);
                            (renamed, result)
                        }
                    };
                    let listing = path
                        .parent()
                        .map(|parent| workspace::list_dir(&root, parent, &filter));
                    (path, result, listing)
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                let listing = listing.filter(|_| this.listing_rules == rules);
                this.finish_edit(op, target, path, result, listing, from_blur, window, cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// `listing` is the folder as read after the change, or `None` if it has to be read again,
    /// as other files are to be listed by now.
    #[allow(clippy::too_many_arguments)]
    fn finish_edit(
        &mut self,
        op: u64,
        target: EditTarget,
        path: PathBuf,
        result: io::Result<()>,
        listing: Option<io::Result<Vec<TreeEntry>>>,
        from_blur: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = file_label(&path);
        let parent = path.parent().map(Path::to_path_buf);
        // The tree may show another folder by now, in Notepad mode.
        let tree = self.tree.as_mut().filter(|tree| {
            parent
                .as_deref()
                .is_some_and(|parent| is_within(parent, tree.root()))
        });
        let mut visible = false;
        let mut still_open = false;
        let mut field_focused = false;
        let read_again = tree.is_some() && listing.is_none();
        if let Some(tree) = tree {
            if let (Some(parent), Some(Ok(entries))) = (&parent, listing) {
                tree.install(parent, entries);
            }
            still_open = tree.edit.as_ref().is_some_and(|edit| edit.op == Some(op));
            // The keys go back to the tree only from the field: Ctrl+P, say, may have taken
            // them while the change was on its way.
            field_focused = tree
                .edit
                .as_ref()
                .filter(|edit| edit.op == Some(op))
                .is_some_and(|edit| edit.field.read(cx).is_focused(window, cx));
            if result.is_ok() {
                if let EditTarget::Rename { path: old, .. } = &target {
                    tree.rebase(old, &path);
                }
                visible = if read_again {
                    let (EditTarget::New { kind, .. } | EditTarget::Rename { kind, .. }) = &target;
                    *kind == EntryKind::Dir || self.file_filter.shows(&path)
                } else {
                    (parent.as_deref()).is_some_and(|parent| tree.lists(parent, &path))
                };
                tree.select(path.clone());
                if still_open {
                    tree.set_edit(None);
                }
            }
        }
        if let Some(parent) = parent.filter(|_| read_again) {
            self.read_folder(parent, cx);
        }
        match result {
            Ok(()) => {
                match &target {
                    EditTarget::Rename { path: old, .. } => {
                        self.retarget_tabs(old, &path, window, cx);
                        self.read_moved_folders(&path, cx);
                        let change = if visible {
                            VaultChange::Moved(old, &path)
                        } else {
                            VaultChange::Removed(old)
                        };
                        self.patch_vault_files(change, cx);
                    }
                    EditTarget::New {
                        kind: EntryKind::File,
                        ..
                    } if visible => self.patch_vault_files(VaultChange::Added(&path), cx),
                    EditTarget::New { .. } => {}
                }
                if still_open && field_focused && !from_blur {
                    match &target {
                        // A new note opens, ready to write in.
                        EditTarget::New {
                            kind: EntryKind::File,
                            ..
                        } => {
                            self.open_paths(vec![path.clone()], window, cx);
                            self.close_sidebar_overlay(window, cx);
                        }
                        _ => self.tree_focus.focus(window, cx),
                    }
                }
                if !visible {
                    let kind = match &target {
                        EditTarget::New { kind, .. } | EditTarget::Rename { kind, .. } => *kind,
                    };
                    let why = if kind == EntryKind::File && !self.file_filter.shows(&path) {
                        "は表示する種類のファイルではないため、ツリーに表示しません。"
                    } else {
                        "は.gitignoreに書かれているか、ピリオドで始まるため、ツリーに表示しません。"
                    };
                    self.show_notice(Notice::info(format!("「{name}」{why}")), cx);
                }
            }
            Err(error) => {
                let (problem, notice) = edit_error(&target, &name, &error);
                let edit = self
                    .tree
                    .as_mut()
                    .and_then(|tree| tree.edit.as_mut())
                    .filter(|edit| edit.op == Some(op));
                match edit {
                    Some(edit) if !from_blur => {
                        edit.op = None;
                        edit.problem = Some(problem.into());
                        if field_focused {
                            let field = edit.field.clone();
                            field.update(cx, |field, cx| field.focus(window, cx));
                        }
                    }
                    _ => {
                        if still_open && let Some(tree) = &mut self.tree {
                            tree.set_edit(None);
                        }
                        self.show_notice(Notice::error(notice), cx);
                    }
                }
            }
        }
        if matches!(target, EditTarget::Rename { .. }) {
            self.renaming = None;
            self.close_if_asked(window, cx);
        }
        cx.notify();
    }

    /// Tabs showing a file at or inside `old`, renamed to `new`, take the new path, unsaved
    /// changes and all.
    fn retarget_tabs(
        &mut self,
        old: &Path,
        new: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut moved = false;
        for tab in &mut self.tabs {
            let Some(path) = tab.path.as_deref() else {
                continue;
            };
            let Some(renamed) = rebase(path, old, new) else {
                continue;
            };
            let markdown = is_markdown(&renamed);
            if markdown != is_markdown(path)
                && let Some(editor) = tab.editor()
            {
                editor.update(cx, |editor, cx| editor.set_markdown(markdown, cx));
            }
            tab.set_path(renamed, window, cx);
            moved = true;
        }
        for closed in &mut self.closed_tabs {
            if let Some(renamed) = rebase(closed, old, new) {
                *closed = renamed;
            }
        }
        if let Some(dir) = self
            .last_dir
            .as_deref()
            .and_then(|dir| rebase(dir, old, new))
        {
            self.last_dir = Some(dir);
        }
        if moved {
            self.save_session_now(cx);
        }
    }

    /// Delete: asks before moving an item to the Recycle Bin.
    pub(super) fn ask_to_trash(
        &mut self,
        path: PathBuf,
        kind: EntryKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.closing || self.file_op_running() || window.has_active_prompt() {
            return;
        }
        let name = file_label(&path);
        if self.refuse_trash_while_saving(cx) {
            return;
        }
        let message = match kind {
            EntryKind::File => format!("「{name}」をごみ箱へ移しますか？"),
            EntryKind::Dir => format!("フォルダ「{name}」を、中身ごとごみ箱へ移しますか？"),
        };
        let unsaved = self.tabs.iter().any(|tab| {
            tab.dirty
                && tab
                    .path
                    .as_deref()
                    .is_some_and(|file| is_within(file, &path))
        });
        // The tree leaves files of other kinds out, so what goes along may be more than it
        // shows.
        let hidden = kind == EntryKind::Dir && self.file_filter.is_partial();
        let detail = [
            hidden.then_some("ツリーに表示していないファイルがあれば、一緒に移します。"),
            unsaved.then_some("未保存の変更があるタブは、閉じずに残します。"),
        ]
        .into_iter()
        .flatten()
        .collect::<String>();
        let answer = window.prompt(
            PromptLevel::Warning,
            &message,
            (!detail.is_empty()).then_some(detail.as_str()),
            &[
                // Not the recommended answer, so Enter starts on cancel: Delete pressed by
                // mistake and then Enter moves nothing.
                PromptButton::Other("ごみ箱へ移す".into()),
                PromptButton::Cancel("キャンセル".into()),
            ],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if matches!(answer.await, Ok(0)) {
                this.update_in(cx, |this, window, cx| this.trash(path, window, cx))
                    .ok();
            }
        })
        .detach();
    }

    /// A save writing a file at or inside the item would make it again, or fail, and a save
    /// as a new file does not say where it writes until it is done; the item waits for any
    /// save under way.
    fn refuse_trash_while_saving(&mut self, cx: &mut Context<Self>) -> bool {
        if self.saves_running.get() == 0 {
            return false;
        }
        self.show_notice(
            Notice::error("保存が終わるまで、ごみ箱へ移せません。".to_string()),
            cx,
        );
        true
    }

    fn trash(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        // The window may have begun to close, or a save to write, while the question was up.
        if self.closing || self.file_op_running() || self.refuse_trash_while_saving(cx) {
            return;
        }
        self.trashing = Some(path.clone());
        let root = self.tree.as_ref().map(|tree| tree.root().to_path_buf());
        // Tabs with nothing unsaved close once their file is in the Recycle Bin, but only if
        // the file is found to hold their text just before: another program may have changed
        // it unnoticed, and then the tab has the only copy of what it shows.
        let clean: Vec<(Shown, PathBuf, Option<FileStamp>)> = self
            .tabs
            .iter()
            .filter(|tab| !tab.dirty && tab.editor().is_some())
            .filter_map(|tab| {
                let file = tab.path.as_deref().filter(|file| is_within(file, &path))?;
                Some((
                    (tab.id.clone(), tab.generation),
                    file.to_path_buf(),
                    tab.disk,
                ))
            })
            .collect();
        let target = path.clone();
        let filter = self.file_filter.clone();
        let rules = self.listing_rules;
        cx.spawn_in(window, async move |this, cx| {
            let (result, listing, checked) = cx
                .background_spawn(async move {
                    // Whether each file was found to hold its tab's text; a file that could
                    // not be read, or has no known state, is left out.
                    let checked: HashMap<Shown, bool> = clean
                        .into_iter()
                        .filter_map(|(shown, file, stamp)| {
                            let state = document::verify(&file, &stamp?).ok()?;
                            Some((shown, matches!(state, DiskState::Same(_))))
                        })
                        .collect();
                    let result = file_ops::move_to_recycle_bin(&target);
                    let listing = root
                        .zip(target.parent())
                        .map(|(root, parent)| workspace::list_dir(&root, parent, &filter));
                    (result, listing, checked)
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                let listing = listing.filter(|_| this.listing_rules == rules);
                this.finish_trash(path, result, listing, checked, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// For `listing`, see `finish_edit`.
    fn finish_trash(
        &mut self,
        path: PathBuf,
        result: Result<(), TrashError>,
        listing: Option<io::Result<Vec<TreeEntry>>>,
        checked: HashMap<Shown, bool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.trashing = None;
        let name = file_label(&path);
        let gone = matches!(result, Ok(()) | Err(TrashError::DeletedForGood));
        let tree_focused = self.tree_focus.is_focused(window);
        let mut read_again = None;
        if let Some(tree) = &mut self.tree {
            let row = tree.row_index(&path);
            if let Some(parent) = path.parent()
                && is_within(parent, tree.root())
            {
                match listing {
                    Some(Ok(entries)) => tree.install(parent, entries),
                    Some(Err(_)) => {}
                    None => read_again = Some(parent.to_path_buf()),
                }
            }
            if gone {
                tree.forget(&path);
                if let Some(row) = row {
                    tree.select_near(row);
                }
            }
        }
        if let Some(parent) = read_again {
            self.read_folder(parent, cx);
        }
        let mut kept_changed = false;
        if gone {
            let for_good = matches!(result, Err(TrashError::DeletedForGood));
            kept_changed = self.drop_trashed_tabs(&path, &checked, for_good, window, cx);
            self.patch_vault_files(VaultChange::Removed(&path), cx);
            // Closing a tab hands the keys to the text; they were in the tree.
            if tree_focused && self.sidebar_shown(window) {
                self.tree_focus.focus(window, cx);
            }
        }
        match result {
            Ok(()) => {
                // The question said that tabs with unsaved changes stay; a tab with nothing
                // unsaved that stays as well, its file having changed, is told of here.
                let notice = if kept_changed {
                    format!(
                        "「{name}」をごみ箱へ移しました。ほかのアプリによる変更があったタブは残しました。"
                    )
                } else {
                    format!("「{name}」をごみ箱へ移しました。")
                };
                self.show_notice(Notice::info(notice), cx);
            }
            Err(TrashError::DeletedForGood) => self.show_notice(
                Notice::error(format!(
                    "「{name}」はごみ箱に入らず削除されたため、タブは閉じずに残しました。"
                )),
                cx,
            ),
            Err(TrashError::NotRecyclable) => self.show_notice(
                Notice::error(format!(
                    "「{name}」はごみ箱を使えない場所にあるため、移しませんでした。"
                )),
                cx,
            ),
            Err(TrashError::Failed(error)) => {
                eprintln!("memoR: could not move {path:?} to the Recycle Bin: {error}");
                // The shell may have moved part of a folder, or the whole of it without
                // saying so: the tabs are checked against the disk, as when the window comes
                // back to the front, before the window may close.
                self.check_files(window, cx);
                self.show_notice(
                    Notice::error(format!("「{name}」をごみ箱へ移せませんでした。")),
                    cx,
                );
            }
        }
        self.close_if_asked(window, cx);
        cx.notify();
    }

    /// Tabs showing a file that went with the item at `path`: those with nothing unsaved
    /// close, as the Recycle Bin keeps the file; the others stay, their text now the only
    /// copy of the changes (see `disk`). A tab with text closes only if its file was found
    /// to hold that text just before (`checked` says true), and none does when the shell
    /// deleted the item for good (`for_good`). Tabs not read yet have no text and close.
    /// Returns whether a tab with nothing unsaved stayed because its file had changed.
    fn drop_trashed_tabs(
        &mut self,
        path: &Path,
        checked: &HashMap<Shown, bool>,
        for_good: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut closing = Vec::new();
        let mut marked = false;
        let mut kept_changed = false;
        for index in 0..self.tabs.len() {
            if !(self.tabs[index].path.as_deref()).is_some_and(|file| is_within(file, path)) {
                continue;
            }
            self.finish_composing(index, window, cx);
            let tab = &mut self.tabs[index];
            let loaded = tab.editor().is_some();
            let check = checked.get(&(tab.id.clone(), tab.generation)).copied();
            let unsaved = tab.dirty || matches!(tab.body, Body::Unreadable);
            let only_copy = unsaved || (loaded && (for_good || check != Some(true)));
            kept_changed |= only_copy && !unsaved && !for_good && check == Some(false);
            if only_copy {
                if tab.external != Some(External::Missing) {
                    tab.external = Some(External::Missing);
                    marked |= tab.keep_as_only_copy(cx);
                }
            } else {
                closing.push(tab.id.clone());
            }
        }
        if closing.is_empty() {
            if marked {
                self.save_session_now(cx);
            }
            return kept_changed;
        }
        // Unlike closing the last tab by hand, this leaves the window open.
        if closing.len() == self.tabs.len() {
            self.push_untitled(window, cx);
        }
        for id in closing {
            if let Some(index) = self.index_of(&id) {
                self.tabs.remove(index);
                if index < self.active || self.active >= self.tabs.len() {
                    self.active = self.active.saturating_sub(1);
                }
            }
        }
        self.activate(self.active, window, cx);
        self.save_session_now(cx);
        kept_changed
    }

    /// Keeps the list of the Vault's files for Ctrl+P and the Vault search in step with a
    /// change made here, until the next scan.
    fn patch_vault_files(&mut self, change: VaultChange, cx: &mut Context<Self>) {
        let Some(root) = self.vault_root.clone() else {
            return;
        };
        // A scan still running may have read the Vault before the change; one started now
        // reads it after.
        if self.vault_scan.is_some() {
            self.scan_vault(root.clone(), cx);
        }
        let Some(files) = &self.vault_files else {
            return;
        };
        let relative = |path: &Path| -> Option<String> {
            let relative = path.strip_prefix(&root).ok()?;
            Some(relative.to_string_lossy().replace('\\', "/"))
        };
        let change = match change {
            VaultChange::Added(path) => FileChange::Added(relative(path)),
            VaultChange::Moved(from, to) => FileChange::Moved(relative(from), relative(to)),
            VaultChange::Removed(path) => FileChange::Removed(relative(path)),
        };
        let files = Arc::new(patch_files(files, change));
        self.share_vault_files(files, cx);
    }
}

/// A change to the Ctrl+P list, by path relative to the Vault with `/`. `None` for a path
/// outside the Vault.
enum FileChange {
    Added(Option<String>),
    Moved(Option<String>, Option<String>),
    Removed(Option<String>),
}

/// The Ctrl+P list after `change`. A moved or removed folder takes the files in it along.
fn patch_files(files: &[String], change: FileChange) -> Vec<String> {
    let within = |file: &str, item: &str| {
        let (file, item) = (file.to_lowercase(), item.to_lowercase());
        file == item
            || file
                .strip_prefix(&item)
                .is_some_and(|rest| rest.starts_with('/'))
    };
    match change {
        FileChange::Added(Some(path)) => {
            let mut files = files.to_vec();
            if !files.iter().any(|file| file.eq_ignore_ascii_case(&path)) {
                files.push(path);
            }
            files
        }
        FileChange::Moved(Some(from), to) => files
            .iter()
            .filter_map(|file| {
                if !within(file, &from) {
                    return Some(file.clone());
                }
                // By component, as the two may differ in case.
                let to = to.as_ref()?;
                let rest: Vec<&str> = file.split('/').skip(from.split('/').count()).collect();
                Some(if rest.is_empty() {
                    to.clone()
                } else {
                    format!("{to}/{}", rest.join("/"))
                })
            })
            .collect(),
        FileChange::Removed(Some(path)) => files
            .iter()
            .filter(|file| !within(file, &path))
            .cloned()
            .collect(),
        FileChange::Added(None) | FileChange::Moved(None, _) | FileChange::Removed(None) => {
            files.to_vec()
        }
    }
}

/// Why `name` cannot be used for the item being made or renamed, if it cannot.
fn problem_for(tree: &Tree, target: &EditTarget, name: &str) -> Option<SharedString> {
    if let Err(problem) = file_ops::check_name(name) {
        return Some(match problem {
            NameProblem::Empty => "名前を入力してください。".into(),
            NameProblem::ControlCharacter => "改行やタブなどの制御文字は使えません。".into(),
            NameProblem::BadCharacter => {
                format!("次の文字は名前に使えません: {BAD_CHARACTERS}").into()
            }
            NameProblem::BadEnding => "名前の最後に空白やピリオドは使えません。".into(),
            NameProblem::Reserved => "Windowsが予約している名前のため、使えません。".into(),
            NameProblem::TooLong => "名前が長すぎます。".into(),
        });
    }
    let (parent, own) = match target {
        EditTarget::New { parent, .. } => (parent.as_path(), None),
        // A change of case only renames the item itself.
        EditTarget::Rename { path, .. } => (path.parent()?, Some(file_label(path).to_lowercase())),
    };
    let wanted = name.to_lowercase();
    let taken = tree.names_in(parent).is_some_and(|names| {
        names
            .iter()
            .any(|taken| *taken == wanted && Some(taken) != own.as_ref())
    });
    taken.then(|| TAKEN.into())
}

/// What to say when making or renaming failed: under the field, and in the status bar when
/// the field has closed.
fn edit_error(target: &EditTarget, name: &str, error: &io::Error) -> (&'static str, String) {
    // ERROR_SHARING_VIOLATION and ERROR_LOCK_VIOLATION.
    let in_use = matches!(error.raw_os_error(), Some(32 | 33));
    let denied = error.kind() == io::ErrorKind::PermissionDenied;
    match target {
        EditTarget::New { .. } if error.kind() == io::ErrorKind::AlreadyExists => (
            TAKEN,
            format!("「{name}」がすでにあるため、作れませんでした。"),
        ),
        EditTarget::New { .. } => (
            "作れませんでした。",
            format!("「{name}」を作れませんでした。"),
        ),
        EditTarget::Rename { .. } if error.kind() == io::ErrorKind::AlreadyExists => (
            TAKEN,
            format!("「{name}」がすでにあるため、名前を変えられませんでした。"),
        ),
        EditTarget::Rename { path, .. } if in_use => (
            "ほかのアプリが使っているため、名前を変えられませんでした。",
            format!(
                "「{}」はほかのアプリが使っているため、名前を変えられませんでした。",
                file_label(path)
            ),
        ),
        // A file open in another program inside a folder also refuses the folder's rename
        // this way, so the message names both causes.
        EditTarget::Rename { path, .. } if denied => (
            "ほかのアプリが使っているか、権限がないため、名前を変えられませんでした。",
            format!(
                "「{}」はほかのアプリが使っているか、権限がないため、名前を変えられませんでした。",
                file_label(path)
            ),
        ),
        EditTarget::Rename { path, .. } => (
            "名前を変えられませんでした。",
            format!("「{}」の名前を変えられませんでした。", file_label(path)),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn the_quick_open_list_follows_changes_made_from_the_tree() {
        let list = files(&["notes/a.md", "notes/sub/b.md", "notes2/c.md", "top.md"]);
        let moved = patch_files(
            &list,
            FileChange::Moved(Some("Notes".into()), Some("メモ".into())),
        );
        assert_eq!(
            moved,
            files(&["メモ/a.md", "メモ/sub/b.md", "notes2/c.md", "top.md"])
        );
        let removed = patch_files(&list, FileChange::Removed(Some("notes/sub".into())));
        assert_eq!(removed, files(&["notes/a.md", "notes2/c.md", "top.md"]));
        let hidden = patch_files(&list, FileChange::Moved(Some("top.md".into()), None));
        assert_eq!(
            hidden,
            files(&["notes/a.md", "notes/sub/b.md", "notes2/c.md"])
        );
        let added = patch_files(&list, FileChange::Added(Some("new.md".into())));
        assert_eq!(added.last().map(String::as_str), Some("new.md"));
        assert_eq!(patch_files(&list, FileChange::Removed(None)), list);
    }
}
