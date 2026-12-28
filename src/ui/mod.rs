//! Main window: its state, actions, key bindings, notices and layout. The window's methods
//! are split by topic into `tabs`, `files`, `disk`, `persistence`, `tree`, `quick_open`,
//! `vault_search`, `settings`, `update`, `go_to_line`, `display`, `encoding_menu`, `tree_edit` and
//! `tree_menu`.

mod action_bar;
mod disk;
mod display;
pub mod editor;
mod encoding_menu;
mod files;
mod find_bar;
mod go_to_line;
mod handover;
mod persistence;
mod platform;
mod preview;
mod prompt;
mod quick_open;
mod settings;
pub mod sidebar;
pub mod status_bar;
pub mod tab_bar;
mod tabs;
mod title_bar;
mod tooltip;
mod tree;
mod tree_edit;
mod tree_menu;
mod update;
mod vault_search;

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{
    Action, App, AppContext as _, Bounds, Context, Div, DragMoveEvent, Entity, ExternalPaths,
    FocusHandle, Focusable, InteractiveElement as _, IntoElement, KeyBinding, MouseButton,
    ParentElement as _, Pixels, Render, Rgba, ScrollHandle, SharedString, Size, Styled as _,
    Subscription, Svg, Task, TitlebarOptions, Window, WindowBounds, WindowOptions, actions, div,
    point, prelude::FluentBuilder, size, svg,
};

use crate::config::{Change, Config};
use crate::document::{Decoded, Encoding, FileStamp, LineEnding, OpenError};
use crate::instance::Inbox;
use crate::markdown;
use crate::session::{SessionStore, TabView, ViewMode};
use crate::theme::{Theme, color, size as dims, text};
use crate::workspace;
use crate::{Boot, SessionAccess, Vault};
use editor::Editor;
use encoding_menu::EncodingMenu;
use files::file_label;
use find_bar::FindBar;
use go_to_line::LineBox;
use preview::Preview;
use quick_open::QuickOpen;
use settings::Settings;
use sidebar::{Sidebar, SidebarResize, Slide};
use status_bar::{Notice, StatusBar, StatusButton, StatusItem, group_digits};
use tab_bar::{Breadcrumb, TabBar, TabDrop, TabItem};
use title_bar::CaptionButtons;
use tree::Tree;
use tree_menu::TreeMenu;
use update::UpdateState;
use vault_search::{Spot, VaultSearch};
use workspace::EntryKind;

const KEY_CONTEXT: &str = "MemorWindow";
const APP_NAME: &str = "memoR";
const UNTITLED: &str = "無題";
/// Typing pauses this long before the session is saved.
const SESSION_SAVE_DELAY: Duration = Duration::from_secs(1);
/// Transient notices in the status bar disappear after this long.
const NOTICE_DURATION: Duration = Duration::from_secs(8);
/// Notices that only confirm what was just asked for, such as a save, go sooner.
const BRIEF_NOTICE_DURATION: Duration = Duration::from_secs(2);
/// How many closed files Ctrl+Shift+T can bring back.
const CLOSED_TABS_KEPT: usize = 20;

actions!(
    memor,
    [
        ToggleSidebar,
        FocusTree,
        NewTab,
        CloseTab,
        ReopenTab,
        NextTab,
        PreviousTab,
        OpenFile,
        Save,
        SaveAs,
        QuickOpenFile,
        SearchVault,
        Find,
        FindAndReplace,
        FindNext,
        FindPrevious,
        GoToLine,
        ZoomIn,
        ZoomOut,
        ResetZoom,
        ToggleSoftWrap,
        ToggleFullWidth,
        ToggleEditLock,
        TogglePreview,
        OpenSettings
    ]
);

/// Ctrl+1 to Ctrl+8 select the tab in that place, counted from 0 here; Ctrl+9 the last one.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = memor, no_json)]
struct SelectTab(usize);

/// One of the built-in SVG icons (see `assets.rs`). An icon takes no color from its parent,
/// so give it a `text_color`.
fn icon(path: &'static str, size: Pixels) -> Svg {
    svg().path(path).flex_none().size(size)
}

/// The line down the left of a selected row, which has to be `relative`. It tells the row from
/// one under the mouse by more than the shade behind it.
fn row_accent() -> Div {
    div()
        .absolute()
        .left_0()
        .top_0()
        .bottom_0()
        .w(crate::theme::size::ROW_ACCENT_WIDTH)
        .bg(color::accent())
}

pub fn init(cx: &mut App) {
    editor::init(cx);
    prompt::init(cx);
    let context = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("ctrl-b", ToggleSidebar, context),
        KeyBinding::new("ctrl-shift-e", FocusTree, context),
        KeyBinding::new("ctrl-t", NewTab, context),
        KeyBinding::new("ctrl-n", NewTab, context),
        KeyBinding::new("ctrl-w", CloseTab, context),
        KeyBinding::new("ctrl-shift-t", ReopenTab, context),
        KeyBinding::new("ctrl-tab", NextTab, context),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, context),
        KeyBinding::new("ctrl-o", OpenFile, context),
        KeyBinding::new("ctrl-s", Save, context),
        KeyBinding::new("ctrl-shift-s", SaveAs, context),
        KeyBinding::new("ctrl-p", QuickOpenFile, context),
        KeyBinding::new("ctrl-shift-f", SearchVault, context),
        // In the text and in the search bar's fields, gpui-base takes Ctrl+F and Ctrl+H first
        // and passes them on; see `on_search_shortcuts` in `render`.
        KeyBinding::new("ctrl-f", Find, context),
        KeyBinding::new("ctrl-h", FindAndReplace, context),
        KeyBinding::new("f3", FindNext, context),
        KeyBinding::new("shift-f3", FindPrevious, context),
        KeyBinding::new("ctrl-g", GoToLine, context),
        // Ctrl+= on a US keyboard and Ctrl+; on a Japanese one press the key marked "+";
        // with Shift, or on the numeric keypad, it arrives as Ctrl++.
        KeyBinding::new("ctrl-=", ZoomIn, context),
        KeyBinding::new("ctrl-;", ZoomIn, context),
        KeyBinding::new("ctrl-+", ZoomIn, context),
        KeyBinding::new("ctrl--", ZoomOut, context),
        KeyBinding::new("ctrl-0", ResetZoom, context),
        KeyBinding::new("alt-z", ToggleSoftWrap, context),
        KeyBinding::new("alt-w", ToggleFullWidth, context),
        KeyBinding::new("alt-l", ToggleEditLock, context),
        KeyBinding::new("ctrl-e", TogglePreview, context),
        // gpui-base's fields have Ctrl+E for the end of the line, as End does already.
        KeyBinding::new("ctrl-e", TogglePreview, Some("MemorWindow > Input")),
        KeyBinding::new("ctrl-,", OpenSettings, context),
    ]);
    let digits = [
        "ctrl-1", "ctrl-2", "ctrl-3", "ctrl-4", "ctrl-5", "ctrl-6", "ctrl-7", "ctrl-8",
    ];
    cx.bind_keys(
        (digits.into_iter().enumerate())
            .chain([(usize::MAX, "ctrl-9")])
            .map(|(index, keys)| KeyBinding::new(keys, SelectTab(index), context)),
    );
}

/// Where the window first opens: the default size, shrunk when the screen's work area is too
/// small to show it whole, and centered in that area. The window draws its own title bar, so
/// the bounds GPUI places are the whole window. Without shrinking, a 1080p screen at 150%
/// scale would push the tab bar, which is the title bar, above the top of the screen, where
/// the window cannot be dragged, and hide the status bar behind the taskbar.
fn initial_window_bounds(work_area: Bounds<Pixels>) -> Bounds<Pixels> {
    let margin = dims::WINDOW_SCREEN_MARGIN;
    let room_width = work_area.size.width - margin * 2.;
    let room_height = work_area.size.height - margin * 2.;
    let window_size = size(
        dims::WINDOW_WIDTH
            .min(room_width)
            .max(dims::WINDOW_MIN_WIDTH),
        dims::WINDOW_HEIGHT
            .min(room_height)
            .max(dims::WINDOW_MIN_HEIGHT),
    );
    let center = work_area.center();
    let origin = point(
        center.x - window_size.width * 0.5,
        center.y - window_size.height * 0.5,
    );
    Bounds::new(origin, window_size)
}

pub fn open_main_window(boot: Boot, cx: &mut App) {
    let bounds = match cx.primary_display() {
        Some(display) => initial_window_bounds(display.visible_bounds()),
        None => Bounds::centered(None, size(dims::WINDOW_WIDTH, dims::WINDOW_HEIGHT), cx),
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(dims::WINDOW_MIN_WIDTH, dims::WINDOW_MIN_HEIGHT)),
        // The tab bar is the title bar (see `title_bar`). The title stays for the taskbar and
        // Alt+Tab.
        titlebar: Some(TitlebarOptions {
            title: Some(APP_NAME.into()),
            appears_transparent: true,
            ..Default::default()
        }),
        app_id: Some(APP_NAME.into()),
        ..Default::default()
    };
    let opening = cx.open_window(options, |window, cx| {
        platform::force_dark_frame(window);
        cx.new(|cx| MemorWindow::new(boot, window, cx))
    });
    // Without a window there is nothing to close, so quit instead of lingering invisibly.
    cx.spawn(async move |cx| {
        if let Err(error) = opening.await {
            eprintln!("memoR: failed to open the window: {error:?}");
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
    cx.activate(true);
}

/// One tab: a document plus the state of its editor.
struct Tab {
    /// Stable across sessions; names the tab's buffer file.
    id: String,
    path: Option<PathBuf>,
    encoding: Encoding,
    /// The user picked `encoding`, so the file is read in it instead of being guessed again.
    encoding_picked: bool,
    /// Part of the file did not decode and shows as U+FFFD, so saving over it loses those
    /// bytes.
    lossy: bool,
    line_ending: LineEnding,
    /// Has changes that are not in the file on disk.
    dirty: bool,
    /// Bumped on every edit, so a save that raced with typing does not clear `dirty`.
    version: u64,
    /// Bumped when the file is read again in place of the text, so a save that took the old
    /// text leaves the tab alone afterwards.
    generation: u64,
    body: Body,
    /// The number of the latest save that took this tab's text. Only that save updates the
    /// tab when it ends.
    last_save: u64,
    /// Saves of this tab whose text is taken but not yet written. Reading the file again
    /// waits for them, or it would show the file as it was before.
    writing: Rc<Cell<usize>>,
    /// Closing was asked for before the text was loaded; ask again once it is.
    close_requested: bool,
    /// Closing was asked for while the file was being written; ask again once it is.
    close_waits: bool,
    /// The file as the text was last read from or written to it. `None` for an untitled tab,
    /// a tab not loaded yet, or unsaved text restored from a session that did not record it.
    disk: Option<FileStamp>,
    /// The save number (`MemorWindow::save_serial`) when `disk` was taken. A later write by
    /// this memoR has a higher number, so finding its bytes on disk is no other program's
    /// doing; a lower one may be older than what the tab read since.
    disk_since: u64,
    /// What another program did to the file, once the user has been told; cleared when the
    /// tab reads or writes the file. Stops the same news being told at every return.
    external: Option<External>,
    view: TabView,
}

/// What another program did to a tab's file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum External {
    Changed(FileStamp),
    Missing,
}

/// Put off until the running check of files ends (see `MemorWindow::checking`).
enum AfterCheck {
    CloseTab(String),
    /// One of several closed at once, which stays if it has become unsaved.
    SettleTab(String),
    CloseWindow,
}

enum Body {
    Ready {
        editor: Entity<Editor>,
        /// The same text as Markdown, idle until it is shown.
        preview: Entity<Preview>,
        _subscriptions: [Subscription; 2],
    },
    /// Not read yet: restored from the session and never shown in this run.
    Unloaded {
        from_buffer: bool,
        cursor: usize,
    },
    Loading {
        from_buffer: bool,
        cursor: usize,
    },
    /// The saved text could not be read. The buffer file is left alone so it is not lost.
    Unreadable,
}

impl Body {
    /// The text is not what the tab's file holds, so no edit makes the tab clean until it
    /// is saved.
    fn forget_saved(&self, cx: &mut App) {
        if let Body::Ready { editor, .. } = self {
            editor.update(cx, |editor, _| editor.forget_saved());
        }
    }
}

impl Tab {
    fn new(
        id: String,
        path: Option<PathBuf>,
        encoding: Encoding,
        line_ending: LineEnding,
        body: Body,
    ) -> Self {
        Self {
            id,
            path,
            encoding,
            encoding_picked: false,
            lossy: false,
            line_ending,
            dirty: false,
            version: 0,
            generation: 0,
            body,
            last_save: 0,
            writing: Rc::default(),
            close_requested: false,
            close_waits: false,
            disk: None,
            disk_since: 0,
            external: None,
            view: TabView::default(),
        }
    }

    /// Shows `body`, a text that was just read, under the tab's edit lock. A preview stays at
    /// the line it was at.
    fn set_body(&mut self, body: Body, cx: &mut App) {
        let line = self
            .previewed()
            .map(|preview| preview.read(cx).top_line(cx));
        self.body = body;
        if let Some(editor) = self.editor() {
            editor.update(cx, |editor, cx| editor.set_locked(self.view.locked, cx));
        }
        if let (Some(line), Some(preview)) = (line, self.previewed()) {
            preview.update(cx, |preview, cx| preview.show_line(line, cx));
        }
    }

    /// Whether the text can be shown as Markdown: that of a Markdown file, and of an untitled
    /// tab, which may become one.
    fn can_preview(&self) -> bool {
        self.path.as_deref().is_none_or(markdown::is_markdown)
    }

    /// Gives the tab the file it now belongs to. One of a kind that has no preview goes back to
    /// the text, at the same lines, and stays there should it become Markdown again.
    fn set_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut App) {
        let place = self.place_in_text(cx);
        let reading =
            (self.previewed()).is_some_and(|preview| preview.read(cx).is_focused(window, cx));
        self.path = Some(path);
        self.view.mode = self.mode();
        if self.previewed().is_none()
            && let Some(editor) = self.editor()
        {
            editor.update(cx, |editor, cx| {
                if let Some(line) = place {
                    editor.scroll_line_to_top(line, window, cx);
                }
                if reading {
                    editor.focus(window, cx);
                }
            });
        }
    }

    /// The line the text has to be scrolled to when it takes the place of the preview, unless it
    /// still is where it was left.
    fn place_in_text(&self, cx: &App) -> Option<usize> {
        let preview = self.previewed()?.read(cx);
        if self.editor()?.read(cx).was_shown(cx) {
            preview.scrolled_to(cx)
        } else {
            // Read again or restored while the preview was open.
            Some(preview.top_line(cx))
        }
    }

    /// What of the text is on screen.
    fn mode(&self) -> ViewMode {
        if self.can_preview() {
            self.view.mode
        } else {
            ViewMode::Edit
        }
    }

    /// The preview, while it is shown.
    fn previewed(&self) -> Option<&Entity<Preview>> {
        match &self.body {
            Body::Ready { preview, .. } if self.mode().shows_preview() => Some(preview),
            _ => None,
        }
    }

    fn title(&self) -> SharedString {
        match self.path.as_deref().and_then(Path::file_name) {
            Some(name) => name.to_string_lossy().into_owned().into(),
            None => UNTITLED.into(),
        }
    }

    fn editor(&self) -> Option<&Entity<Editor>> {
        match &self.body {
            Body::Ready { editor, .. } => Some(editor),
            _ => None,
        }
    }

    /// The tab's text is the only copy now (its file is gone, or no longer readable as
    /// text): it stays unsaved, even after undoing back to it, so the session keeps it and
    /// closing the tab asks first. Returns whether the tab had nothing unsaved before.
    fn keep_as_only_copy(&mut self, cx: &mut App) -> bool {
        self.body.forget_saved(cx);
        !std::mem::replace(&mut self.dirty, true)
    }

    /// Untitled tabs and tabs with unsaved changes keep their text in the session.
    fn has_buffer(&self) -> bool {
        self.dirty || self.path.is_none()
    }

    /// The encoding to read the file in: the one the user picked, or `None` to guess.
    fn read_encoding(&self) -> Option<Encoding> {
        self.encoding_picked.then_some(self.encoding)
    }

    /// Takes on how a file that was just read is stored, and remembers it as read when saves
    /// up to `save_serial` had been numbered.
    fn take_format(&mut self, decoded: &Decoded, save_serial: u64) {
        self.encoding = decoded.encoding;
        self.line_ending = decoded.line_ending;
        self.lossy = decoded.lossy;
        self.disk = decoded.stamp;
        self.disk_since = save_serial;
        self.external = None;
    }
}

/// Where the text stands between the sidebar and the window's right edge. The breadcrumb lines
/// up with it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextColumn {
    /// The widest it gets. It is narrower where there is less room.
    width: Pixels,
    /// How wide the line numbers beside it are, with the gap before the text; 0 without them.
    gutter: Pixels,
    /// How far in it starts while the sidebar slides; in the middle at other times.
    left: Option<Pixels>,
}

impl TextColumn {
    fn centered(width: Pixels, gutter: Pixels) -> Self {
        Self {
            width,
            gutter,
            left: None,
        }
    }

    /// The least room left of the text. The line numbers hang in the margin, so where that is
    /// wide enough already the text stays in the place it has without them.
    fn margin(gutter: Pixels) -> Pixels {
        if gutter > Pixels::ZERO {
            dims::EDITOR_MIN_PADDING_X.max(gutter + dims::LINE_NUMBER_EDGE)
        } else {
            dims::EDITOR_MIN_PADDING_X
        }
    }

    /// While `sidebar` slides beside the text in a window `viewport` wide. The column keeps the
    /// width it has with the sidebar open, so the text wraps anew once at most instead of on
    /// every frame, and its left edge moves from the one place to the other without a jump.
    fn sliding(
        width: Pixels,
        gutter: Pixels,
        viewport: Pixels,
        sidebar: Pixels,
        openness: f32,
    ) -> Self {
        let margin = Self::margin(gutter);
        let fit = |area: Pixels| width.min(area - margin - dims::EDITOR_MIN_PADDING_X);
        let left = |area: Pixels| ((area - fit(area)) / 2.).max(margin);
        let (open, closed) = (viewport - sidebar, viewport);
        Self {
            width: fit(open),
            gutter,
            left: Some((left(closed) + (left(open) - left(closed)) * openness).round()),
        }
    }

    /// How much is left right of the text in a row `area` wide.
    fn space_right(self, area: Pixels) -> Pixels {
        let margin = Self::margin(self.gutter);
        let width = self
            .width
            .min(area - margin - dims::EDITOR_MIN_PADDING_X)
            .max(Pixels::ZERO);
        let left = self.left.unwrap_or(((area - width) / 2.).max(margin));
        area - left - width
    }

    /// Puts `column` in its place in `area`, a row.
    fn place(self, area: Div, column: Div) -> Div {
        let column = column.w(self.width).min_w_0();
        let space = |least: Pixels| div().flex_1().min_w(least);
        match self.left {
            Some(left) => area
                .child(div().flex_none().w(left))
                .child(column)
                .child(space(dims::EDITOR_MIN_PADDING_X)),
            // The spaces share what is left over, so the column is in the middle unless the
            // line numbers need more than their half.
            None => area
                .child(space(Self::margin(self.gutter)))
                .child(column)
                .child(space(dims::EDITOR_MIN_PADDING_X)),
        }
    }
}

pub struct MemorWindow {
    focus_handle: FocusHandle,
    /// Held by the part of the sidebar under its header, so the keys reach the tree.
    tree_focus: FocusHandle,
    /// The user wants the sidebar: what `Ctrl+B` turns on and off, and what the session keeps.
    /// A window too narrow for it beside the text hides it meanwhile.
    sidebar_open: bool,
    /// In a window too narrow for the sidebar beside the text, the sidebar is open over the
    /// text (see `sidebar::overlay_width`). Implies `sidebar_open`; dropped once the window
    /// is wide enough, where the sidebar goes beside the text again.
    sidebar_overlay: bool,
    /// The sidebar is on its way open or closed; `sidebar_open` already says which.
    sidebar_slide: Option<Slide>,
    /// The width chosen by dragging the sidebar's edge. A narrow window shows the sidebar
    /// narrower, without changing this.
    sidebar_width: Pixels,
    /// How far right of the sidebar's border its edge was pressed (see
    /// `sidebar::resize_handle`).
    sidebar_grab: Rc<Cell<Pixels>>,
    /// The sidebar state saved for the other mode, written back unchanged.
    other_sidebar_open: bool,
    /// Vault mode's root folder; `None` in Notepad mode.
    vault_root: Option<PathBuf>,
    /// Which files the tree, Ctrl+P and the Vault search list.
    file_filter: workspace::FileFilter,
    tree: Option<Tree>,
    /// The sidebar has just opened, so the tree reads its folders again.
    tree_stale: bool,
    /// Numbers folder reads, so only the newest read of a folder is kept.
    tree_reads: u64,
    /// Counts the changes of what is listed: other extensions, or another Vault. A folder read
    /// under the older rules along with a rename, say, is read again.
    listing_rules: u64,
    quick_open: Option<(Entity<QuickOpen>, Subscription)>,
    /// The Vault search (Ctrl+Shift+F), while it is open.
    vault_search: Option<(Entity<VaultSearch>, Subscription)>,
    /// What the Vault search last searched for, which it shows again when it next opens.
    last_vault_query: String,
    /// Where a file opened from the Vault search puts the caret once its text is in, by
    /// [`files::path_key`].
    pending_spot: Option<(String, Spot)>,
    /// The Ctrl+G box, while it is open.
    go_to_line: Option<(Entity<LineBox>, Subscription)>,
    encoding_menu: Option<(Entity<EncodingMenu>, Subscription)>,
    /// The tree's menu, while it is open.
    tree_menu: Option<(Entity<TreeMenu>, Subscription)>,
    /// A tab's menu, while it is open.
    tab_menu: Option<(Entity<TreeMenu>, Subscription)>,
    /// The item being renamed from the tree, and its new path, from the moment the new name
    /// is sent to the disk until its tabs follow it. Saves of files at or inside either
    /// wait, and so does closing the window, which would record the tabs under the old name.
    /// One change at a time: renaming and moving to the Recycle Bin wait for each other.
    renaming: Option<(PathBuf, PathBuf)>,
    /// The item on its way to the Recycle Bin. Delete waits for it, and so do saves of files
    /// at or inside it and closing the window, as with `renaming`.
    trashing: Option<PathBuf>,
    /// Closing the window waits for `renaming` or `trashing` to finish.
    close_after_file_op: bool,
    /// Numbers the changes made from the tree's name field.
    file_op_serial: u64,
    /// Saves under way, in all tabs, closed ones too, from the start to the end, questions
    /// included. A rename or a move to the Recycle Bin waits for them: a save as a new file
    /// could be writing to, or about to write to, the name or the folder in question.
    saves_running: Rc<Cell<usize>>,
    /// Where the status bar last drew the encoding, which the encoding list opens above.
    encoding_anchor: Rc<Cell<Bounds<Pixels>>>,
    /// The search bar, made the first time it opens. It is kept while closed, with its query
    /// for F3.
    find: Option<FindBar>,
    /// Vault files from the last finished scan, for Ctrl+P.
    vault_files: Option<Arc<Vec<String>>>,
    /// Stops the scan in flight when a newer one starts.
    vault_scan: Option<Arc<AtomicBool>>,
    tabs: Vec<Tab>,
    /// Files whose tabs were closed in this run, the latest last, for Ctrl+Shift+T.
    closed_tabs: Vec<PathBuf>,
    active: usize,
    tab_scroll: ScrollHandle,
    /// The settings in use.
    config: Config,
    /// Changes to `config` that the file does not have yet.
    unsaved_config: Vec<Change>,
    saving_config: bool,
    /// Closing the window waits for the settings to be written.
    close_after_config: bool,
    /// config.toml could not be read, so the defaults are in use. The first change sets the
    /// file aside.
    config_broken: bool,
    /// Wrapping goes into the session, as earlier versions kept it there and config.toml has
    /// not taken it over yet.
    wrap_in_session: bool,
    settings: Option<(Entity<Settings>, Subscription)>,
    update_state: UpdateState,
    /// The new version's installer, once downloaded.
    installer: Option<crate::update::Installer>,
    /// The window is closing so that `installer` can run.
    install_on_close: bool,
    /// Vault mode is on, but its folder is not there, so the window runs in Notepad mode.
    vault_missing: bool,
    /// The look for the Vault's folder after the settings changed.
    vault_switch: Option<Task<()>>,
    /// Touchpad scrolling with Ctrl held that has not yet added up to a step of zoom.
    wheel_zoom: f32,
    /// How far the touchpad pinch has gone towards the next zoom step, as the logarithm of
    /// its scale.
    pinch_zoom: f32,
    /// `None` when another memoR owns the session; this window then asks before discarding.
    store: Option<Arc<SessionStore>>,
    session_seq: u64,
    pending_session_save: Option<Task<()>>,
    /// A condition that lasts, such as a broken config.toml.
    standing_notice: Option<Notice>,
    /// `standing_notice` is about the settings, which can be put right in this run.
    standing_from_config: bool,
    notice: Option<Notice>,
    notice_timer: Option<Task<()>>,
    /// Counts the times a tab was picked, a file asked for or the settings opened, so that a
    /// file read slowly does not come up over what was picked since.
    pick_serial: u64,
    /// Counts the notices shown, to tell which came first.
    notice_serial: u64,
    /// Folder for the next open or save dialog.
    last_dir: Option<PathBuf>,
    /// Numbers saves in the order their text was taken, across all tabs.
    save_serial: u64,
    /// For each file, the number of the save that last wrote it and the stamp it left. Each
    /// file's entry is held while writing it, so saves of a file run one at a time and older
    /// text never lands after newer text, even from a tab that has closed since or another
    /// tab showing the same file.
    written: files::WrittenFiles,
    /// The check for files changed by other programs, started when the window last came to
    /// the front. A newer check replaces it.
    disk_check: Option<Task<()>>,
    /// A check is running: closing a tab with nothing unsaved waits for it, as the check may
    /// find that the tab's text is the only copy left.
    checking: bool,
    /// What was put off until the running check ends.
    after_check: Vec<AfterCheck>,
    /// Windows' own file dialogs open now. They are not GPUI prompts, so
    /// `Window::has_active_prompt` does not see them.
    native_dialogs: Rc<Cell<usize>>,
    /// Files that a second memoR handed over while a dialog was open, opened once it closes.
    handed_over: Vec<PathBuf>,
    /// Waiting for the dialog to close before opening `handed_over`.
    handover_waiting: bool,
    /// Where files from memoR started again arrive. Shut when the window closes, so that a
    /// later start opens its own window instead of handing files to one that is going away.
    inbox: Option<Rc<Inbox>>,
    _handover: Option<Task<()>>,
    closing: bool,
    closed: bool,
    window_title: String,
    /// Window size at the last render, to keep the active tab in view after a resize.
    viewport: Size<Pixels>,
    /// Which tabs kept the close button's place at the last render, so shrink less (see
    /// `tab_bar::tab_min_width`): a tab that starts or stops doing so moves those after it.
    tab_floors: Vec<bool>,
    /// How the tabs overflowed at the last render, which decides the scroll arrows.
    tab_overflow: tab_bar::Overflow,
    /// Where the tab being dragged would land, while one is dragged over the tab bar.
    tab_drop: Option<TabDrop>,
    next_tab_serial: u64,
    /// Counts changes that the session should record (edits, tabs, the sidebar), so closing
    /// can tell whether anything changed while it saved.
    session_changes: u64,
    _subscriptions: Vec<Subscription>,
}

impl MemorWindow {
    fn new(boot: Boot, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            // GPUI repaints the frame to follow the system theme; keep it dark.
            cx.observe_window_appearance(window, |_, window, _| platform::force_dark_frame(window)),
            // Other programs may have changed open files while the window was behind them.
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.check_files(window, cx);
                }
            }),
            // When the focused element goes away, typing goes back to the editor. A dialog
            // opened from Ctrl+P, for one, hands focus back to the Ctrl+P field on closing,
            // and that field is gone by then. GPUI calls this mid-draw and draws no new frame
            // for focus moved here, so the editor would not get text input until the next
            // redraw; moving focus after the draw schedules one.
            cx.on_focus_lost(window, |_, window, cx| {
                let lost = window.focused(cx);
                cx.defer_in(window, move |this, window, cx| {
                    // Leave focus alone if something took it in the meantime.
                    if window.focused(cx) == lost {
                        this.focus_active(window, cx);
                    }
                })
            }),
        ];
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            this.update(cx, |this, cx| this.should_close(window, cx))
                .unwrap_or(true)
        });

        let config_notice = (boot.config_broken)
            .then(|| Notice::error("設定を読み込めなかったため、既定の設定で起動しました。"));
        let (store, session_notice) = match boot.session {
            SessionAccess::Owned(store) => (Some(store), None),
            // Nothing failed: another window owns the session.
            SessionAccess::Locked => (
                None,
                Some(Notice::info(
                    "別のmemoRが起動中のため、このウィンドウの内容は次回起動時に復元しません。",
                )),
            ),
            SessionAccess::Unavailable(_) => (
                None,
                Some(Notice::error(
                    "書きかけの内容は次回復元できないため、閉じるときに保存するか確認します。",
                )),
            ),
        };
        let vault_missing = matches!(boot.vault, Vault::Missing);
        let (vault_root, vault_notice) = match boot.vault {
            Vault::Off => (None, None),
            Vault::Ready(root) => (Some(root), None),
            Vault::Missing => (
                None,
                Some(Notice::error(
                    "Vaultのフォルダが見つからないため、メモ帳モードで起動しました。",
                )),
            ),
        };
        // A broken config.toml turns Vault mode off, so at most one of these two is set.
        let config_notice = config_notice.or(vault_notice);
        // Text that will not be restored matters more than the config, so the session
        // notice stays; a config problem is then shown for a while instead.
        let standing_from_config = session_notice.is_none() && config_notice.is_some();
        let (standing_notice, config_notice) = match session_notice {
            Some(notice) => (Some(notice), config_notice),
            None => (config_notice, None),
        };

        let mut this = Self {
            focus_handle: cx.focus_handle(),
            tree_focus: cx.focus_handle(),
            // Vault mode shows the tree by default; Notepad mode starts with just the text.
            sidebar_open: vault_root.is_some(),
            sidebar_overlay: false,
            sidebar_slide: None,
            sidebar_width: dims::SIDEBAR_WIDTH,
            sidebar_grab: Rc::default(),
            other_sidebar_open: vault_root.is_none(),
            vault_root,
            file_filter: workspace::FileFilter::new(&boot.config.files.extensions),
            tree: None,
            tree_stale: true,
            tree_reads: 0,
            listing_rules: 0,
            quick_open: None,
            vault_search: None,
            last_vault_query: String::new(),
            pending_spot: None,
            go_to_line: None,
            encoding_menu: None,
            tree_menu: None,
            tab_menu: None,
            renaming: None,
            trashing: None,
            close_after_file_op: false,
            file_op_serial: 0,
            saves_running: Rc::default(),
            encoding_anchor: Rc::default(),
            find: None,
            vault_files: None,
            vault_scan: None,
            tabs: Vec::new(),
            closed_tabs: Vec::new(),
            active: 0,
            tab_scroll: ScrollHandle::new(),
            config: boot.config,
            unsaved_config: Vec::new(),
            saving_config: false,
            close_after_config: false,
            config_broken: boot.config_broken,
            wrap_in_session: false,
            settings: None,
            update_state: UpdateState::Unknown,
            installer: None,
            install_on_close: false,
            vault_missing,
            vault_switch: None,
            wheel_zoom: 0.,
            pinch_zoom: 0.,
            store,
            session_seq: 0,
            pending_session_save: None,
            standing_notice,
            standing_from_config,
            notice: None,
            notice_timer: None,
            pick_serial: 0,
            notice_serial: 0,
            last_dir: None,
            save_serial: 0,
            written: Arc::default(),
            disk_check: None,
            checking: false,
            after_check: Vec::new(),
            native_dialogs: Rc::default(),
            handed_over: Vec::new(),
            handover_waiting: false,
            inbox: None,
            _handover: None,
            closing: false,
            closed: false,
            window_title: String::new(),
            viewport: Size::default(),
            tab_floors: Vec::new(),
            tab_overflow: tab_bar::Overflow::default(),
            tab_drop: None,
            next_tab_serial: 0,
            session_changes: 0,
            _subscriptions: subscriptions,
        };

        if let Some(notice) = config_notice {
            this.show_notice(notice, cx);
        }
        if boot.restore_failed {
            this.show_notice(
                Notice::error("前回のタブを復元できず、空の状態で起動しました。"),
                cx,
            );
        }
        if let Some(file) = boot.restored {
            this.restore(file, boot.active_body, window, cx);
        }
        for (path, result) in boot.cli_files {
            match result {
                Ok(decoded) => this.add_file_tab(path, decoded, false, window, cx),
                Err(error) => this.show_open_error(&path, &error, cx),
            }
        }
        if this.tabs.is_empty() {
            this.push_untitled(window, cx);
        }
        this.activate(this.active, window, cx);
        if let Some(inbox) = boot.handover {
            let inbox = Rc::new(inbox);
            this.inbox = Some(inbox.clone());
            this._handover = Some(this.receive_handovers(inbox, window, cx));
        }
        this.start_updates(cx);
        this
    }

    // ---- notices ------------------------------------------------------------------------

    fn show_notice(&mut self, notice: Notice, cx: &mut Context<Self>) {
        self.show_notice_for(notice, NOTICE_DURATION, cx);
    }

    fn show_brief_notice(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.show_notice_for(Notice::done(text), BRIEF_NOTICE_DURATION, cx);
    }

    fn show_notice_for(&mut self, notice: Notice, duration: Duration, cx: &mut Context<Self>) {
        self.notice = Some(notice);
        self.notice_serial += 1;
        self.notice_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(duration).await;
            this.update(cx, |this, cx| {
                this.notice = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn show_open_error(&mut self, path: &Path, error: &OpenError, cx: &mut Context<Self>) {
        // A spot the Vault search left for this file is not for a later opening of it.
        if (self.pending_spot.as_ref()).is_some_and(|(key, _)| *key == files::path_key(path)) {
            self.pending_spot = None;
        }
        let name = file_label(path);
        let message = match error {
            OpenError::NotText => {
                format!("「{name}」はテキストファイルではないため、開けませんでした。")
            }
            OpenError::Io(error) if error.kind() == std::io::ErrorKind::NotFound => {
                format!("「{name}」が見つかりませんでした。")
            }
            OpenError::Folder => format!("「{name}」はフォルダのため、開けませんでした。"),
            OpenError::Io(_) => format!("「{name}」を開けませんでした。"),
        };
        self.show_notice(Notice::error(message), cx);
    }

    // ---- sidebar ------------------------------------------------------------------------

    fn toggle_sidebar(&mut self, _: &ToggleSidebar, window: &mut Window, cx: &mut Context<Self>) {
        self.set_sidebar_open(!self.sidebar_shown(window), window, cx);
    }

    /// Whether the sidebar is on screen, beside the text or over it.
    fn sidebar_shown(&self, window: &Window) -> bool {
        let docked = sidebar::docked_width(self.sidebar_width, window.viewport_size().width);
        self.sidebar_open && (docked.is_some() || self.sidebar_overlay)
    }

    fn set_sidebar_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        // Keys pressed in a closed sidebar would go nowhere.
        if !open && self.tree_focus.contains_focused(window, cx) {
            self.focus_active(window, cx);
        }
        // Files may have changed while it was closed; there is no file watching in v0.1.
        self.tree_stale |= open && !self.sidebar_shown(window);
        self.slide_sidebar(open, window);
        self.sidebar_open = open;
        // Over the text if the window is too narrow for it beside the text; `render` drops
        // this otherwise.
        self.sidebar_overlay = open;
        self.sync_tree(cx);
        // The tab bar's width changes with the sidebar.
        self.tab_scroll.scroll_to_item(self.active);
        self.schedule_session_save(cx);
        cx.notify();
    }

    /// Closes the sidebar laid over the text, if it is, leaving `sidebar_open` alone: it goes
    /// once it has served, so the text shows again, and comes back beside the text when the
    /// window is wide enough. The keys go back to the text.
    fn close_sidebar_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.sidebar_overlay || !self.sidebar_shown(window) {
            return;
        }
        if self.tree_focus.contains_focused(window, cx) {
            self.focus_active(window, cx);
        }
        self.slide_sidebar(false, window);
        self.sidebar_overlay = false;
        cx.notify();
    }

    /// Starts moving the sidebar open or closed from where it is now. Call it before changing
    /// whether it is shown. It does not move with "Animation effects" off in Windows.
    fn slide_sidebar(&mut self, open: bool, window: &Window) {
        let now = Instant::now();
        let from = match &self.sidebar_slide {
            Some(slide) => slide.openness(now),
            None if self.sidebar_shown(window) => 1.,
            None => 0.,
        };
        let slide = Slide::new(from, open, now);
        self.sidebar_slide = (!slide.done(now) && !platform::animations_off()).then_some(slide);
    }

    fn set_sidebar_width(&mut self, width: Pixels, cx: &mut Context<Self>) {
        if width == self.sidebar_width {
            return;
        }
        self.sidebar_width = width;
        // The tab bar's width changes with the sidebar.
        self.tab_scroll.scroll_to_item(self.active);
        self.schedule_session_save(cx);
        cx.notify();
    }

    /// Follows the pointer while the sidebar's edge is dragged.
    fn drag_sidebar_edge(
        &mut self,
        event: &DragMoveEvent<SidebarResize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.resize_sidebar_to(event.event.position.x, window, cx);
    }

    /// Puts the sidebar's border where the pointer at `pointer_x` drags it.
    fn resize_sidebar_to(
        &mut self,
        pointer_x: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let x = pointer_x - self.sidebar_grab.get();
        let window_width = window.viewport_size().width;
        if let Some(width) = sidebar::width_after_drag(self.sidebar_width, x, window_width) {
            self.set_sidebar_width(width, cx);
        }
    }

    /// The scrim of the dialog or box open over the window, if it has one, for the title bar
    /// to lay over its tabs and buttons, which cannot be used meanwhile.
    fn title_bar_scrim(&self, window: &Window) -> Option<Rgba> {
        if window.has_active_prompt() {
            Some(color::scrim())
        } else if self.quick_open.is_some()
            || self.vault_search.is_some()
            || self.go_to_line.is_some()
            || self.settings.is_some()
        {
            Some(color::quick_open_scrim())
        } else {
            None
        }
    }

    fn sync_window_title(&mut self, window: &mut Window) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let marker = if tab.dirty { "*" } else { "" };
        let title = format!("{marker}{} - {APP_NAME}", tab.title());
        if title != self.window_title {
            window.set_window_title(&title);
            self.window_title = title;
        }
    }
}

impl Focusable for MemorWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for MemorWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_window_title(window);
        let scrim = self.title_bar_scrim(window);
        let viewport = window.viewport_size();
        let docked_width = sidebar::docked_width(self.sidebar_width, viewport.width);
        if docked_width.is_some() || !self.sidebar_open {
            self.sidebar_overlay = false;
        } else if self.tree_focus.contains_focused(window, cx) {
            // Narrowing the window while the keys are in the tree, or in a name typed there,
            // keeps it on screen.
            self.sidebar_overlay = true;
        }
        let sidebar_shown = self.sidebar_open && (docked_width.is_some() || self.sidebar_overlay);
        let now = Instant::now();
        let was_sliding = self.sidebar_slide.is_some();
        // A window resized on the way may no longer have the sidebar beside the text, or may
        // have it there again.
        self.sidebar_slide =
            (self.sidebar_slide).filter(|slide| viewport == self.viewport && !slide.done(now));
        let slide = self.sidebar_slide;
        let openness = match &slide {
            Some(slide) => {
                window.request_animation_frame();
                slide.openness(now)
            }
            None if sidebar_shown => 1.,
            None => 0.,
        };
        let docked_slide = slide.filter(|_| docked_width.is_some());
        // The tab bar holds the sidebar toggle while the sidebar is not beside the text; the
        // sidebar over the text covers it with its own, so the tabs stay put. While the sidebar
        // slides, the window draws the toggle over both, so it neither moves nor fades.
        let tab_bar_toggle = docked_width.is_none() || (!sidebar_shown && docked_slide.is_none());
        // Resizing the window, the scroll arrows appearing, or an earlier tab growing or
        // shrinking, moves the tabs and can push the active tab out of view.
        let floors: Vec<bool> = (self.tabs.iter().enumerate())
            .map(|(index, tab)| index == self.active || tab.dirty)
            .collect();
        let arrows_width = tab_bar::arrows_width(window, tab_bar_toggle);
        let overflow =
            tab_bar::Overflow::read(&self.tab_scroll, self.tab_overflow.arrows, arrows_width);
        if viewport != self.viewport
            || was_sliding
            || overflow.arrows != self.tab_overflow.arrows
            || floors != self.tab_floors
        {
            self.viewport = viewport;
            self.tab_floors = floors;
            self.tab_scroll.scroll_to_item(self.active);
        }
        self.tab_overflow = overflow;
        // A drag that ended outside the tab bar leaves no drop to tell about.
        if !cx.has_active_drag() {
            self.tab_drop = None;
        }
        // The tab bar is drawn from the previous frame's layout. Once this frame is laid out,
        // check again and draw once more if the arrows would change; otherwise they would
        // wait for the next input.
        let scroll = self.tab_scroll.clone();
        let this = cx.weak_entity();
        window.on_next_frame(move |window, cx| {
            let arrows_width = tab_bar::arrows_width(window, tab_bar_toggle);
            if tab_bar::Overflow::read(&scroll, overflow.arrows, arrows_width) != overflow {
                this.update(cx, |_, cx| cx.notify()).ok();
            }
        });
        let tree = (sidebar_shown || slide.is_some()).then(|| {
            let title =
                (self.tree.as_ref()).map(|tree| SharedString::from(file_label(tree.root())));
            (title, self.tree_element(window, cx))
        });
        self.follow_active_tab(window, cx);
        self.reveal_selected_match(window);
        let find_bar = self.find_bar_element(window, cx);
        let wheel_zoom = self.wheel_zoom_listener(cx);
        let theme = Theme::global(cx).clone();
        let active = self.tabs.get(self.active);
        let gutter = active
            .and_then(Tab::editor)
            .filter(|_| self.config.editor.line_numbers)
            .filter(|_| active.is_some_and(|tab| tab.mode().shows_text()))
            .map_or(Pixels::ZERO, |editor| {
                editor::gutter_width(editor.read(cx).stats().lines, &theme, window)
            });
        let width = if active.is_some_and(|tab| tab.view.full_width) {
            // It gives way to the margins.
            viewport.width
        } else {
            theme.column_width()
        };
        let column = match docked_width.filter(|_| docked_slide.is_some()) {
            Some(sidebar) => TextColumn::sliding(width, gutter, viewport.width, sidebar, openness),
            None => TextColumn::centered(width, gutter),
        };

        let mut status: Vec<StatusItem> = Vec::new();
        if let Some(tab) = active {
            let encoding = SharedString::from(tab.encoding.label());
            if let Some(editor) = tab.editor() {
                let editor = editor.read(cx);
                let stats = editor.stats();
                // The caret and what it selected are out of sight in the preview.
                let has_caret = tab.mode().shows_text();
                if has_caret {
                    let (line, column) = editor.caret_line_column(cx);
                    status.push(
                        SharedString::from(format!(
                            "行 {}、列 {}",
                            group_digits(line),
                            group_digits(column)
                        ))
                        .into(),
                    );
                }
                let chars = group_digits(stats.chars);
                let selected = if has_caret {
                    editor.selected_chars(cx)
                } else {
                    0
                };
                let chars = match selected {
                    0 => format!("{chars} 文字"),
                    selected => format!("{chars} 文字中 {} 文字を選択", group_digits(selected)),
                };
                status.push(SharedString::from(chars).into());
                status.push(SharedString::from(format!("{} 行", group_digits(stats.lines))).into());
                if tab.view.locked {
                    let this = cx.entity();
                    status.push(StatusItem::Button(StatusButton {
                        id: "status-edit-lock",
                        text: "編集ロック中".into(),
                        tooltip: "編集ロックを解除する（Alt+L）",
                        calls: true,
                        pressed: false,
                        bounds: Rc::default(),
                        on_click: Rc::new(move |window, cx| {
                            this.update(cx, |this, cx| {
                                this.toggle_edit_lock(&ToggleEditLock, window, cx)
                            });
                        }),
                    }));
                }
                // The zoom shows only when it is not 100%, as a way back from a stray Ctrl+wheel.
                if theme.zoom != crate::theme::zoom::DEFAULT {
                    let this = cx.entity();
                    status.push(StatusItem::Button(StatusButton {
                        id: "status-zoom",
                        text: SharedString::from(format!("{}%", theme.zoom)),
                        tooltip: "100%に戻す（Ctrl+0）",
                        calls: false,
                        pressed: false,
                        bounds: Rc::default(),
                        on_click: Rc::new(move |window, cx| {
                            this.update(cx, |this, cx| this.reset_zoom(&ResetZoom, window, cx));
                        }),
                    }));
                }
                let this = cx.entity();
                status.push(StatusItem::Button(StatusButton {
                    id: "status-encoding",
                    text: encoding,
                    tooltip: "文字コードを選ぶ",
                    calls: false,
                    pressed: self.encoding_menu.is_some(),
                    bounds: self.encoding_anchor.clone(),
                    on_click: Rc::new(move |window, cx| {
                        this.update(cx, |this, cx| this.toggle_encoding_menu(window, cx));
                    }),
                }));
            } else {
                status.push(encoding.into());
            }
            status.push(SharedString::from(tab.line_ending.label()).into());
        }
        // Stays until it is seen to, and says no more than that: nothing comes up by itself
        // over the text.
        if self.update_state.release().is_some() {
            let this = cx.entity();
            status.push(StatusItem::Button(StatusButton {
                id: "status-update",
                text: "アップデートあり".into(),
                tooltip: "設定画面の「アップデート」を開く",
                calls: true,
                pressed: false,
                bounds: Rc::default(),
                on_click: Rc::new(move |window, cx| {
                    this.update(cx, |this, cx| this.open_update_settings(window, cx));
                }),
            }));
        }
        let notice = self.notice.clone().or_else(|| self.standing_notice.clone());

        // In Notepad mode the action bar's row is the space above the text.
        let above = if self.vault_root.is_some() {
            dims::EDITOR_PADDING_TOP
        } else {
            Pixels::ZERO
        };
        let previewed = active.and_then(Tab::previewed).cloned();
        let editor_area = match active.map(|tab| &tab.body) {
            Some(Body::Ready { .. }) if let Some(preview) = previewed => {
                preview.update(cx, |preview, _| preview.set_place(column, above));
                div().size_full().child(preview)
            }
            Some(Body::Ready { editor, .. }) => {
                let editor = editor.clone();
                editor.update(cx, |editor, cx| editor.set_place(column, above, cx));
                div().size_full().child(editor)
            }
            Some(Body::Unreadable) => div()
                .size_full()
                .bg(color::surface_bg())
                .pt(dims::EDITOR_PADDING_TOP)
                .flex()
                .justify_center()
                .text_color(color::text_muted())
                .child("このタブの内容を読み込めませんでした。"),
            _ => div().size_full().bg(color::surface_bg()),
        };

        let items = self
            .tabs
            .iter()
            .map(|tab| TabItem {
                id: SharedString::from(&tab.id),
                title: tab.title(),
                // The label would come up over the tab's own menu.
                path: (tab.path.as_deref().filter(|_| self.tree_menu.is_none()))
                    .map(|path| SharedString::from(path.to_string_lossy().into_owned())),
                dirty: tab.dirty,
            })
            .collect();
        let this = cx.entity();
        // Buttons update the entity directly: actions need focus inside the window,
        // which a click on bare chrome does not guarantee.
        let toggle_sidebar = {
            let this = this.clone();
            move |window: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| {
                    this.set_sidebar_open(!this.sidebar_shown(window), window, cx);
                });
            }
        };
        // The sidebar over the text dims the rest of the window, as the Ctrl+P box does.
        // The scrim comes and goes with the sidebar.
        let overlay_scrim = Rgba {
            a: color::quick_open_scrim().a * openness,
            ..color::quick_open_scrim()
        };
        let overlay = openness > 0. && docked_width.is_none();
        let tab_bar_scrim = scrim.or(overlay.then_some(overlay_scrim));
        let tab_bar = TabBar::new(items, self.active, self.tab_scroll.clone())
            .dimmed(tab_bar_scrim)
            .overflow(self.tab_overflow)
            .drop_target(self.tab_drop)
            .on_drag_over({
                let this = this.clone();
                move |drop, _, cx| {
                    this.update(cx, |this, cx| {
                        if this.tab_drop != drop {
                            this.tab_drop = drop;
                            cx.notify();
                        }
                    });
                }
            })
            .on_move({
                let this = this.clone();
                move |id, slot, _, cx| {
                    this.update(cx, |this, cx| this.move_tab(&id, slot, cx));
                }
            })
            .on_select({
                let this = this.clone();
                move |index, window, cx| {
                    this.update(cx, |this, cx| this.select_tab(index, window, cx));
                }
            })
            .on_close({
                let this = this.clone();
                move |index, window, cx| {
                    this.update(cx, |this, cx| this.request_close_tab(index, window, cx));
                }
            })
            .on_context_menu({
                let this = this.clone();
                move |index, position, window, cx| {
                    this.update(cx, |this, cx| {
                        this.open_tab_menu(index, position, window, cx)
                    });
                }
            })
            .on_new({
                let this = this.clone();
                move |window, cx| {
                    this.update(cx, |this, cx| this.new_tab(&NewTab, window, cx));
                }
            })
            .when(tab_bar_toggle, |bar| {
                bar.on_toggle_sidebar(toggle_sidebar.clone())
            })
            .when(docked_slide.is_some(), |bar| {
                bar.sidebar_toggle_room((dims::SIDEBAR_TOGGLE_ROOM * (1. - openness)).round())
            });
        let sliding_toggle = slide.map(|slide| {
            let rest = title_bar::under_scrim(title_bar::icon_color(window), scrim);
            let app_mark = title_bar::app_mark("sliding-mark", window, scrim);
            sidebar::sliding_toggle(
                app_mark,
                rest,
                slide.opening(),
                Rc::new(toggle_sidebar.clone()),
            )
        });
        let sidebar_width = docked_width
            .unwrap_or_else(|| sidebar::overlay_width(self.sidebar_width, viewport.width));
        let vault = self.vault_root.is_some();
        // Items can be made once the tree's folder has been read.
        let can_create = self.tree.as_ref().is_some_and(Tree::root_read);
        let sidebar = tree.map(|(title, tree)| {
            match tree {
                Ok(list) => Sidebar::new(title, Vec::<SharedString>::new()).body(list),
                Err(message) => Sidebar::new(title, message.iter().copied()),
            }
            // Without a Vault, the folder of the open file is what the tree shows.
            .open_button(!vault && self.tree.is_none())
            .when(can_create, |sidebar| {
                let note = this.clone();
                let folder = this.clone();
                let menu = this.clone();
                sidebar
                    .on_new(
                        move |window, cx| {
                            note.update(cx, |this, cx| {
                                this.start_new_here(EntryKind::File, window, cx)
                            });
                        },
                        move |window, cx| {
                            folder.update(cx, |this, cx| {
                                this.start_new_here(EntryKind::Dir, window, cx)
                            });
                        },
                    )
                    .on_context_menu(move |position, window, cx| {
                        menu.update(cx, |this, cx| {
                            this.open_tree_menu(None, position, false, window, cx)
                        });
                    })
            })
            .vault(vault)
            .dimmed(scrim)
            .width(sidebar_width)
            .focus(self.tree_focus.clone(), cx.listener(Self::on_tree_key_down))
            .on_settings({
                let this = this.clone();
                move |window, cx| {
                    this.update(cx, |this, cx| {
                        this.close_sidebar_overlay(window, cx);
                        this.open_settings(&OpenSettings, window, cx);
                    });
                }
            })
            .when(slide.is_none(), |sidebar| {
                sidebar.on_toggle(toggle_sidebar.clone())
            })
        });
        let sidebar = sidebar.map(|sidebar| match &slide {
            Some(slide) => sidebar::sliding(sidebar, sidebar_width, openness, slide.opening())
                .into_any_element(),
            None => sidebar.into_any_element(),
        });
        let (docked_sidebar, overlay_sidebar) = match docked_width {
            Some(_) => (sidebar, None),
            // Over the text, from the window's top-left corner as beside it, on a layer that
            // dims the rest of the window as the Ctrl+P box does, so the sidebar reads as laid
            // over the text and the tabs it cuts as out of use. A press outside closes it, as
            // it has served.
            None => (
                None,
                sidebar.map(|sidebar| {
                    div()
                        .absolute()
                        .inset_0()
                        .child(title_bar::scrim_below(overlay_scrim))
                        // On its way out it no longer keeps the pointer from the text.
                        .when(sidebar_shown, |layer| {
                            layer
                                .occlude()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        this.close_sidebar_overlay(window, cx);
                                    }),
                                )
                                .child(title_bar::over_layer())
                        })
                        // Over the layer's title bar too, which would otherwise make all of
                        // the sidebar's header move the window, toggle included.
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .h_full()
                                .occlude()
                                .child(sidebar),
                        )
                }),
            ),
        };
        // Not during a drag, so a file let go over the edge still lands; the drag of the
        // edge itself goes on without it. The sidebar over the text keeps its width.
        let resize_handle = docked_width
            .filter(|_| sidebar_shown && slide.is_none() && !cx.has_active_drag())
            .map(|docked_width| {
                let this = this.clone();
                let resize = this.clone();
                sidebar::resize_handle(
                    docked_width,
                    self.sidebar_grab.clone(),
                    move |x, window, cx| {
                        resize.update(cx, |this, cx| this.resize_sidebar_to(x, window, cx));
                    },
                    move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.set_sidebar_width(dims::SIDEBAR_WIDTH, cx)
                        });
                    },
                )
            });
        let action_bar = self.action_bar(cx);
        // Vault mode shows where the active file sits, or its full path when it is outside
        // the Vault. An untitled tab has no path, so the row stays empty rather than jumping.
        let breadcrumb = self.vault_root.as_ref().map(|root| {
            let segments = active
                .and_then(|tab| tab.path.as_deref())
                .map(|path| workspace::breadcrumb(Some(root), path))
                .unwrap_or_default();
            Breadcrumb::new(
                segments.into_iter().map(SharedString::from).collect(),
                column,
                action_bar.as_ref().map_or(Pixels::ZERO, |bar| {
                    let sidebar = docked_width.unwrap_or_default() * openness;
                    let space = column.space_right(viewport.width - sidebar);
                    (bar.room() - space).max(Pixels::ZERO)
                }),
            )
        });
        // The action bar has a row of its own in Notepad mode too: the text scrolls up to it,
        // not under its buttons.
        let headroom = breadcrumb.is_none().then(|| {
            div()
                .flex_none()
                .h(dims::ACTION_BAR_HEIGHT)
                .bg(color::surface_bg())
                .on_any_mouse_down(title_bar::keep_focus)
        });

        let root = editor::on_search_shortcuts(div(), {
            let this = this.clone();
            move |shortcut, window, cx| {
                this.update(cx, |this, cx| this.on_search_shortcut(shortcut, window, cx));
            }
        });
        root.key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::toggle_sidebar))
            .on_action(cx.listener(Self::focus_tree))
            .on_action(cx.listener(Self::new_tab))
            .on_action(cx.listener(Self::close_active_tab))
            .on_action(cx.listener(Self::reopen_tab))
            .on_action(cx.listener(Self::select_tab_at))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::previous_tab))
            .on_action(cx.listener(Self::open_file))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::save_as))
            .on_action(cx.listener(Self::quick_open_file))
            .on_action(cx.listener(Self::search_vault))
            .on_action(cx.listener(Self::find))
            .on_action(cx.listener(Self::find_and_replace))
            .on_action(cx.listener(Self::find_next))
            .on_action(cx.listener(Self::find_previous))
            .on_action(cx.listener(Self::go_to_line))
            .on_action(cx.listener(Self::zoom_in))
            .on_action(cx.listener(Self::zoom_out))
            .on_action(cx.listener(Self::reset_zoom))
            .on_action(cx.listener(Self::toggle_soft_wrap))
            .on_action(cx.listener(Self::toggle_full_width))
            .on_action(cx.listener(Self::toggle_edit_lock))
            .on_action(cx.listener(Self::toggle_preview))
            .on_action(cx.listener(Self::open_settings))
            // Files dropped anywhere on the window open in tabs, in the order given.
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.open_paths(paths.paths().to_vec(), window, cx);
            }))
            .on_drag_move(cx.listener(Self::drag_sidebar_edge))
            .relative()
            .size_full()
            .flex()
            .bg(color::chrome_bg())
            .text_color(color::text())
            .font(theme.font.clone())
            .text_size(text::UI)
            .child(editor::text_selection_layer())
            .child(wheel_zoom)
            .children(docked_sidebar)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_none()
                            .h(dims::TAB_BAR_HEIGHT)
                            // Laid out from the right, so the buttons come first and win the
                            // pixel they share with the tab bar at fractional scales.
                            .flex()
                            .flex_row_reverse()
                            .child(CaptionButtons)
                            .child(tab_bar),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .relative()
                            .flex()
                            .flex_col()
                            .children(breadcrumb)
                            .children(headroom)
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .relative()
                                    .child(editor_area)
                                    .children(find_bar),
                            )
                            .children(action_bar),
                    )
                    .child(StatusBar::new(notice, status)),
            )
            .children(resize_handle)
            .children(overlay_sidebar)
            .children(sliding_toggle)
            .children(self.quick_open.as_ref().map(|(view, _)| view.clone()))
            .children(self.vault_search.as_ref().map(|(view, _)| view.clone()))
            .children(self.go_to_line.as_ref().map(|(view, _)| view.clone()))
            .children(self.settings.as_ref().map(|(view, _)| view.clone()))
            .children(self.encoding_menu.as_ref().map(|(view, _)| view.clone()))
            .children(self.tree_menu.as_ref().map(|(view, _)| view.clone()))
            .children(self.tab_menu.as_ref().map(|(view, _)| view.clone()))
            // Last, so a press there only resizes the window, even with a layer open. Not during
            // a drag: a tab or a file let go there must still land.
            .children(
                (!cx.has_active_drag())
                    .then(|| title_bar::top_resize_band(window))
                    .flatten(),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Bounds, Pixels, point, px, size};

    use super::{TextColumn, initial_window_bounds};
    use crate::theme::size as dims;

    /// The slide hands over to the resting layout at both ends without moving the text's left
    /// edge, whether the window has room to spare or the sidebar narrows the column.
    #[test]
    fn the_text_stays_put_where_a_slide_starts_and_ends() {
        let (width, sidebar) = (px(760.), px(240.));
        for (gutter, margin) in [(px(0.), px(32.)), (px(44.), px(56.))] {
            let resting = |area: Pixels| {
                let column = width.min(area - margin - px(32.));
                ((area - column) / 2.).max(margin).round()
            };
            for viewport in [px(1600.), px(960.), px(700.)] {
                let left = |openness| {
                    let column = TextColumn::sliding(width, gutter, viewport, sidebar, openness);
                    assert!(column.width <= viewport - sidebar - margin - px(32.));
                    column.left.unwrap()
                };
                assert_eq!(left(0.), resting(viewport));
                assert_eq!(left(1.), resting(viewport - sidebar));
            }
        }
    }

    /// What the breadcrumb leaves to the action bar goes by where the text ends.
    #[test]
    fn the_space_right_of_the_text_is_what_the_layout_leaves() {
        let space =
            |width, gutter, area| TextColumn::centered(px(width), px(gutter)).space_right(px(area));
        assert_eq!(space(760., 0., 960.), px(100.));
        assert_eq!(space(760., 0., 700.), px(32.));
        // Across the window.
        assert_eq!(space(960., 0., 960.), px(32.));
        // The line numbers take more than their half.
        assert_eq!(space(760., 44., 860.), px(44.));
    }

    #[test]
    fn a_roomy_work_area_gets_the_default_size_centered() {
        let area = Bounds::new(point(px(0.), px(0.)), size(px(1920.), px(1032.)));
        let bounds = initial_window_bounds(area);
        assert_eq!(bounds.size, size(dims::WINDOW_WIDTH, dims::WINDOW_HEIGHT));
        assert_eq!(bounds.origin, point(px(480.), px(176.)));
    }

    #[test]
    fn a_small_work_area_shrinks_the_window_so_the_title_bar_stays_on_screen() {
        // A 1920x1080 screen at 150% scale with the taskbar at the bottom.
        let area = Bounds::new(point(px(0.), px(0.)), size(px(1280.), px(672.)));
        let bounds = initial_window_bounds(area);
        assert_eq!(bounds.size.width, dims::WINDOW_WIDTH);
        assert_eq!(bounds.size.height, px(656.));
        assert_eq!(bounds.top(), dims::WINDOW_SCREEN_MARGIN);
        assert_eq!(bounds.bottom(), area.bottom() - dims::WINDOW_SCREEN_MARGIN);
    }

    #[test]
    fn the_window_follows_a_work_area_that_does_not_start_at_zero() {
        // A second screen to the left, with the taskbar at the top.
        let area = Bounds::new(point(px(-1280.), px(48.)), size(px(1280.), px(672.)));
        let bounds = initial_window_bounds(area);
        assert_eq!(
            bounds.origin.x,
            px(-1280.) + (px(1280.) - dims::WINDOW_WIDTH) * 0.5
        );
        assert_eq!(bounds.origin.y, px(56.));
    }

    #[test]
    fn the_window_never_shrinks_below_its_minimum_size() {
        let area = Bounds::new(point(px(0.), px(0.)), size(px(400.), px(300.)));
        let bounds = initial_window_bounds(area);
        assert_eq!(
            bounds.size,
            size(dims::WINDOW_MIN_WIDTH, dims::WINDOW_MIN_HEIGHT)
        );
    }
}
