//! The menu that opens from the tree: a right click on an item or between the items, or
//! Shift+F10 and the menu key while the tree has the focus. A right click on a tab opens the
//! same kind of menu with the tab's own items.

use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Pixels,
    Point, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window, anchored,
    div, point, prelude::FluentBuilder, px,
};

use super::MemorWindow;
use super::title_bar;
use crate::theme::{color, size, text};
use crate::workspace::EntryKind;

/// The item the menu was opened on.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct MenuTarget {
    pub(super) path: PathBuf,
    pub(super) kind: EntryKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MenuAction {
    NewNote,
    NewFolder,
    Rename,
    Trash,
    CloseTab,
    CloseOtherTabs,
    CloseTabsToTheRight,
    CopyPath,
    Reveal,
}

impl MenuAction {
    fn label(self) -> &'static str {
        match self {
            MenuAction::NewNote => "新しいノート",
            MenuAction::NewFolder => "新しいフォルダ",
            MenuAction::Rename => "名前の変更",
            MenuAction::Trash => "ごみ箱へ移動",
            MenuAction::CloseTab => "タブを閉じる",
            MenuAction::CloseOtherTabs => "ほかのタブを閉じる",
            MenuAction::CloseTabsToTheRight => "右側のタブを閉じる",
            MenuAction::CopyPath => "パスをコピー",
            MenuAction::Reveal => "エクスプローラーで表示",
        }
    }

    /// The key that does the same where the menu opened.
    fn key(self) -> Option<&'static str> {
        match self {
            MenuAction::Rename => Some("F2"),
            MenuAction::Trash => Some("Delete"),
            MenuAction::CloseTab => Some("Ctrl+W"),
            _ => None,
        }
    }
}

/// What the tree's menu offers, in groups with a line between them: making items always, and
/// the rest on an item.
fn tree_groups(on_item: bool) -> Vec<Vec<MenuAction>> {
    let mut groups = vec![vec![MenuAction::NewNote, MenuAction::NewFolder]];
    if on_item {
        groups.push(vec![MenuAction::CopyPath, MenuAction::Reveal]);
        groups.push(vec![MenuAction::Rename]);
        // By itself, so a click meant for the name does not land on it.
        groups.push(vec![MenuAction::Trash]);
    }
    groups
}

/// What the menu of the tab at `index` offers: only what has something to act on.
fn tab_groups(index: usize, tabs: usize, has_file: bool) -> Vec<Vec<MenuAction>> {
    let mut close = vec![MenuAction::CloseTab];
    if tabs > 1 {
        close.push(MenuAction::CloseOtherTabs);
    }
    if index + 1 < tabs {
        close.push(MenuAction::CloseTabsToTheRight);
    }
    let mut groups = vec![close];
    if has_file {
        groups.push(vec![MenuAction::CopyPath, MenuAction::Reveal]);
    }
    groups
}

pub(super) enum TreeMenuEvent {
    Picked(MenuAction),
    Dismissed,
}

pub(super) struct TreeMenu {
    focus: FocusHandle,
    actions: Vec<MenuAction>,
    /// The first rows of the groups after the first, each with a line above it.
    group_starts: Vec<usize>,
    /// The row Enter picks. A menu opened with the mouse starts with none, as in Windows.
    selected: Option<usize>,
    /// Where the menu's top-left corner goes, in window coordinates.
    position: Point<Pixels>,
    _blur: Subscription,
}

impl EventEmitter<TreeMenuEvent> for TreeMenu {}

impl Focusable for TreeMenu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TreeMenu {
    fn new(
        groups: Vec<Vec<MenuAction>>,
        position: Point<Pixels>,
        from_keys: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let group_starts = (groups.iter())
            .scan(0, |next, group| {
                *next += group.len();
                Some(*next)
            })
            .collect();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        // Focus moving elsewhere (a shortcut, a click in the editor) closes it.
        let blur = cx.on_blur(&focus, window, |_, _, cx| cx.emit(TreeMenuEvent::Dismissed));
        Self {
            focus,
            actions: groups.concat(),
            group_starts,
            selected: from_keys.then_some(0),
            position,
            _blur: blur,
        }
    }

    /// Whether the menu is on an item, rather than on the whole tree.
    pub(super) fn on_item(&self) -> bool {
        self.actions.contains(&MenuAction::Rename)
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = self.actions.len();
        // Past either end it comes round to the other, as in Windows menus.
        self.selected = Some(match self.selected {
            None if forward => 0,
            None => count - 1,
            Some(at) if forward => (at + 1) % count,
            Some(at) => (at + count - 1) % count,
        });
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = &keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform {
            return;
        }
        match keystroke.key.as_str() {
            "up" => self.step(false, cx),
            "down" => self.step(true, cx),
            "home" => {
                self.selected = Some(0);
                cx.notify();
            }
            "end" => {
                self.selected = Some(self.actions.len() - 1);
                cx.notify();
            }
            "enter" | "space" => {
                if let Some(action) = self.selected.map(|at| self.actions[at]) {
                    cx.emit(TreeMenuEvent::Picked(action));
                }
            }
            // Shift+F10 again, or the menu key, closes it as it opened it.
            "escape" | "menu" | "f10" => cx.emit(TreeMenuEvent::Dismissed),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn row(&self, at: usize, action: MenuAction, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id(action.label())
            .h(size::MENU_ROW_HEIGHT)
            .px(size::MENU_ROW_PADDING_X)
            .flex()
            .items_center()
            .justify_between()
            .gap(size::MENU_CHECK_GAP)
            .rounded(size::BUTTON_RADIUS)
            .cursor_pointer()
            .when(self.selected == Some(at), |row| {
                row.bg(color::selected_bg())
            })
            // The pointer moves the highlight, so only one row is lit: the one Enter picks.
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered && this.selected != Some(at) {
                    this.selected = Some(at);
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(TreeMenuEvent::Picked(action))))
            .child(action.label())
            .children(action.key().map(|key| {
                // Brighter on the lit row, so it stays as easy to read as on the others.
                let lit = self.selected == Some(at);
                div()
                    .text_size(text::UI_SMALL)
                    .text_color(if lit {
                        color::text_secondary()
                    } else {
                        color::text_muted()
                    })
                    .child(key)
            }))
            .into_any_element()
    }
}

impl Render for TreeMenu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        for (at, action) in self.actions.clone().into_iter().enumerate() {
            if self.group_starts.contains(&at) {
                rows.push(
                    div()
                        .h(size::BORDER)
                        .my(size::MENU_PADDING)
                        .bg(color::popup_border())
                        .into_any_element(),
                );
            }
            rows.push(self.row(at, action, cx));
        }
        // A transparent layer over the window; a press outside the menu closes it.
        div()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(TreeMenuEvent::Dismissed)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|_, _, _, cx| cx.emit(TreeMenuEvent::Dismissed)),
            )
            .child(title_bar::over_layer())
            .child(
                anchored()
                    .position(self.position)
                    .snap_to_window_with_margin(px(4.))
                    .child(
                        div()
                            .track_focus(&self.focus)
                            .on_key_down(cx.listener(Self::on_key_down))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                            .w(size::TREE_MENU_WIDTH)
                            .p(size::MENU_PADDING)
                            .flex()
                            .flex_col()
                            .bg(color::popup_bg())
                            .border_1()
                            .border_color(color::popup_border())
                            .rounded(size::MENU_RADIUS)
                            .text_size(text::UI)
                            .text_color(color::text())
                            .children(rows),
                    ),
            )
    }
}

impl MemorWindow {
    /// Opens the tree's menu at `position`, on `target` or, with none, on the whole tree.
    /// The item becomes the one the keys act on, and the keys come back to the tree when the
    /// menu closes.
    pub(super) fn open_tree_menu(
        &mut self,
        target: Option<MenuTarget>,
        position: Point<Pixels>,
        from_keys: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_prompt() {
            return;
        }
        if let (Some(tree), Some(target)) = (&mut self.tree, &target) {
            tree.select(target.path.clone());
        }
        self.tree_focus.focus(window, cx);
        let on_item = target.is_some();
        let view =
            cx.new(|cx| TreeMenu::new(tree_groups(on_item), position, from_keys, window, cx));
        let subscription =
            cx.subscribe_in(
                &view,
                window,
                move |this, _, event, window, cx| match *event {
                    TreeMenuEvent::Picked(action) => {
                        this.close_tree_menu(window, cx);
                        this.run_tree_action(action, target.clone(), window, cx);
                    }
                    TreeMenuEvent::Dismissed => this.close_tree_menu(window, cx),
                },
            );
        self.tree_menu = Some((view, subscription));
        cx.notify();
    }

    fn close_tree_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((view, _)) = self.tree_menu.take() else {
            return;
        };
        // Give the keys back to the tree, unless something else has taken them.
        let moved_on = window.focused(cx).is_some() && !view.read(cx).focus.is_focused(window);
        if !moved_on && self.sidebar_shown(window) {
            self.tree_focus.focus(window, cx);
        }
        cx.notify();
    }

    /// Opens the menu of the tab at `index`, which is selected first, so it is plain which
    /// tab the menu acts on.
    pub(super) fn open_tab_menu(
        &mut self,
        index: usize,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_prompt() || index >= self.tabs.len() {
            return;
        }
        self.select_tab(index, window, cx);
        let tab = &self.tabs[index];
        let id = tab.id.clone();
        // Below the bar, so the menu leaves the tab's name in view.
        let position = point(position.x, position.y.max(size::TAB_BAR_HEIGHT));
        let groups = tab_groups(index, self.tabs.len(), tab.path.is_some());
        let view = cx.new(|cx| TreeMenu::new(groups, position, false, window, cx));
        let subscription = cx.subscribe_in(&view, window, move |this, _, event, window, cx| {
            this.close_tab_menu(window, cx);
            let TreeMenuEvent::Picked(action) = *event else {
                return;
            };
            let Some(index) = this.index_of(&id) else {
                return;
            };
            match action {
                MenuAction::CloseTab => this.request_close_tab(index, window, cx),
                MenuAction::CloseOtherTabs => this.close_tabs(|at| at != index, window, cx),
                MenuAction::CloseTabsToTheRight => this.close_tabs(|at| at > index, window, cx),
                _ => {
                    // Read now: a save under another name may have ended since.
                    let path = this.tabs[index].path.clone();
                    this.run_path_action(action, path.as_deref(), cx);
                }
            }
        });
        self.tab_menu = Some((view, subscription));
        cx.notify();
    }

    fn close_tab_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((view, _)) = self.tab_menu.take() else {
            return;
        };
        if window.focused(cx).is_none() || view.read(cx).focus.is_focused(window) {
            self.focus_active(window, cx);
        }
        cx.notify();
    }

    fn run_path_action(&mut self, action: MenuAction, path: Option<&Path>, cx: &mut Context<Self>) {
        let Some(path) = path else {
            return;
        };
        match action {
            MenuAction::CopyPath => {
                cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string()));
                self.show_brief_notice("パスをコピーしました。", cx);
            }
            MenuAction::Reveal => cx.reveal_path(path),
            _ => {}
        }
    }

    fn run_tree_action(
        &mut self,
        action: MenuAction,
        target: Option<MenuTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (action, target) {
            (MenuAction::NewNote | MenuAction::NewFolder, target) => {
                let kind = if action == MenuAction::NewNote {
                    EntryKind::File
                } else {
                    EntryKind::Dir
                };
                // Inside the folder the menu is on, beside the file, or at the top.
                let parent = match target {
                    Some(MenuTarget {
                        path,
                        kind: EntryKind::Dir,
                    }) => Some(path),
                    Some(MenuTarget { path, .. }) => path.parent().map(PathBuf::from),
                    None => self.tree.as_ref().map(|tree| tree.root().to_path_buf()),
                };
                if let Some(parent) = parent {
                    self.start_new(kind, parent, window, cx);
                }
            }
            (MenuAction::Rename, Some(target)) => {
                self.start_rename(target.path, target.kind, window, cx)
            }
            (MenuAction::Trash, Some(target)) => {
                self.ask_to_trash(target.path, target.kind, window, cx)
            }
            (action, target) => {
                self.run_path_action(action, target.as_ref().map(|t| t.path.as_path()), cx)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_can_be_renamed_and_trashed_and_the_tree_only_added_to() {
        use MenuAction::*;
        assert_eq!(tree_groups(false), [[NewNote, NewFolder]]);
        assert_eq!(
            tree_groups(true),
            [
                vec![NewNote, NewFolder],
                vec![CopyPath, Reveal],
                vec![Rename],
                vec![Trash]
            ]
        );
    }

    #[test]
    fn a_tab_menu_offers_only_what_has_something_to_act_on() {
        use MenuAction::*;
        assert_eq!(tab_groups(0, 1, false), [vec![CloseTab]]);
        assert_eq!(
            tab_groups(0, 2, true),
            [
                vec![CloseTab, CloseOtherTabs, CloseTabsToTheRight],
                vec![CopyPath, Reveal]
            ]
        );
        assert_eq!(tab_groups(1, 2, false), [vec![CloseTab, CloseOtherTabs]]);
    }
}
