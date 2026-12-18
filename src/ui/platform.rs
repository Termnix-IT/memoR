//! Windows-specific window tweaks.

use gpui::{App, AppContext as _, Window};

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

/// Keeps the native title bar dark even when Windows itself uses the light theme,
/// so the title bar does not glare above the dark UI.
#[cfg(windows)]
pub fn force_dark_titlebar(window: &Window) {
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
pub fn force_dark_titlebar(_: &Window) {}
