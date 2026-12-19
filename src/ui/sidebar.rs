//! Toggleable left sidebar: a header with the folder name, then the file tree or a message.

use std::rc::Rc;

use gpui::{
    AnyElement, App, IntoElement, ParentElement as _, RenderOnce, Rgba, SharedString, Styled as _,
    Window, div, prelude::FluentBuilder,
};

use super::icon;
use super::tab_bar::{ClickHandler, icon_button, sidebar_toggle_icon};
use super::title_bar::{self, drag_area};
use crate::assets::icon::VAULT;
use crate::theme::{color, size, text};

#[derive(IntoElement)]
pub struct Sidebar {
    title: Option<SharedString>,
    /// Shown when there is nothing to list. Each phrase wraps as a unit, so Japanese text
    /// breaks between phrases instead of in the middle of a word.
    empty_message: Vec<SharedString>,
    body: Option<AnyElement>,
    on_toggle: Option<ClickHandler>,
    /// The tree shows the Vault, so the header marks its name as the Vault's.
    vault: bool,
    /// The scrim of the dialog or box open over the window, which dims the toggle.
    dim: Option<Rgba>,
}

impl Sidebar {
    pub fn new(
        title: Option<SharedString>,
        empty_message: impl IntoIterator<Item = impl Into<SharedString>>,
    ) -> Self {
        Self {
            title,
            empty_message: empty_message.into_iter().map(Into::into).collect(),
            body: None,
            on_toggle: None,
            vault: false,
            dim: None,
        }
    }

    /// Dims the toggle under `scrim` while a dialog or box is open (see [`title_bar::dim`]).
    pub fn dimmed(mut self, scrim: Option<Rgba>) -> Self {
        self.dim = scrim;
        self
    }

    pub fn vault(mut self, vault: bool) -> Self {
        self.vault = vault;
        self
    }

    /// Shown instead of the message.
    pub fn body(mut self, body: AnyElement) -> Self {
        self.body = Some(body);
        self
    }

    /// The header keeps the toggle at the window's top-left corner, where the tab bar
    /// shows it while the sidebar is closed.
    pub fn on_toggle(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Sidebar {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let rest = title_bar::under_scrim(title_bar::icon_color(window), self.dim);
        div()
            .flex_none()
            .w(size::SIDEBAR_WIDTH)
            .h_full()
            .flex()
            .flex_col()
            .bg(color::chrome_bg())
            .border_r_1()
            .border_color(color::border())
            .text_size(text::UI)
            .child(
                div()
                    .flex_none()
                    .h(size::TAB_BAR_HEIGHT)
                    .px_1()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_color(color::text_muted())
                    .when_some(self.on_toggle, |header, on_toggle| {
                        header.child(icon_button(
                            "toggle-sidebar",
                            sidebar_toggle_icon(),
                            rest,
                            "サイドバーを閉じる（Ctrl+B）",
                            on_toggle,
                        ))
                    })
                    .child(
                        // The name, with the Vault mark, set apart from the toggle so the
                        // mark does not read as a second button. The header is part of the
                        // title bar, so the name's room moves the window.
                        drag_area("sidebar-drag")
                            .flex_1()
                            .min_w_0()
                            .pl_2()
                            .flex()
                            .items_center()
                            .gap(size::TREE_ICON_GAP)
                            .when(self.vault, |name| {
                                name.child(icon(VAULT, size::ICON).text_color(color::text_muted()))
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(color::text_secondary())
                                    .children(self.title),
                            ),
                    ),
            )
            .map(|sidebar| match self.body {
                Some(body) => sidebar.child(div().flex_1().min_h_0().child(body)),
                None => sidebar.child(
                    div()
                        .flex_1()
                        .px_4()
                        // Line up with the first line of the editor.
                        .pt(size::EDITOR_PADDING_TOP)
                        .flex()
                        .flex_wrap()
                        .content_start()
                        .text_color(color::text_muted())
                        .text_size(text::UI_SMALL)
                        .children(
                            self.empty_message
                                .into_iter()
                                .map(|phrase| div().whitespace_nowrap().child(phrase)),
                        ),
                ),
            })
    }
}
