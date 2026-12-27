//! The settings screen (Ctrl+, or the gear in the sidebar): categories on the left, the
//! settings of the picked one on the right. There is no button to save: each change applies at
//! once, and [`MemorWindow::change_config`] writes it to config.toml in the background.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::Ordering;

use gpui::{
    AnyElement, ClickEvent, EventEmitter, KeyDownEvent, PathPromptOptions, ScrollStrategy,
    Stateful, StatefulInteractiveElement as _, UniformListScrollHandle, div, uniform_list,
};

use super::editor::{SearchField, SearchFieldEvent, list_scrollbar, pane_scrollbar};
use super::files::{Busy, path_key};
use super::tab_bar::plain_icon_button;
use super::update::UpdateState;
use super::*;
use crate::assets::icon::{CHECK, CHEVRON_DOWN, NOTICE_ERROR, SEARCH, TAB_ADD, TAB_CLOSE};
use crate::config::{self, Change, Config};
use crate::theme::text;
use crate::workspace::FileFilter;

impl MemorWindow {
    /// Opens the settings, or closes them if they are open.
    pub(super) fn open_settings(
        &mut self,
        _: &OpenSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.is_some() {
            self.close_settings(window, cx);
            return;
        }
        let (config, missing) = (self.config.clone(), self.vault_missing);
        let update = self.update_state.clone();
        let view = cx.new(|cx| Settings::new(config, missing, update, window, cx));
        let subscription =
            cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
                SettingsEvent::Change(change) => this.change_config(change.clone(), window, cx),
                SettingsEvent::PickFolder { enable } => {
                    this.pick_vault_folder(*enable, window, cx);
                }
                SettingsEvent::Update => this.update_action(window, cx),
                SettingsEvent::Dismissed => this.close_settings(window, cx),
            });
        self.settings = Some((view, subscription));
        // A file still being read opens without taking the keys, which would close this.
        self.pick_serial += 1;
        cx.notify();
    }

    /// Opens the settings at what there is to update to.
    pub(super) fn open_update_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_none() {
            self.open_settings(&OpenSettings, window, cx);
        }
        if let Some((view, _)) = &self.settings {
            view.update(cx, |view, cx| view.show_category(Category::Update, cx));
        }
    }

    pub(super) fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((view, _)) = self.settings.take() else {
            return;
        };
        // Extensions typed but not yet confirmed count too, as everything here applies at once.
        if let Some(change) = view.update(cx, |view, cx| view.typed_extensions(cx)) {
            self.change_config(change, window, cx);
        }
        // As for Ctrl+P: the editor gets the keys back unless something else has taken them.
        let moved_on = window.focused(cx).is_some() && !view.read(cx).has_focus(window, cx);
        if !moved_on {
            self.focus_active(window, cx);
        }
        cx.notify();
    }

    /// Makes a change to the settings: shows it at once and saves it in the background.
    pub(super) fn change_config(
        &mut self,
        change: Change,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The window may go before the change is written.
        if self.closing {
            return;
        }
        let old = self.config.clone();
        change.apply(&mut self.config);
        if self.config == old {
            return;
        }
        self.unsaved_config.push(change);
        self.save_config(window, cx);

        let (new, appearance) = (self.config.clone(), &self.config.appearance);
        if old.appearance.families() != appearance.families() {
            crate::theme::init(
                cx,
                &appearance.families(),
                appearance.font_size,
                appearance.line_height,
                appearance.editor_max_width,
            );
        } else if old.appearance != *appearance {
            // Looking up the fonts takes longer, so stepping a number skips it.
            let theme = Theme::global_mut(cx);
            theme.font_size = gpui::px(appearance.font_size);
            theme.line_height = appearance.line_height;
            theme.editor_max_width = gpui::px(appearance.editor_max_width);
        }
        if old.editor.soft_wrap != new.editor.soft_wrap {
            self.apply_soft_wrap(window, cx);
        }
        if old.files != new.files {
            self.file_filter = FileFilter::new(&new.files.extensions);
            self.relist_files(cx);
        }
        if old.vault != new.vault {
            self.switch_vault(window, cx);
        }
        self.update_settings(cx);
        cx.notify();
    }

    /// Shows the open settings screen what is set now.
    pub(super) fn update_settings(&mut self, cx: &mut Context<Self>) {
        if let Some((view, _)) = &self.settings {
            let (config, missing) = (self.config.clone(), self.vault_missing);
            let update = self.update_state.clone();
            view.update(cx, |view, cx| {
                view.config = config;
                view.update = update;
                view.vault_missing = missing;
                cx.notify();
            });
        }
    }

    /// Writes the changes not written yet, unless a write is running, which then goes on with
    /// them: one at a time, so the file ends up with the last value.
    fn save_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving_config {
            return;
        }
        self.saving_config = true;
        cx.spawn_in(window, async move |this, cx| {
            loop {
                let Ok(changes) = this.update(cx, |this, _| this.unsaved_config.clone()) else {
                    return;
                };
                let count = changes.len();
                let saved = cx
                    .background_executor()
                    .spawn(async move { config::save(&changes) })
                    .await;
                let more = this.update_in(cx, |this, window, cx| {
                    if saved.is_ok() {
                        this.unsaved_config.drain(..count);
                        this.config_saved(cx);
                        if !this.unsaved_config.is_empty() {
                            return true;
                        }
                    } else if this.unsaved_config.len() > count {
                        // Changed meanwhile, and that has not been tried yet.
                        return true;
                    } else {
                        // Kept, so the next change tries to save these as well.
                        this.show_notice(
                            Notice::error(
                                "設定を保存できませんでした。変更は、memoRを閉じるまで有効です。",
                            ),
                            cx,
                        );
                    }
                    this.saving_config = false;
                    if std::mem::take(&mut this.close_after_config) {
                        this.close_window(window, cx);
                    }
                    false
                });
                if !more.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }

    fn config_saved(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.config_broken) {
            self.drop_config_notice(cx);
        }
        // From now on the file holds what the session kept for it.
        if std::mem::take(&mut self.wrap_in_session) {
            self.schedule_session_save(cx);
        }
    }

    /// The trouble with the settings that the status bar has shown since the start is over.
    fn drop_config_notice(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.standing_from_config) {
            self.standing_notice = None;
            cx.notify();
        }
    }

    /// Asks for the Vault's folder, and turns Vault mode on with it if `enable`.
    fn pick_vault_folder(&mut self, enable: bool, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = Busy::start(&self.native_dialogs);
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            drop(dialog);
            let Ok(Ok(Some(mut paths))) = picked else {
                return;
            };
            let Some(folder) = paths.pop() else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                let folder = folder.to_string_lossy().into_owned();
                this.change_config(Change::VaultRoot(folder), window, cx);
                if enable {
                    this.change_config(Change::VaultEnabled(true), window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Moves the window to the Vault the settings name now, or to Notepad mode. The tabs stay
    /// as they are, unsaved text included: only what surrounds them follows.
    fn switch_vault(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let vault = self.config.vault.clone();
        // A newer change drops the older look-up with its task.
        self.vault_switch = Some(cx.spawn_in(window, async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { crate::find_vault(&vault) })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.vault_missing = matches!(found, Vault::Missing);
                let root = match found {
                    Vault::Ready(root) => Some(root),
                    Vault::Off | Vault::Missing => None,
                };
                if !this.vault_missing {
                    this.drop_config_notice(cx);
                }
                this.set_vault_root(root, window, cx);
                this.update_settings(cx);
            })
            .ok();
        }));
    }

    fn set_vault_root(
        &mut self,
        root: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if root.as_deref().map(path_key) == self.vault_root.as_deref().map(path_key) {
            return;
        }
        // The boxes list the old Vault.
        let boxes = self.quick_open.take().is_some() | self.vault_search.take().is_some();
        self.tree_menu = None;
        if let Some(scan) = self.vault_scan.take() {
            scan.store(true, Ordering::Relaxed);
        }
        self.vault_files = None;
        self.listing_rules += 1;
        let mode_changed = root.is_some() != self.vault_root.is_some();
        self.vault_root = root;
        self.tree = None;
        self.tree_stale = true;
        if mode_changed {
            // Each mode keeps its own sidebar, open or closed.
            if self.other_sidebar_open != self.sidebar_shown(window) {
                self.slide_sidebar(self.other_sidebar_open, window);
            }
            std::mem::swap(&mut self.sidebar_open, &mut self.other_sidebar_open);
            self.sidebar_overlay = false;
        }
        self.sync_tree(cx);
        if boxes {
            self.focus_active(window, cx);
        }
        self.schedule_session_save(cx);
        cx.notify();
    }

    /// Reads the tree and the Vault's files again, after what they list has changed.
    fn relist_files(&mut self, cx: &mut Context<Self>) {
        self.listing_rules += 1;
        self.tree_stale = true;
        self.sync_tree(cx);
        self.vault_files = None;
        if self.vault_scan.is_some()
            && let Some(root) = self.vault_root.clone()
        {
            self.scan_vault(root, cx);
        }
    }
}

pub(super) enum SettingsEvent {
    Change(Change),
    /// Choose the Vault's folder, and turn Vault mode on once there is one if `enable`.
    PickFolder {
        enable: bool,
    },
    /// Go on with the update: look for one, download it or move to it.
    Update,
    Dismissed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Category {
    Appearance,
    Editor,
    Vault,
    Update,
}

impl Category {
    const ALL: [Self; 4] = [Self::Appearance, Self::Editor, Self::Vault, Self::Update];

    fn label(self) -> &'static str {
        match self {
            Self::Appearance => "外観",
            Self::Editor => "エディタ",
            Self::Vault => "保管庫",
            Self::Update => "アップデート",
        }
    }
}

/// What the keys can act on: the list of categories, and each setting's control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Control {
    Categories,
    Font,
    FallbackFont,
    FontSize,
    LineHeight,
    EditorMaxWidth,
    SoftWrap,
    LineNumbers,
    LineEnding,
    VaultMode,
    VaultFolder,
    AllFiles,
    Extensions,
    Update,
    CheckOnStart,
}

pub(super) struct Settings {
    config: Config,
    /// Vault mode is on, but its folder is not there.
    vault_missing: bool,
    update: UpdateState,
    category: Category,
    /// The control the keys act on. It is outlined once a key has been used.
    cursor: Control,
    keyed: bool,
    focus: FocusHandle,
    scroll: ScrollHandle,
    /// The installed fonts by name.
    fonts: Rc<Vec<SharedString>>,
    picker: Option<FontPicker>,
    extensions: Entity<SearchField>,
    _subscriptions: [Subscription; 2],
}

/// The list of fonts open under one of the two font settings.
struct FontPicker {
    control: Control,
    field: Entity<SearchField>,
    found: Rc<Vec<SharedString>>,
    selected: usize,
    scroll: UniformListScrollHandle,
    _subscription: Subscription,
}

impl EventEmitter<SettingsEvent> for Settings {}

impl Settings {
    fn new(
        config: Config,
        vault_missing: bool,
        update: UpdateState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut fonts = cx.text_system().all_font_names();
        // Names that start with a dot are GPUI's own, not fonts to choose.
        fonts.retain(|name| !name.starts_with(['.', '@']));
        fonts.sort_by_key(|name| name.to_lowercase());
        fonts.dedup();
        let listed = config.files.named();
        let extensions = cx.new(|cx| {
            let mut field = SearchField::new("txt, md", window, cx);
            field.set_text(&listed.join(", "), window, cx);
            field
        });
        let subscriptions = [
            // Another shortcut or a click elsewhere takes the focus: the settings go, as the
            // Ctrl+P box does. Not when another window comes to the front.
            cx.on_focus_out(&focus, window, |this, _, window, cx| {
                if window.is_window_active()
                    && window.focused(cx).is_some()
                    && !this.has_focus(window, cx)
                {
                    cx.emit(SettingsEvent::Dismissed);
                }
            }),
            cx.subscribe_in(
                &extensions,
                window,
                |this, _, event, window, cx| match event {
                    SearchFieldEvent::Submitted { .. } | SearchFieldEvent::Blurred => {
                        this.confirm_extensions(window, cx);
                    }
                    SearchFieldEvent::Cancelled => cx.emit(SettingsEvent::Dismissed),
                    SearchFieldEvent::Tab { back } => this.move_cursor(*back, window, cx),
                    SearchFieldEvent::Up => this.move_cursor(true, window, cx),
                    SearchFieldEvent::Down => this.move_cursor(false, window, cx),
                    SearchFieldEvent::Changed => {}
                },
            ),
        ];
        Self {
            config,
            vault_missing,
            update,
            category: Category::Appearance,
            cursor: Control::Categories,
            keyed: false,
            focus,
            scroll: ScrollHandle::new(),
            fonts: Rc::new(fonts.into_iter().map(SharedString::from).collect()),
            picker: None,
            extensions,
            _subscriptions: subscriptions,
        }
    }

    fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    fn controls(&self) -> Vec<Control> {
        let mut controls = vec![Control::Categories];
        controls.extend(match self.category {
            Category::Appearance => vec![
                Control::Font,
                Control::FallbackFont,
                Control::FontSize,
                Control::LineHeight,
                Control::EditorMaxWidth,
            ],
            Category::Editor => vec![Control::SoftWrap, Control::LineNumbers, Control::LineEnding],
            Category::Vault if lists_all(&self.config.files.extensions) => {
                vec![Control::VaultMode, Control::VaultFolder, Control::AllFiles]
            }
            Category::Vault => vec![
                Control::VaultMode,
                Control::VaultFolder,
                Control::AllFiles,
                Control::Extensions,
            ],
            Category::Update => vec![Control::Update, Control::CheckOnStart],
        });
        controls
    }

    // ---- keys ---------------------------------------------------------------------------

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Keys typed in a field are the field's.
        if !self.focus.is_focused(window) {
            return;
        }
        let modifiers = &event.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" => cx.emit(SettingsEvent::Dismissed),
            "tab" => self.move_cursor(modifiers.shift, window, cx),
            key @ ("up" | "down") if self.cursor == Control::Categories => {
                let at = Category::ALL.iter().position(|c| *c == self.category);
                let at = at.unwrap_or(0);
                let next = if key == "up" {
                    at.saturating_sub(1)
                } else {
                    (at + 1).min(Category::ALL.len() - 1)
                };
                self.show_category(Category::ALL[next], cx);
            }
            "up" => self.move_cursor(true, window, cx),
            "down" => self.move_cursor(false, window, cx),
            "right" if self.cursor == Control::Categories => self.move_cursor(false, window, cx),
            "left" => self.step(self.cursor, false, cx),
            "right" => self.step(self.cursor, true, cx),
            // Held down, the key would go from one step of an update to the next, to closing
            // memoR.
            "enter" | "space" if event.is_held && self.cursor == Control::Update => {}
            "enter" | "space" => self.press(self.cursor, window, cx),
            _ => return,
        }
        self.keyed = true;
        cx.stop_propagation();
        cx.notify();
    }

    /// To the control before or after this one, around the ends.
    fn move_cursor(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let controls = self.controls();
        let count = controls.len();
        let at = controls.iter().position(|c| *c == self.cursor).unwrap_or(0);
        let next = if back { at + count - 1 } else { at + 1 } % count;
        self.keyed = true;
        self.go_to(controls[next], window, cx);
        // The rows of the pane come in the order of the controls after the categories.
        if next > 0 {
            self.scroll.scroll_to_item(next - 1);
        }
    }

    /// Puts the keys on `control`: on its text field if it is one.
    fn go_to(&mut self, control: Control, window: &mut Window, cx: &mut Context<Self>) {
        self.cursor = control;
        self.picker = None;
        if control == Control::Extensions {
            self.extensions.update(cx, |field, cx| {
                field.focus(window, cx);
                field.select_all(window, cx);
            });
        } else {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    fn show_category(&mut self, category: Category, cx: &mut Context<Self>) {
        self.category = category;
        self.cursor = Control::Categories;
        self.picker = None;
        self.scroll.set_offset(Default::default());
        cx.notify();
    }

    // ---- changes ------------------------------------------------------------------------

    fn change(&self, change: Change, cx: &mut Context<Self>) {
        cx.emit(SettingsEvent::Change(change));
    }

    /// One step up or down for a number; one side or the other of a choice between two.
    fn step(&mut self, control: Control, up: bool, cx: &mut Context<Self>) {
        let appearance = &self.config.appearance;
        let change = match control {
            Control::FontSize => {
                Change::FontSize(stepped(appearance.font_size, 1., up, config::FONT_SIZE))
            }
            Control::LineHeight => Change::LineHeight(stepped(
                appearance.line_height,
                0.05,
                up,
                config::LINE_HEIGHT,
            )),
            Control::EditorMaxWidth => Change::EditorMaxWidth(stepped(
                appearance.editor_max_width,
                40.,
                up,
                config::EDITOR_MAX_WIDTH,
            )),
            Control::LineEnding if up => Change::DefaultLineEnding(LineEnding::Lf),
            Control::LineEnding => Change::DefaultLineEnding(LineEnding::Crlf),
            _ => return,
        };
        self.change(change, cx);
    }

    /// Enter, Space or a click on a control.
    fn press(&mut self, control: Control, window: &mut Window, cx: &mut Context<Self>) {
        match control {
            Control::Categories => self.move_cursor(false, window, cx),
            Control::Font | Control::FallbackFont => self.toggle_picker(control, window, cx),
            Control::SoftWrap => self.change(Change::SoftWrap(!self.config.editor.soft_wrap), cx),
            Control::LineNumbers => {
                self.change(Change::LineNumbers(!self.config.editor.line_numbers), cx);
            }
            Control::LineEnding => {
                let other = match self.config.editor.default_line_ending {
                    LineEnding::Crlf => LineEnding::Lf,
                    LineEnding::Lf => LineEnding::Crlf,
                };
                self.change(Change::DefaultLineEnding(other), cx);
            }
            Control::VaultMode => {
                let vault = &self.config.vault;
                if !vault.enabled && vault.root_path.trim().is_empty() {
                    // Without a folder it could only fail, so ask for one first.
                    cx.emit(SettingsEvent::PickFolder { enable: true });
                } else {
                    self.change(Change::VaultEnabled(!vault.enabled), cx);
                }
            }
            Control::VaultFolder => cx.emit(SettingsEvent::PickFolder { enable: false }),
            Control::AllFiles => {
                // The others stay beside the `*`, for when it is turned off again.
                let mut extensions = self.config.files.named();
                if !lists_all(&self.config.files.extensions) {
                    extensions.insert(0, "*".into());
                }
                self.change(Change::Extensions(extensions), cx);
            }
            Control::CheckOnStart => {
                self.change(Change::CheckOnStart(!self.config.update.check_on_start), cx);
            }
            Control::Update => cx.emit(SettingsEvent::Update),
            Control::FontSize
            | Control::LineHeight
            | Control::EditorMaxWidth
            | Control::Extensions => {}
        }
    }

    /// The extensions as typed, if they differ from what is set. Nothing typed is no answer.
    fn typed_extensions(&self, cx: &App) -> Option<Change> {
        if lists_all(&self.config.files.extensions) {
            return None;
        }
        let typed = split_extensions(&self.extensions.read(cx).text(cx));
        // `.MD` in the file and `md` here are the same, so they are no change to save.
        let set = split_extensions(&self.config.files.extensions.join(","));
        (!typed.is_empty() && typed != set).then_some(Change::Extensions(typed))
    }

    fn confirm_extensions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = match self.typed_extensions(cx) {
            Some(Change::Extensions(typed)) => {
                self.change(Change::Extensions(typed.clone()), cx);
                typed
            }
            _ if lists_all(&self.config.files.extensions) => return,
            _ => self.config.files.extensions.clone(),
        };
        // Tidied, or put back when nothing was left.
        self.extensions.update(cx, |field, cx| {
            field.set_text(&shown.join(", "), window, cx)
        });
    }

    // ---- fonts --------------------------------------------------------------------------

    /// The font set for `control`, whether installed or not.
    fn font_of(&self, control: Control) -> SharedString {
        let appearance = &self.config.appearance;
        match control {
            Control::Font => appearance.font_family.clone(),
            _ => (appearance.font_fallbacks.first().cloned()).unwrap_or_default(),
        }
        .into()
    }

    /// The font that shows for `control`, as the list spells it: another one if the font set
    /// is not installed.
    fn font_in_use(&self, control: Control) -> SharedString {
        let families = self.config.appearance.families();
        std::iter::once(self.font_of(control).as_ref())
            .chain(families.iter().map(String::as_str))
            .find_map(|font| {
                self.fonts
                    .iter()
                    .find(|name| name.eq_ignore_ascii_case(font))
            })
            .cloned()
            .unwrap_or_default()
    }

    fn is_installed(&self, font: &str) -> bool {
        self.fonts
            .iter()
            .any(|name| name.eq_ignore_ascii_case(font))
    }

    fn toggle_picker(&mut self, control: Control, window: &mut Window, cx: &mut Context<Self>) {
        self.cursor = control;
        if self
            .picker
            .take()
            .is_some_and(|open| open.control == control)
        {
            self.focus.focus(window, cx);
            cx.notify();
            return;
        }
        let field = cx.new(|cx| SearchField::new("フォント名の一部を入力", window, cx));
        let subscription = cx.subscribe_in(&field, window, |this, field, event, window, cx| {
            let Some(picker) = &mut this.picker else {
                return;
            };
            match event {
                SearchFieldEvent::Changed => {
                    picker.found = Rc::new(matching(&this.fonts, &field.read(cx).text(cx)));
                    picker.select(0);
                }
                SearchFieldEvent::Up => picker.select(picker.selected.saturating_sub(1)),
                SearchFieldEvent::Down => picker.select(picker.selected + 1),
                SearchFieldEvent::Submitted { .. } => this.pick_font(None, window, cx),
                SearchFieldEvent::Cancelled => this.go_to(this.cursor, window, cx),
                SearchFieldEvent::Tab { back } => this.move_cursor(*back, window, cx),
                SearchFieldEvent::Blurred => {}
            }
            cx.notify();
        });
        field.update(cx, |field, cx| field.focus(window, cx));
        let mut picker = FontPicker {
            control,
            field,
            found: self.fonts.clone(),
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            _subscription: subscription,
        };
        let current = self.font_in_use(control);
        let at = self.fonts.iter().position(|name| *name == current);
        picker.selected = at.unwrap_or(0);
        (picker.scroll).scroll_to_item(picker.selected, ScrollStrategy::Center);
        self.picker = Some(picker);
        // The list opens under its setting, which may be near the bottom of the pane.
        if let Some(row) = self.controls().iter().position(|c| *c == control) {
            self.scroll.scroll_to_item(row.saturating_sub(1));
        }
        cx.notify();
    }

    /// Takes the font at `index`, or the selected one, and closes the list.
    fn pick_font(&mut self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = &self.picker else {
            return;
        };
        let Some(font) = picker.found.get(index.unwrap_or(picker.selected)) else {
            return;
        };
        let (control, font) = (picker.control, font.to_string());
        self.change(
            match control {
                Control::Font => Change::FontFamily(font),
                _ => Change::FallbackFont(font),
            },
            cx,
        );
        self.go_to(control, window, cx);
    }

    // ---- drawing ------------------------------------------------------------------------

    /// Runs `f` for a click on `control`, which the keys then go on from.
    fn on_press(
        control: Control,
        f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, _, window, cx| {
            this.cursor = control;
            this.keyed = false;
            f(this, window, cx);
            cx.notify();
        })
    }

    /// A frame around a control that shows where the keys go. It hangs out of the control's place,
    /// so the controls line up with what has no frame.
    fn ring(&self, control: Control, child: impl IntoElement) -> Div {
        let on = self.keyed && self.cursor == control && self.picker.is_none();
        div()
            .flex_none()
            .p(dims::SEGMENT_INSET)
            .m(-(dims::SEGMENT_INSET + dims::BORDER))
            .rounded(dims::BUTTON_RADIUS + dims::SEGMENT_INSET)
            .border_1()
            .border_color(if on {
                color::focus_outline()
            } else {
                gpui::transparent_black().into()
            })
            .child(child)
    }

    fn categories(&self, narrow: bool, cx: &mut Context<Self>) -> Div {
        div()
            .flex_none()
            .w(if narrow {
                dims::SETTINGS_RAIL_NARROW_WIDTH
            } else {
                dims::SETTINGS_RAIL_WIDTH
            })
            .h_full()
            .p(dims::SETTINGS_RAIL_PADDING)
            .flex()
            .flex_col()
            .gap(dims::SEGMENT_INSET)
            .bg(color::surface_bg())
            .border_r_1()
            .border_color(color::popup_border())
            .child(
                div()
                    .h(dims::SETTINGS_HEADER_HEIGHT - dims::SETTINGS_RAIL_PADDING)
                    .px(dims::MENU_ROW_PADDING_X)
                    .text_size(text::UI_SMALL)
                    .text_color(color::text_muted())
                    .child("設定"),
            )
            .children(Category::ALL.map(|category| {
                let on = category == self.category;
                let keys = on && self.keyed && self.cursor == Control::Categories;
                div()
                    .id(category.label())
                    .relative()
                    .h(dims::SETTINGS_CATEGORY_HEIGHT)
                    .px(dims::MENU_ROW_PADDING_X)
                    .flex()
                    .items_center()
                    .rounded(dims::TREE_ROW_RADIUS)
                    .border_1()
                    .border_color(if keys {
                        color::focus_outline()
                    } else {
                        gpui::transparent_black().into()
                    })
                    // Each state has a hover style: GPUI forgets that the pointer left a row
                    // without one, and would keep its text lit once it is not the picked one.
                    .map(|row| {
                        if on {
                            row.bg(color::selected_bg())
                                .text_color(color::text())
                                .hover(|row| row.bg(color::selected_bg()))
                                .child(current_mark())
                        } else {
                            row.cursor_pointer()
                                .text_color(color::text_secondary())
                                .hover(|row| row.bg(color::hover_bg()).text_color(color::text()))
                        }
                    })
                    .child(category.label())
                    .on_click(Self::on_press(
                        Control::Categories,
                        move |this, window, cx| {
                            this.focus.focus(window, cx);
                            this.show_category(category, cx);
                        },
                        cx,
                    ))
            }))
    }

    fn rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let appearance = &self.config.appearance;
        match self.category {
            Category::Appearance => vec![
                self.font_row(Control::Font, "本文のフォント", None, cx),
                self.font_row(
                    Control::FallbackFont,
                    "補助のフォント",
                    Some("本文のフォントにない文字は、このフォントで表示します。"),
                    cx,
                ),
                row(
                    "文字の大きさ",
                    Some("拡大率が100%のときの大きさです。既定は15pxです。".into_any_element()),
                    self.stepper(
                        Control::FontSize,
                        format!("{}px", tidy(appearance.font_size)),
                        appearance.font_size,
                        config::FONT_SIZE,
                        cx,
                    ),
                ),
                row(
                    "行の高さ",
                    Some("文字の大きさに対する倍率です。既定は1.65倍です。".into_any_element()),
                    self.stepper(
                        Control::LineHeight,
                        format!("{}倍", tidy(appearance.line_height)),
                        appearance.line_height,
                        config::LINE_HEIGHT,
                        cx,
                    ),
                ),
                row(
                    "本文の最大幅",
                    Some(
                        "ウィンドウを広げても、1行をこの幅までに収めます。既定は760pxです。"
                            .into_any_element(),
                    ),
                    self.stepper(
                        Control::EditorMaxWidth,
                        format!("{}px", tidy(appearance.editor_max_width)),
                        appearance.editor_max_width,
                        config::EDITOR_MAX_WIDTH,
                        cx,
                    ),
                ),
            ],
            Category::Editor => vec![
                row(
                    "長い行を折り返す",
                    Some("Alt+Zでも切り替えられます。".into_any_element()),
                    self.toggle(Control::SoftWrap, self.config.editor.soft_wrap, cx),
                ),
                row(
                    "行番号を表示する",
                    Some(
                        "本文の左に表示します。折り返した行は、まとめて1行と数えます。"
                            .into_any_element(),
                    ),
                    self.toggle(Control::LineNumbers, self.config.editor.line_numbers, cx),
                ),
                row(
                    "新しいファイルの改行コード",
                    Some("すでにあるファイルの改行コードは変わりません。".into_any_element()),
                    self.line_ending(cx),
                ),
            ],
            Category::Vault => self.vault_rows(cx),
            Category::Update => vec![
                self.update_row(cx),
                row(
                    "起動時に確認する",
                    Some(
                        "memoRを起動するたびに、新しいバージョンがあるかGitHubで確認します。"
                            .into_any_element(),
                    ),
                    self.toggle(Control::CheckOnStart, self.config.update.check_on_start, cx),
                ),
            ],
        }
    }

    /// This version, what is known about a newer one, and the button that goes on from there.
    fn update_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let message = self.update.message();
        let note = if self.update.failed() {
            failure(message).into_any_element()
        } else {
            div()
                // News, unlike what the other settings say under their names.
                .when(self.update.release().is_some(), |note| {
                    note.text_color(color::text_secondary())
                })
                .child(message)
                .into_any_element()
        };
        let label = self.update.action();
        let button = if self.update.busy() {
            inactive_button(label).into_any_element()
        } else {
            button("update", label)
                // The way on to the new version is what this page is for by then.
                .when(self.update.release().is_some(), |button| {
                    button
                        .bg(color::primary_button())
                        .text_color(color::primary_button_text())
                        .hover(|button| button.bg(color::primary_button_hover()))
                })
                .on_click(Self::on_press(
                    Control::Update,
                    |this, window, cx| {
                        this.focus.focus(window, cx);
                        this.press(Control::Update, window, cx);
                    },
                    cx,
                ))
                .into_any_element()
        };
        row(
            concat!("現在のバージョン ", env!("CARGO_PKG_VERSION")),
            Some(note),
            self.ring(Control::Update, button),
        )
    }

    fn vault_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let vault = &self.config.vault;
        let all = lists_all(&self.config.files.extensions);
        let path = vault.root_path.trim();
        let folder = div()
            .flex()
            .flex_col()
            .gap(dims::SEGMENT_INSET)
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_start()
                    .text_color(color::text_secondary())
                    .child(if path.is_empty() {
                        SharedString::from("まだ選んでいません。")
                    } else {
                        path.to_string().into()
                    }),
            )
            .when(self.vault_missing, |folder| {
                folder.child(failure(
                    "フォルダが見つからないため、現在はメモ帳モードです。",
                ))
            })
            .into_any_element();
        let mut rows = vec![
            row(
                "Vaultモード",
                Some(
                    "選んだフォルダをノート置き場にし、ツリー、Ctrl+P、全文検索でノートを開けます。開いているタブはそのまま残ります。"
                        .into_any_element(),
                ),
                self.toggle(Control::VaultMode, vault.enabled, cx),
            ),
            row(
                "ノート置き場のフォルダ",
                Some(folder),
                self.ring(
                    Control::VaultFolder,
                    button("vault-folder", "フォルダを選ぶ").on_click(Self::on_press(
                        Control::VaultFolder,
                        |this, window, cx| this.press(Control::VaultFolder, window, cx),
                        cx,
                    )),
                ),
            ),
            row(
                "すべての種類のファイルを表示する",
                Some("ツリー、Ctrl+P、全文検索に、画像などの開けないファイルも表示します。".into_any_element()),
                self.toggle(Control::AllFiles, all, cx),
            ),
        ];
        if !all {
            rows.push(row(
                "表示するファイルの拡張子",
                Some("「,」で区切って入力します。".into_any_element()),
                self.extensions_field(cx),
            ));
        }
        rows
    }

    fn extensions_field(&self, cx: &mut Context<Self>) -> Div {
        div()
            .w(dims::SETTINGS_FIELD_WIDTH)
            .h(dims::BUTTON_HEIGHT)
            .px(dims::FIND_FIELD_PADDING_X)
            .flex()
            .items_center()
            .bg(color::surface_bg())
            .border_1()
            .border_color(if self.cursor == Control::Extensions {
                color::field_focus_border()
            } else {
                color::popup_border()
            })
            .rounded(dims::BUTTON_RADIUS)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.cursor = Control::Extensions;
                    this.picker = None;
                    cx.notify();
                }),
            )
            .child(self.extensions.clone())
    }

    fn stepper(
        &self,
        control: Control,
        label: String,
        value: f32,
        range: std::ops::RangeInclusive<f32>,
        cx: &mut Context<Self>,
    ) -> Div {
        let side = |up: bool, cx: &mut Context<Self>| {
            let enabled = if up {
                value < *range.end()
            } else {
                value > *range.start()
            };
            let glyph = if enabled {
                color::text()
            } else {
                color::text_disabled()
            };
            div()
                .id((if up { "step-up" } else { "step-down" }, control as usize))
                .w(dims::BUTTON_HEIGHT)
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .when(enabled, |side| {
                    side.cursor_pointer()
                        .hover(|side| side.bg(color::hover_bg()))
                        .active(|side| side.bg(color::nested_hover_bg()))
                        .on_click(Self::on_press(
                            control,
                            move |this, _, cx| this.step(control, up, cx),
                            cx,
                        ))
                })
                .child(if up {
                    icon(TAB_ADD, dims::ICON)
                        .text_color(glyph)
                        .into_any_element()
                } else {
                    div()
                        .w(dims::SETTINGS_MINUS_WIDTH)
                        .h(dims::BORDER)
                        .bg(glyph)
                        .into_any_element()
                })
        };
        let (down, up) = (side(false, cx), side(true, cx));
        self.ring(
            control,
            div()
                .h(dims::BUTTON_HEIGHT)
                .flex()
                .items_center()
                .overflow_hidden()
                .rounded(dims::BUTTON_RADIUS)
                .bg(color::button())
                .child(down)
                .child(
                    div()
                        .w(dims::SETTINGS_VALUE_WIDTH)
                        .flex()
                        .justify_center()
                        .child(label),
                )
                .child(up),
        )
    }

    fn toggle(&self, control: Control, on: bool, cx: &mut Context<Self>) -> Div {
        let knob = dims::SETTINGS_TOGGLE_HEIGHT - dims::SETTINGS_TOGGLE_INSET * 2.;
        self.ring(
            control,
            div()
                .id(("toggle", control as usize))
                .w(dims::SETTINGS_TOGGLE_WIDTH)
                .h(dims::SETTINGS_TOGGLE_HEIGHT)
                .p(dims::SETTINGS_TOGGLE_INSET - dims::BORDER)
                .flex()
                .items_center()
                .rounded_full()
                .border_1()
                .cursor_pointer()
                // The knob's side says which it is, not only the color.
                .map(|track| {
                    if on {
                        track
                            .justify_end()
                            .bg(color::primary_button())
                            .border_color(color::primary_button())
                            .hover(|track| track.bg(color::primary_button_hover()))
                    } else {
                        track
                            .bg(color::button())
                            .border_color(color::text_disabled())
                            .hover(|track| track.bg(color::button_hover()))
                    }
                })
                .child(div().size(knob).rounded_full().bg(if on {
                    color::primary_button_text()
                } else {
                    color::text_secondary()
                }))
                .on_click(Self::on_press(
                    control,
                    move |this, window, cx| {
                        this.focus.focus(window, cx);
                        this.press(control, window, cx);
                    },
                    cx,
                )),
        )
    }

    fn line_ending(&self, cx: &mut Context<Self>) -> Div {
        let segments = [LineEnding::Crlf, LineEnding::Lf].map(|ending| {
            let on = self.config.editor.default_line_ending == ending;
            div()
                .id(ending.label())
                .w(dims::SETTINGS_VALUE_WIDTH)
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .rounded(dims::BUTTON_RADIUS)
                .border_1()
                .map(|segment| {
                    if on {
                        segment
                            .bg(color::selected_bg())
                            .border_color(color::toggle_on_border())
                            .text_color(color::text())
                            .hover(|segment| segment.bg(color::selected_bg()))
                    } else {
                        segment
                            .border_color(gpui::transparent_black())
                            .text_color(color::text_muted())
                            .cursor_pointer()
                            .hover(|segment| {
                                segment
                                    .bg(color::hover_bg())
                                    .text_color(color::text_secondary())
                            })
                    }
                })
                .child(ending.label())
                .on_click(Self::on_press(
                    Control::LineEnding,
                    move |this, _, cx| this.change(Change::DefaultLineEnding(ending), cx),
                    cx,
                ))
        });
        self.ring(
            Control::LineEnding,
            div()
                .h(dims::BUTTON_HEIGHT)
                .p(dims::SEGMENT_INSET)
                .flex()
                .gap(dims::SEGMENT_INSET)
                .border_1()
                .border_color(color::popup_border())
                .rounded(dims::BUTTON_RADIUS + dims::SEGMENT_INSET)
                .children(segments),
        )
    }

    fn font_row(
        &self,
        control: Control,
        label: &'static str,
        note: Option<&'static str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let font = self.font_of(control);
        let missing = !font.is_empty() && !self.is_installed(&font);
        // Not an error: the default font is not on every PC either.
        let note: Option<AnyElement> = if missing {
            let used = match self.font_in_use(control) {
                used if control == Control::Font && !used.is_empty() => format!("「{used}」"),
                _ => "ほかのフォント".into(),
            };
            Some(
                format!("このフォントが見つからないため、{used}で表示しています。")
                    .into_any_element(),
            )
        } else {
            note.map(IntoElement::into_any_element)
        };
        let picker = self.picker.as_ref().filter(|open| open.control == control);
        let chooser = self.ring(
            control,
            button(("font", control as usize), font)
                .w(dims::SETTINGS_FIELD_WIDTH)
                .justify_between()
                .child(
                    icon(CHEVRON_DOWN, dims::ICON)
                        .text_color(color::text_secondary())
                        // Points up while the list is open.
                        .when(picker.is_some(), |chevron| {
                            chevron.with_transformation(gpui::Transformation::rotate(
                                gpui::percentage(0.5),
                            ))
                        }),
                )
                .on_click(Self::on_press(
                    control,
                    move |this, window, cx| this.toggle_picker(control, window, cx),
                    cx,
                )),
        );
        div()
            .flex_none()
            .flex()
            .flex_col()
            .child(row(label, note, chooser))
            .children(picker.map(|picker| self.font_list(picker, cx)))
            .into_any_element()
    }

    fn font_list(&self, picker: &FontPicker, cx: &mut Context<Self>) -> Div {
        let (found, selected) = (picker.found.clone(), picker.selected);
        let current = self.font_in_use(picker.control);
        let this = cx.entity();
        let count = found.len();
        let list = uniform_list("fonts", count, move |range, _, _| {
            range
                .map(|index| {
                    let (this, name) = (this.clone(), found[index].clone());
                    let checked = *name == *current;
                    div()
                        .id(index)
                        .w_full()
                        .h(dims::MENU_ROW_HEIGHT)
                        .px(dims::MENU_ROW_PADDING_X)
                        .flex()
                        .items_center()
                        .gap(dims::MENU_CHECK_GAP)
                        .rounded(dims::BUTTON_RADIUS)
                        .cursor_pointer()
                        .map(|row| {
                            if index == selected {
                                row.bg(color::selected_bg())
                            } else {
                                row.hover(|row| row.bg(color::hover_bg()))
                            }
                        })
                        .child(div().flex_none().size(dims::ICON).when(checked, |mark| {
                            mark.child(icon(CHECK, dims::ICON).text_color(color::accent()))
                        }))
                        .child(div().min_w_0().truncate().child(name))
                        .on_click(move |_, window, cx| {
                            this.update(cx, |this, cx| {
                                this.keyed = false;
                                this.pick_font(Some(index), window, cx);
                            });
                        })
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(&picker.scroll)
        .w_full()
        // The scrollbar gets room of its own beside the rows.
        .pr(dims::MENU_ROW_PADDING_X)
        .h(dims::MENU_ROW_HEIGHT * dims::SETTINGS_FONT_ROWS as f32);
        div()
            .mt_1()
            .border_1()
            .border_color(color::popup_border())
            .rounded(dims::MENU_RADIUS)
            .bg(color::surface_bg())
            .overflow_hidden()
            .child(
                div()
                    .h(dims::BUTTON_HEIGHT)
                    .px(dims::MENU_ROW_PADDING_X)
                    .flex()
                    .items_center()
                    .gap(dims::MENU_CHECK_GAP)
                    .border_b_1()
                    .border_color(color::popup_border())
                    .child(icon(SEARCH, dims::ICON).text_color(color::text_muted()))
                    .child(div().flex_1().min_w_0().child(picker.field.clone())),
            )
            .child(if count == 0 {
                div()
                    .h(dims::MENU_ROW_HEIGHT + dims::MENU_PADDING * 2.)
                    .px(dims::MENU_ROW_PADDING_X)
                    .flex()
                    .items_center()
                    .text_color(color::text_muted())
                    .child("一致するフォントがありません。")
            } else {
                div()
                    .p(dims::MENU_PADDING)
                    .relative()
                    // The wheel over the list is the list's, not the pane's behind it as well.
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .child(list)
                    .child(list_scrollbar(&picker.scroll, true))
            })
    }
}

impl FontPicker {
    fn select(&mut self, index: usize) {
        self.selected = index.min(self.found.len().saturating_sub(1));
        (self.scroll).scroll_to_item(self.selected, ScrollStrategy::Nearest);
    }
}

/// The short bar beside the picked category, as in the tree beside the open file.
fn current_mark() -> Div {
    div()
        .absolute()
        .left_0()
        .top((dims::SETTINGS_CATEGORY_HEIGHT - dims::TREE_ROW_ACCENT_HEIGHT) / 2. - dims::BORDER)
        .h(dims::TREE_ROW_ACCENT_HEIGHT)
        .w(dims::ROW_ACCENT_WIDTH)
        .rounded_full()
        .bg(color::accent())
}

/// A setting: its name and what it does, then its control, which goes under them when the
/// window is too narrow for both.
fn row(label: &'static str, note: Option<AnyElement>, control: impl IntoElement) -> AnyElement {
    div()
        .flex_none()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x(dims::SETTINGS_PADDING)
        .gap_y(dims::MENU_PADDING)
        .child(
            div()
                .flex_1()
                .min_w(dims::SETTINGS_LABEL_MIN_WIDTH)
                .flex()
                .flex_col()
                .gap(dims::SEGMENT_INSET)
                .child(label)
                .children(note.map(|note| {
                    div()
                        .text_size(text::UI_SMALL)
                        .text_color(color::text_muted())
                        .child(note)
                })),
        )
        .child(control)
        .into_any_element()
}

/// Something that did not work, under the name of its setting.
fn failure(message: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .gap(dims::NOTICE_ICON_GAP)
        .text_color(color::notice_error())
        .child(
            icon(NOTICE_ERROR, dims::ICON)
                .mt(dims::NOTICE_ICON_DROP)
                .text_color(color::notice_error()),
        )
        .child(div().flex_1().min_w_0().child(message.into()))
}

/// In the place of a [`button`] while there is nothing to press.
fn inactive_button(label: &'static str) -> Div {
    div()
        .h(dims::BUTTON_HEIGHT)
        .px(dims::SETTINGS_BUTTON_PADDING_X)
        .flex()
        .items_center()
        .rounded(dims::BUTTON_RADIUS)
        .bg(color::button())
        .text_color(color::text_disabled())
        .child(label)
}

fn button(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .h(dims::BUTTON_HEIGHT)
        .px(dims::SETTINGS_BUTTON_PADDING_X)
        .flex()
        .items_center()
        .gap(dims::MENU_CHECK_GAP)
        .rounded(dims::BUTTON_RADIUS)
        .bg(color::button())
        .hover(|button| button.bg(color::button_hover()))
        .cursor_pointer()
        .child(div().min_w_0().truncate().child(label.into()))
}

/// The next multiple of `step` above or below `value`, within `range`.
fn stepped(value: f32, step: f32, up: bool, range: std::ops::RangeInclusive<f32>) -> f32 {
    // Rounded first, as 1.65 / 0.05 is not quite 33.
    let steps = (value / step * 100.).round() / 100.;
    let steps = if up {
        steps.floor() + 1.
    } else {
        steps.ceil() - 1.
    };
    let next = (steps * step * 100.).round() / 100.;
    next.clamp(*range.start(), *range.end())
}

/// A number with at most two decimals, and none it does not need.
fn tidy(value: f32) -> f32 {
    (value * 100.).round() / 100.
}

fn lists_all(extensions: &[String]) -> bool {
    !FileFilter::new(extensions).is_partial()
}

/// Extensions typed with commas or spaces between them, full-width ones included.
fn split_extensions(typed: &str) -> Vec<String> {
    let mut extensions: Vec<String> = Vec::new();
    for extension in typed.split(|ch: char| ch.is_whitespace() || ",、，;".contains(ch)) {
        let extension = extension.trim_start_matches(['*', '.']).to_lowercase();
        if !extension.is_empty() && !extensions.contains(&extension) {
            extensions.push(extension);
        }
    }
    extensions
}

/// The fonts whose names have every word of `query` in them.
fn matching(fonts: &[SharedString], query: &str) -> Vec<SharedString> {
    let query = query.to_lowercase();
    (fonts.iter())
        .filter(|name| {
            let name = name.to_lowercase();
            query.split_whitespace().all(|word| name.contains(word))
        })
        .cloned()
        .collect()
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = window.viewport_size().width - dims::SETTINGS_MARGIN * 2.;
        let narrow = room < dims::SETTINGS_WIDTH;
        let close = cx.weak_entity();
        let pane = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .h(dims::SETTINGS_HEADER_HEIGHT)
                    .pl(dims::SETTINGS_PADDING)
                    .pr(dims::SETTINGS_RAIL_PADDING)
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(text::DIALOG_MESSAGE)
                    .child(self.category.label())
                    .child(plain_icon_button(
                        "close-settings",
                        icon(TAB_CLOSE, dims::ICON),
                        color::text_muted(),
                        Rc::new(move |_: &mut Window, cx: &mut App| {
                            close
                                .update(cx, |_, cx| cx.emit(SettingsEvent::Dismissed))
                                .ok();
                        }),
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(
                        div()
                            .id("settings-pane")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .flex()
                            .flex_col()
                            .gap(dims::SETTINGS_PADDING)
                            .px(dims::SETTINGS_PADDING)
                            .pt(dims::MENU_PADDING)
                            .pb(dims::SETTINGS_PADDING)
                            .children(self.rows(cx)),
                    )
                    .child(pane_scrollbar(&self.scroll)),
            );
        // The layer covers the window; a click outside the card closes it. The scrim is the
        // light one, so that what a change does to the text shows around the card.
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_center()
            .items_center()
            .px(dims::SETTINGS_MARGIN)
            .pt(dims::QUICK_OPEN_TOP)
            .pb(dims::SETTINGS_MARGIN)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Dismissed)),
            )
            .child(title_bar::scrim_below(color::quick_open_scrim()))
            .child(
                div()
                    .id("settings")
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::on_key_down))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .w(dims::SETTINGS_WIDTH)
                    .max_w_full()
                    .h(dims::SETTINGS_HEIGHT)
                    .max_h_full()
                    .flex()
                    .overflow_hidden()
                    .bg(color::popup_bg())
                    .border_1()
                    .border_color(color::popup_border())
                    .rounded(dims::DIALOG_RADIUS)
                    .text_size(text::UI)
                    .text_color(color::text())
                    .child(self.categories(narrow, cx))
                    .child(pane),
            )
            .child(title_bar::over_layer())
    }
}

#[cfg(test)]
mod tests {
    use super::{matching, split_extensions, stepped};

    #[test]
    fn steps_land_on_round_numbers_and_stop_at_the_ends() {
        assert_eq!(stepped(15., 1., true, 8.0..=48.0), 16.);
        assert_eq!(stepped(15.5, 1., true, 8.0..=48.0), 16.);
        assert_eq!(stepped(15.5, 1., false, 8.0..=48.0), 15.);
        assert_eq!(stepped(48., 1., true, 8.0..=48.0), 48.);
        assert_eq!(stepped(1.65, 0.05, true, 1.0..=3.0), 1.7);
        assert_eq!(stepped(1.65, 0.05, false, 1.0..=3.0), 1.6);
        assert_eq!(stepped(1., 0.05, false, 1.0..=3.0), 1.);
        assert_eq!(stepped(750., 40., true, 320.0..=4000.0), 760.);
    }

    #[test]
    fn extensions_may_be_typed_loosely() {
        assert_eq!(
            split_extensions("txt, .md *.LOG、org　md"),
            ["txt", "md", "log", "org"]
        );
        assert!(split_extensions(" , * .").is_empty());
    }

    #[test]
    fn fonts_are_found_by_parts_of_their_names() {
        let fonts = ["BIZ UDGothic", "BIZ UDPGothic", "Yu Gothic UI"].map(Into::into);
        assert_eq!(matching(&fonts, "biz p"), ["BIZ UDPGothic"]);
        assert_eq!(matching(&fonts, "").len(), 3);
        assert!(matching(&fonts, "mincho").is_empty());
    }
}
