//! Windows-specific window tweaks.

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
