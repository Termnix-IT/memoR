//! Main window: layout, actions and key bindings.

pub mod editor;
pub mod sidebar;
pub mod status_bar;
pub mod tab_bar;

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, KeyBinding, ParentElement as _, Render, SharedString, Styled as _, Subscription,
    TitlebarOptions, Window, WindowBounds, WindowOptions, actions, div, prelude::FluentBuilder,
    size,
};

use crate::theme::{Theme, color, size as dims, text};
use editor::{Editor, EditorEvent};
use sidebar::Sidebar;
use status_bar::{StatusBar, group_digits};
use tab_bar::{TabBar, TabItem};

const KEY_CONTEXT: &str = "MemorWindow";
const APP_NAME: &str = "memoR";

actions!(memor, [ToggleSidebar]);

pub fn init(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("ctrl-b", ToggleSidebar, Some(KEY_CONTEXT))]);
}

pub fn open_main_window(cx: &mut App) {
    let bounds = Bounds::centered(None, size(dims::WINDOW_WIDTH, dims::WINDOW_HEIGHT), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(dims::WINDOW_MIN_WIDTH, dims::WINDOW_MIN_HEIGHT)),
        titlebar: Some(TitlebarOptions {
            title: Some(APP_NAME.into()),
            ..Default::default()
        }),
        app_id: Some(APP_NAME.into()),
        ..Default::default()
    };
    let opening = cx.open_window(options, |window, cx| {
        platform::force_dark_titlebar(window);
        cx.new(|cx| MemorWindow::new(window, cx))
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

pub struct MemorWindow {
    focus_handle: FocusHandle,
    sidebar_open: bool,
    editor: Entity<Editor>,
    _subscriptions: Vec<Subscription>,
}

impl MemorWindow {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| Editor::new("", window, cx));
        editor.update(cx, |editor, cx| editor.focus(window, cx));
        let subscriptions = vec![
            cx.subscribe(&editor, |_, _, _: &EditorEvent, cx| cx.notify()),
            // GPUI repaints the title bar to follow the system theme; keep it dark.
            cx.observe_window_appearance(window, |_, window, _| {
                platform::force_dark_titlebar(window)
            }),
        ];
        window.set_window_title(&format!("無題 - {APP_NAME}"));
        Self {
            focus_handle: cx.focus_handle(),
            sidebar_open: false,
            editor,
            _subscriptions: subscriptions,
        }
    }

    fn toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.set_sidebar_open(!self.sidebar_open, cx);
    }

    fn set_sidebar_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.sidebar_open = open;
        cx.notify();
    }
}

impl Focusable for MemorWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for MemorWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::global(cx);
        let stats = self.editor.read(cx).stats();
        let status: [SharedString; 4] = [
            format!("{} 文字", group_digits(stats.chars)).into(),
            format!("{} 行", group_digits(stats.lines)).into(),
            "UTF-8".into(),
            "CRLF".into(),
        ];
        let tabs = vec![TabItem {
            title: "無題".into(),
            dirty: false,
        }];
        // Buttons update the entity directly: actions need focus inside the window,
        // which a click on bare chrome does not guarantee.
        let this = cx.entity();
        let toggle_sidebar = move |_: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| this.set_sidebar_open(!this.sidebar_open, cx));
        };

        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::toggle_sidebar))
            .size_full()
            .flex()
            .bg(color::chrome_bg())
            .text_color(color::text())
            .font(theme.font.clone())
            .text_size(text::UI)
            .when(self.sidebar_open, |root| {
                root.child(
                    Sidebar::new(
                        None,
                        [
                            "ファイルを保存すると、",
                            "保存先のフォルダが",
                            "ここに表示されます。",
                        ],
                    )
                    .on_toggle(toggle_sidebar.clone()),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(TabBar::new(tabs, 0).when(!self.sidebar_open, |bar| {
                        bar.on_toggle_sidebar(toggle_sidebar)
                    }))
                    .child(div().flex_1().min_h_0().child(self.editor.clone()))
                    .child(StatusBar::new(status)),
            )
    }
}

mod platform {
    use gpui::Window;

    /// Keeps the native title bar dark even when Windows itself uses the light theme,
    /// so the title bar does not glare above the dark UI.
    #[cfg(windows)]
    pub fn force_dark_titlebar(window: &Window) {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows::Win32::Foundation::HWND;
        use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
        use windows::core::BOOL;

        // `Window` has an inherent `window_handle()`, so call the trait method explicitly.
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return;
        };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return;
        };
        let hwnd = HWND(handle.hwnd.get() as *mut core::ffi::c_void);
        let enabled = BOOL::from(true);
        // SAFETY: `hwnd` belongs to a live GPUI window and the attribute takes a BOOL.
        let _ = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &enabled as *const BOOL as *const core::ffi::c_void,
                std::mem::size_of::<BOOL>() as u32,
            )
        };
    }

    #[cfg(not(windows))]
    pub fn force_dark_titlebar(_: &Window) {}
}
