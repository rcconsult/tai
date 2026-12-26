//! tai's title bar on Windows, dark or light with the theme (ADR 0017).
//! Windows draws a window's title bar light, whatever its own mode, until
//! the app asks, and miniquad 0.4.11 never does (win32-tai). In tai-gui,
//! winit does it. This is for changes while running: the window opens with
//! the right one (vendor/miniquad, patch 12), or a light one would flash.

use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM},
        Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute},
        System::Threading::GetCurrentThreadId,
        UI::WindowsAndMessaging::{EnumThreadWindows, GetClassNameW},
    },
    core::BOOL,
};

/// The window class miniquad registers for the app's window
/// (vendor/miniquad/src/native/windows.rs, `create_window`).
const CLASS: &str = "MINIQUADAPP";

/// Make the title bar dark or light, as Windows Terminal does
/// (`IslandWindow::UseDarkTheme`). Call it on the thread that owns the
/// window, the one macroquad runs tai's loop on.
#[allow(unsafe_code)]
pub fn set_dark(dark: bool) {
    let Some(hwnd) = window() else {
        tracing::warn!("the title bar keeps its look: tai's window wasn't found");
        return;
    };
    let value = BOOL::from(dark);
    // SAFETY: `hwnd` is this thread's window, and the attribute is a BOOL,
    // which the pointer and the size describe.
    let result = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&raw const value).cast(),
            size_of::<BOOL>() as u32,
        )
    };
    if result < 0 {
        tracing::warn!("the title bar keeps its look: DwmSetWindowAttribute gave {result:#010x}");
    }
}

/// tai's window. miniquad doesn't give it out, and `GetActiveWindow` has
/// none while another app has the focus, when an idle tai still follows
/// the desktop.
#[allow(unsafe_code)]
fn window() -> Option<HWND> {
    let mut found: HWND = std::ptr::null_mut();
    // SAFETY: `visit` runs only during the call, while `found` is alive and
    // nothing else uses it.
    unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(visit), &raw mut found as LPARAM) };
    (!found.is_null()).then_some(found)
}

/// Keep the first window of miniquad's class; 0 ends the search.
#[allow(unsafe_code)]
unsafe extern "system" fn visit(hwnd: HWND, found: LPARAM) -> BOOL {
    let mut name = [0u16; 32];
    // SAFETY: the buffer has the length given, and a longer name is cut.
    let length = unsafe { GetClassNameW(hwnd, name.as_mut_ptr(), name.len() as i32) };
    if !name[..length as usize]
        .iter()
        .copied()
        .eq(CLASS.encode_utf16())
    {
        return 1;
    }
    // SAFETY: `window` passes a pointer to its `found`.
    unsafe { *(found as *mut HWND) = hwnd };
    0
}
