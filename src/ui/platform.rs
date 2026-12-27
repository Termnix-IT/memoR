//! Windows-specific window tweaks.

use gpui::{App, AppContext as _, Pixels, Point, Window};

#[cfg(windows)]
fn hwnd(window: &Window) -> Option<windows::Win32::Foundation::HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    // `Window` has an inherent `window_handle()`, so call the trait method explicitly.
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return None;
    };
    Some(windows::Win32::Foundation::HWND(
        handle.hwnd.get() as *mut core::ffi::c_void
    ))
}

/// "Animation effects" is off in the Windows settings, so nothing should slide.
#[cfg(windows)]
pub fn animations_off() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    };

    let mut on = windows::core::BOOL(1);
    // SAFETY: this action writes one BOOL to the pointer, which outlives the call.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut on).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.is_ok() && !on.as_bool()
}

#[cfg(not(windows))]
pub fn animations_off() -> bool {
    false
}

/// Restores the window if it is minimized and brings it to the front. Windows allows this
/// only when the program the user just started has passed its right to do so on, as memoR
/// started again does before handing over its files; otherwise the taskbar button flashes.
///
/// GPUI's own `activate_window` presses and releases Alt to get that right, which would
/// reach whatever program is in front, so it is not used.
#[cfg(windows)]
pub fn bring_to_front(window: &Window, cx: &mut App) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        FLASHW_TIMERNOFG, FLASHW_TRAY, FLASHWINFO, FlashWindowEx, IsIconic, SW_RESTORE,
        SetForegroundWindow, ShowWindowAsync,
    };

    let handle = window.window_handle();
    // Bringing the window forward sends it messages at once, which GPUI handles by updating
    // the app; that must not happen while the caller is updating it, so do it from a task.
    cx.spawn(async move |cx| {
        // Looked up now, so that a window closed meanwhile is left alone.
        let Ok(Some(raw)) = cx.update_window(handle, |_, window, _| {
            hwnd(window).map(|hwnd| hwnd.0 as isize)
        }) else {
            return;
        };
        let hwnd = HWND(raw as *mut core::ffi::c_void);
        // SAFETY: `hwnd` is this app's window, open as of the lookup above.
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindowAsync(hwnd, SW_RESTORE);
            }
            if !SetForegroundWindow(hwnd).as_bool() {
                let flash = FLASHWINFO {
                    cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
                    hwnd,
                    // Until the user switches to the window.
                    dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
                    uCount: 0,
                    dwTimeout: 0,
                };
                let _ = FlashWindowEx(&flash);
            }
        }
    })
    .detach();
}

#[cfg(not(windows))]
pub fn bring_to_front(_: &Window, _: &mut App) {}

/// Keeps the frame Windows draws around the window (its thin border on Windows 11) dark even
/// when Windows itself uses the light theme, so the edge does not glare around the dark UI.
#[cfg(windows)]
pub fn force_dark_frame(window: &Window) {
    use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
    use windows::core::BOOL;

    let Some(hwnd) = hwnd(window) else {
        return;
    };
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
pub fn force_dark_frame(_: &Window) {}

/// Has the IME drop the text it is converting. For when memoR has typed that text in by itself:
/// GPUI leaves the IME converting when the focus moves from one text field to another, and the
/// IME would type the same text into the new one.
///
/// Call this while updating the app, as any caller holding a `Window` is. The IME answers
/// before this returns, with an edit that empties what it was converting. GPUI drops edits
/// that arrive during an update; later, that edit would delete the text selected in the field
/// that has the focus by then.
#[cfg(windows)]
pub fn cancel_ime_composition(window: &Window) {
    use windows::Win32::UI::Input::Ime::{
        CPS_CANCEL, ImmGetContext, ImmNotifyIME, ImmReleaseContext, NI_COMPOSITIONSTR,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;

    let Some(hwnd) = hwnd(window) else {
        return;
    };
    // SAFETY: `hwnd` belongs to a live GPUI window of this thread, and the context is released
    // right after its only use.
    unsafe {
        // The windows of a thread share one IME context, so the conversion may be going on in
        // another one, such as a file dialog.
        if GetFocus() != hwnd {
            return;
        }
        let context = ImmGetContext(hwnd);
        if context.is_invalid() {
            return;
        }
        let _ = ImmNotifyIME(context, NI_COMPOSITIONSTR, CPS_CANCEL, 0);
        let _ = ImmReleaseContext(hwnd, context);
    }
}

#[cfg(not(windows))]
pub fn cancel_ime_composition(_: &Window) {}

/// Opens the window menu (restore, move, size, minimize, maximize, close) at `position` in
/// the window, as a right-click on the standard title bar does. Windows opens it by itself only
/// over its own title bar, and GPUI's `show_window_menu` does nothing on Windows.
#[cfg(windows)]
pub fn show_window_menu(window: &Window, position: Point<Pixels>, cx: &mut App) {
    use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnableMenuItem, GetSystemMenu, IsZoomed, MENU_ITEM_FLAGS, MF_BYCOMMAND, MF_ENABLED,
        MF_GRAYED, PostMessageW, SC_CLOSE, SC_MAXIMIZE, SC_MINIMIZE, SC_MOVE, SC_RESTORE, SC_SIZE,
        SetMenuDefaultItem, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_SYSCOMMAND,
    };

    let handle = window.window_handle();
    let scale = window.scale_factor();
    let x = (f32::from(position.x) * scale).round() as i32;
    let y = (f32::from(position.y) * scale).round() as i32;
    // The menu runs its own message loop, in which GPUI updates the app; that must not happen
    // while the caller is updating it, so open it from a task.
    cx.spawn(async move |cx| {
        let Ok(Some(raw)) = cx.update_window(handle, |_, window, _| {
            hwnd(window).map(|hwnd| hwnd.0 as isize)
        }) else {
            return;
        };
        let hwnd = HWND(raw as *mut core::ffi::c_void);
        // SAFETY: `hwnd` is this app's window, open as of the lookup above, and the menu is
        // its own window menu.
        unsafe {
            let mut point = POINT { x, y };
            if !ClientToScreen(hwnd, &mut point).as_bool() {
                return;
            }
            let menu = GetSystemMenu(hwnd, false);
            if menu.is_invalid() {
                return;
            }
            // Windows updates these only for the menu it opens itself.
            let maximized = IsZoomed(hwnd).as_bool();
            let state = |enabled: bool| -> MENU_ITEM_FLAGS {
                MF_BYCOMMAND | if enabled { MF_ENABLED } else { MF_GRAYED }
            };
            let _ = EnableMenuItem(menu, SC_RESTORE, state(maximized));
            let _ = EnableMenuItem(menu, SC_MOVE, state(!maximized));
            let _ = EnableMenuItem(menu, SC_SIZE, state(!maximized));
            let _ = EnableMenuItem(menu, SC_MINIMIZE, state(true));
            let _ = EnableMenuItem(menu, SC_MAXIMIZE, state(!maximized));
            let _ = SetMenuDefaultItem(menu, SC_CLOSE, 0);
            let command = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                None,
                hwnd,
                None,
            );
            if command.0 != 0 {
                let _ = PostMessageW(
                    Some(hwnd),
                    WM_SYSCOMMAND,
                    WPARAM(command.0 as usize),
                    LPARAM(0),
                );
            }
        }
    })
    .detach();
}

#[cfg(not(windows))]
pub fn show_window_menu(_: &Window, _: Point<Pixels>, _: &mut App) {}

/// How far down from the window's top edge Windows resizes the window instead of passing the
/// press on, as GPUI sets it (the resize frame's thickness, for the window's DPI, with the row
/// at that thickness); `None` while the window is maximized or full screen, when it has no
/// such band.
#[cfg(windows)]
pub fn top_resize_band(window: &Window) -> Option<Pixels> {
    use windows::Win32::UI::HiDpi::GetSystemMetricsForDpi;
    use windows::Win32::UI::WindowsAndMessaging::{SM_CXPADDEDBORDER, SM_CXSIZEFRAME};

    if window.is_maximized() || window.is_fullscreen() {
        return None;
    }
    let scale = window.scale_factor();
    let dpi = (scale * 96.).round() as u32;
    // SAFETY: plain queries of system metrics.
    let thickness = unsafe {
        GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
    };
    Some(gpui::px((thickness + 1) as f32 / scale))
}

#[cfg(not(windows))]
pub fn top_resize_band(_: &Window) -> Option<Pixels> {
    None
}
