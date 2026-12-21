//! Windows 11 Snap Layouts bridge for the custom titlebar.
//!
//! The window is frameless, so Windows has no native maximize button to hover.
//! Snap Layouts are triggered by `WM_NCHITTEST` returning `HTMAXBUTTON` over
//! the button rectangle. The frontend reports that rectangle (CSS pixels plus
//! the current scale factor) and this module subclasses the window procedure:
//!
//! - `WM_NCHITTEST` inside the rectangle → `HTMAXBUTTON`;
//! - `WM_NCLBUTTONDOWN`/`UP` → toggle maximize/restore like the native button.
//!
//! Everything else is forwarded to the original procedure. This is native
//! behavior, not a visual simulation, but it still needs an interactive
//! Windows 11 session to validate the flyout itself.

use std::sync::Mutex;

use serde::Deserialize;

/// Rectangle of the maximize button in CSS pixels, as reported by the webview.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ButtonRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// `window.devicePixelRatio` at report time.
    pub scale: f64,
}

/// The same rectangle in physical client coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicalRect {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

impl PhysicalRect {
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left
            && y >= self.top
            && x < self.left.saturating_add(self.width)
            && y < self.top.saturating_add(self.height)
    }
}

/// Convert a CSS-pixel report to physical pixels, rejecting unusable input.
pub fn to_physical(rect: ButtonRect) -> Option<PhysicalRect> {
    let scale = if rect.scale.is_finite() && rect.scale > 0.0 {
        rect.scale
    } else {
        1.0
    };
    if !rect.x.is_finite()
        || !rect.y.is_finite()
        || !rect.width.is_finite()
        || !rect.height.is_finite()
        || rect.width <= 0.0
        || rect.height <= 0.0
    {
        return None;
    }
    Some(PhysicalRect {
        left: (rect.x * scale).round() as i32,
        top: (rect.y * scale).round() as i32,
        width: (rect.width * scale).round() as i32,
        height: (rect.height * scale).round() as i32,
    })
}

static MAXIMIZE_BUTTON: Mutex<Option<PhysicalRect>> = Mutex::new(None);

/// Update the hit-test rectangle. `None` disables the Snap zone.
pub fn set_button_rect(rect: Option<PhysicalRect>) {
    let mut current = MAXIMIZE_BUTTON
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *current = rect;
}

fn button_rect() -> Option<PhysicalRect> {
    *MAXIMIZE_BUTTON
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(windows)]
mod platform {
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, DefWindowProcW, GetWindowLongPtrW, IsZoomed, SetWindowLongPtrW,
        ShowWindow, GWLP_WNDPROC, HTMAXBUTTON, SW_MAXIMIZE, SW_RESTORE, WM_NCHITTEST,
        WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WNDPROC,
    };

    /// Original window procedure returned by `SetWindowLongPtrW`.
    static ORIGINAL: AtomicIsize = AtomicIsize::new(0);
    static INSTALLED: AtomicBool = AtomicBool::new(false);

    fn original() -> WNDPROC {
        let raw = ORIGINAL.load(Ordering::Relaxed);
        if raw == 0 {
            None
        } else {
            Some(unsafe {
                std::mem::transmute::<
                    isize,
                    unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
                >(raw)
            })
        }
    }

    fn forward(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        match original() {
            Some(procedure) => unsafe {
                CallWindowProcW(Some(procedure), hwnd, msg, wparam, lparam)
            },
            None => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    /// `GET_X_LPARAM`/`GET_Y_LPARAM`: signed 16-bit halves, valid on
    /// multi-monitor setups with negative coordinates.
    fn screen_point(lparam: LPARAM) -> (i32, i32) {
        (
            (lparam & 0xffff) as u16 as i16 as i32,
            ((lparam >> 16) & 0xffff) as u16 as i16 as i32,
        )
    }

    unsafe extern "system" fn subclass(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_NCHITTEST => {
                let result = forward(hwnd, msg, wparam, lparam);
                // Never steal the native resize borders.
                if (10..=17).contains(&(result as u32)) {
                    return result;
                }
                let Some(rect) = super::button_rect() else {
                    return result;
                };
                let (x, y) = screen_point(lparam);
                let mut point = POINT { x, y };
                if ScreenToClient(hwnd, &mut point) == 0 {
                    return result;
                }
                if rect.contains(point.x, point.y) {
                    HTMAXBUTTON as LRESULT
                } else {
                    result
                }
            }
            WM_NCLBUTTONDOWN if wparam == HTMAXBUTTON as usize => 0,
            WM_NCLBUTTONUP if wparam == HTMAXBUTTON as usize => {
                let maximized = unsafe { IsZoomed(hwnd) } != 0;
                unsafe {
                    ShowWindow(hwnd, if maximized { SW_RESTORE } else { SW_MAXIMIZE });
                }
                0
            }
            _ => forward(hwnd, msg, wparam, lparam),
        }
    }

    /// Subclass the window procedure once. Safe to call more than once.
    pub fn install(window: &tauri::WebviewWindow) {
        if INSTALLED.swap(true, Ordering::SeqCst) {
            return;
        }
        let native = match window.hwnd() {
            Ok(handle) => handle.0,
            Err(error) => {
                eprintln!("snap layout: no native window handle: {error}");
                return;
            }
        };
        let previous = unsafe {
            SetWindowLongPtrW(
                native,
                GWLP_WNDPROC,
                subclass as *const () as usize as isize,
            )
        };
        if previous == 0 {
            eprintln!("snap layout: could not subclass the window procedure");
            return;
        }
        ORIGINAL.store(previous, Ordering::SeqCst);
        // Sanity: the handle still has the subclass installed.
        debug_assert_eq!(
            unsafe { GetWindowLongPtrW(native, GWLP_WNDPROC) },
            subclass as *const () as usize as isize
        );
    }
}

#[cfg(windows)]
pub use platform::install;

#[cfg(not(windows))]
pub fn install(_window: &tauri::WebviewWindow) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_css_pixels_with_the_reported_scale() {
        let rect = to_physical(ButtonRect {
            x: 10.0,
            y: 4.0,
            width: 46.0,
            height: 40.0,
            scale: 1.5,
        })
        .unwrap();
        assert_eq!(
            rect,
            PhysicalRect {
                left: 15,
                top: 6,
                width: 69,
                height: 60
            }
        );
    }

    #[test]
    fn rejects_empty_or_non_finite_reports() {
        let base = ButtonRect {
            x: 0.0,
            y: 0.0,
            width: 46.0,
            height: 40.0,
            scale: 1.0,
        };
        assert!(to_physical(ButtonRect { width: 0.0, ..base }).is_none());
        assert!(to_physical(ButtonRect {
            x: f64::NAN,
            ..base
        })
        .is_none());
        assert!(to_physical(ButtonRect {
            scale: f64::INFINITY,
            ..base
        })
        .is_some());
    }

    #[test]
    fn hit_test_uses_half_open_bounds() {
        let rect = PhysicalRect {
            left: 100,
            top: 10,
            width: 46,
            height: 40,
        };
        assert!(rect.contains(100, 10));
        assert!(rect.contains(145, 49));
        assert!(!rect.contains(99, 10));
        assert!(!rect.contains(146, 10));
        assert!(!rect.contains(100, 50));
    }

    #[test]
    fn hit_test_handles_negative_monitor_origins() {
        let rect = PhysicalRect {
            left: -500,
            top: 0,
            width: 46,
            height: 40,
        };
        assert!(rect.contains(-490, 20));
        assert!(!rect.contains(-510, 20));
    }

    #[test]
    fn stored_rectangle_can_be_cleared() {
        set_button_rect(Some(PhysicalRect {
            left: 0,
            top: 0,
            width: 10,
            height: 10,
        }));
        assert!(button_rect().is_some());
        set_button_rect(None);
        assert!(button_rect().is_none());
    }
}
