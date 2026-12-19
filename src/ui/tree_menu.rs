//! The menu that opens from the tree: a right click on an item or between the items, or
//! Shift+F10 and the menu key while the tree has the focus.

use std::path::PathBuf;

use gpui::{
    AnyElement, App, AppContext as _, Context, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Pixels,
    Point, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window, anchored,
    div, prelude::FluentBuilder, px,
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
pub(super) enum TreeAction {
    NewNote,
    NewFolder,
    Rename,
    Trash,
}

impl TreeAction {
    fn label(self) -> &'static str {
        match self {
            TreeAction::NewNote => "新しいノート",
            TreeAction::NewFolder => "新しいフォルダ",
            TreeAction::Rename => "名前の変更",
            TreeAction::Trash => "ごみ箱へ移動",
        }
    }

    /// The key that does the same in the tree.
    fn key(self) -> Option<&'static str> {
        match self {
            TreeAction::Rename => Some("F2"),
            TreeAction::Trash => Some("Delete"),
            TreeAction::NewNote | TreeAction::NewFolder => None,
        }
    }
}

/// What the menu offers: making items always, and renaming and trashing on an item.
fn actions(on_item: bool) -> Vec<TreeAction> {
    let mut actions = vec![TreeAction::NewNote, TreeAction::NewFolder];
    if on_item {
        actions.extend([TreeAction::Rename, TreeAction::Trash]);
    }
    actions
}

pub(super) enum TreeMenuEvent {
    Picked(TreeAction),
    Dismissed,
}

pub(super) struct TreeMenu {
    focus: FocusHandle,
    actions: Vec<TreeAction>,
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
        on_item: bool,
        position: Point<Pixels>,
        from_keys: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        // Focus moving elsewhere (a shortcut, a click in the editor) closes it.
        let blur = cx.on_blur(&focus, window, |_, _, cx| cx.emit(TreeMenuEvent::Dismissed));
        Self {
            focus,
            actions: actions(on_item),
            selected: from_keys.then_some(0),
            position,
            _blur: blur,
        }
    }

    /// Whether the menu is on an item, rather than on the whole tree.
    pub(super) fn on_item(&self) -> bool {
        self.actions.contains(&TreeAction::Rename)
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

    fn row(&self, at: usize, action: TreeAction, cx: &mut Context<Self>) -> AnyElement {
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
            // Making items apart from changing the one the menu is on.
            if action == TreeAction::Rename {
                rows.push(
                    div()
                        .h(size::BORDER)
                        .my(size::MENU_PADDING)
                        .bg(color::border())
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
                            .bg(color::chrome_bg())
                            .border_1()
                            .border_color(color::menu_border())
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
        let view = cx.new(|cx| TreeMenu::new(on_item, position, from_keys, window, cx));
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

    fn run_tree_action(
        &mut self,
        action: TreeAction,
        target: Option<MenuTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (action, target) {
            (TreeAction::NewNote | TreeAction::NewFolder, target) => {
                let kind = if action == TreeAction::NewNote {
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
            (TreeAction::Rename, Some(target)) => {
                self.start_rename(target.path, target.kind, window, cx)
            }
            (TreeAction::Trash, Some(target)) => {
                self.ask_to_trash(target.path, target.kind, window, cx)
            }
            (TreeAction::Rename | TreeAction::Trash, None) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_can_be_renamed_and_trashed_and_the_tree_only_added_to() {
        assert_eq!(actions(false), [TreeAction::NewNote, TreeAction::NewFolder]);
        assert_eq!(
            actions(true),
            [
                TreeAction::NewNote,
                TreeAction::NewFolder,
                TreeAction::Rename,
                TreeAction::Trash
            ]
        );
    }
}
