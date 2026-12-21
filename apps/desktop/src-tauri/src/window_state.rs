//! Window geometry persistence and restoration.
//!
//! Geometry is stored in **physical pixels**, the coordinate space Windows and
//! Tao report. The saved rectangle is validated against the monitors that are
//! available at the next launch: a window on a disconnected display, or one
//! larger than a changed resolution, is resized and moved back into view
//! instead of being restored off-screen.
//!
//! Only the *normal* bounds are persisted. A maximized or minimized window
//! keeps its previous normal rectangle, so restoring from the taskbar or from
//! a maximized startup returns to a sane size.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// File next to the other application configuration.
pub const STATE_FILE: &str = "window-state.json";
pub const STATE_VERSION: u32 = 1;

/// At least this much of the window must intersect a monitor to be kept.
pub const MIN_VISIBLE_WIDTH: i64 = 96;
pub const MIN_VISIBLE_HEIGHT: i64 = 48;

/// Mirrors `minWidth`/`minHeight` in `tauri.conf.json` (logical pixels).
pub const MIN_LOGICAL: (u32, u32) = (960, 640);
/// Mirrors `width`/`height` in `tauri.conf.json` (logical pixels).
pub const DEFAULT_LOGICAL: (u32, u32) = (1280, 820);

/// Delay between geometry writes while the user drags or resizes.
const SAVE_INTERVAL: Duration = Duration::from_millis(750);

// ------------------------------------------------------------------- model

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedWindowState {
    pub version: u32,
    pub normal: SavedRect,
    pub maximized: bool,
    /// Diagnostic association; restoration trusts the rectangle, not the name.
    #[serde(default)]
    pub monitor: Option<String>,
}

impl SavedWindowState {
    pub fn new(normal: SavedRect, maximized: bool, monitor: Option<String>) -> Self {
        Self {
            version: STATE_VERSION,
            normal,
            maximized,
            monitor,
        }
    }
}

/// A monitor in physical pixels. `scale` is kept so logical constraints can be
/// converted with the current DPI rather than a stale one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale: f64,
}

impl MonitorRect {
    pub fn new(x: i32, y: i32, width: u32, height: u32, scale: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
            scale: if scale.is_finite() && scale > 0.0 {
                scale
            } else {
                1.0
            },
        }
    }

    fn right(&self) -> i64 {
        self.x as i64 + self.width as i64
    }

    fn bottom(&self) -> i64 {
        self.y as i64 + self.height as i64
    }

    /// Intersection with a saved rectangle, in physical pixels.
    pub fn intersection(&self, rect: &SavedRect) -> (i64, i64) {
        let left = (self.x as i64).max(rect.x as i64);
        let top = (self.y as i64).max(rect.y as i64);
        let right = self.right().min(rect.x as i64 + rect.width as i64);
        let bottom = self.bottom().min(rect.y as i64 + rect.height as i64);
        ((right - left).max(0), (bottom - top).max(0))
    }
}

/// What should actually be applied to the window at startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedWindow {
    pub rect: SavedRect,
    pub maximized: bool,
}

fn physical_min(monitor: &MonitorRect) -> (u32, u32) {
    (
        ((MIN_LOGICAL.0 as f64 * monitor.scale).round() as u32).max(320),
        ((MIN_LOGICAL.1 as f64 * monitor.scale).round() as u32).max(240),
    )
}

fn centered(monitor: &MonitorRect, width: u32, height: u32) -> SavedRect {
    SavedRect {
        x: monitor.x + ((monitor.width.saturating_sub(width)) / 2) as i32,
        y: monitor.y + ((monitor.height.saturating_sub(height)) / 2) as i32,
        width,
        height,
    }
}

/// Clamp a saved state to the currently connected displays.
///
/// 1. Pick the monitor with the largest intersection with the saved rectangle.
/// 2. If the window is effectively gone (disconnected display), center a
///    clamped copy on the primary monitor.
/// 3. Otherwise clamp the size to the monitor and the position so the titlebar
///    stays reachable.
pub fn sanitize(
    saved: &SavedWindowState,
    monitors: &[MonitorRect],
    primary: MonitorRect,
) -> ResolvedWindow {
    let target = monitors
        .iter()
        .map(|monitor| (monitor, monitor.intersection(&saved.normal)))
        .filter(|(_, (width, height))| {
            *width >= MIN_VISIBLE_WIDTH.min(saved.normal.width as i64)
                && *height >= MIN_VISIBLE_HEIGHT.min(saved.normal.height as i64)
        })
        .max_by_key(|(_, (width, height))| width.saturating_mul(*height))
        .map(|(monitor, _)| *monitor);

    let Some(target) = target else {
        let (min_width, min_height) = physical_min(&primary);
        let width = saved
            .normal
            .width
            .max(min_width)
            .min(primary.width.max(min_width));
        let height = saved
            .normal
            .height
            .max(min_height)
            .min(primary.height.max(min_height));
        return ResolvedWindow {
            rect: centered(&primary, width, height),
            maximized: saved.maximized,
        };
    };

    let (min_width, min_height) = physical_min(&target);
    let width = saved
        .normal
        .width
        .max(min_width)
        .min(target.width.max(min_width));
    let height = saved
        .normal
        .height
        .max(min_height)
        .min(target.height.max(min_height));

    // Keep at least a titlebar-sized piece of the window on the target.
    let min_x = target.x as i64 - width as i64 + MIN_VISIBLE_WIDTH;
    let max_x = target.right() - MIN_VISIBLE_WIDTH;
    let min_y = target.y as i64;
    let max_y = target.bottom() - MIN_VISIBLE_HEIGHT;
    let x = (saved.normal.x as i64).clamp(min_x, max_x.max(min_x)) as i32;
    let y = (saved.normal.y as i64).clamp(min_y, max_y.max(min_y)) as i32;

    ResolvedWindow {
        rect: SavedRect {
            x,
            y,
            width,
            height,
        },
        maximized: saved.maximized,
    }
}

// --------------------------------------------------------------- persistence

fn load_file(path: &Path) -> Option<SavedWindowState> {
    let bytes = fs::read(path).ok()?;
    let state: SavedWindowState = serde_json::from_slice(&bytes).ok()?;
    (state.version == STATE_VERSION).then_some(state)
}

fn save_file(path: &Path, state: &SavedWindowState) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec_pretty(state).map_err(std::io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
    }
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(_) => {
            // Windows cannot always replace an existing file in one rename.
            let _ = fs::remove_file(path);
            fs::rename(&tmp, path)
        }
    }
}

struct StoreInner {
    state: Option<SavedWindowState>,
    last_write: Option<Instant>,
}

/// Shared state managed by Tauri. Reads once at startup, writes throttled.
pub struct WindowStateStore {
    path: PathBuf,
    inner: Mutex<StoreInner>,
}

impl WindowStateStore {
    pub fn new(path: PathBuf) -> Self {
        let state = load_file(&path);
        Self {
            path,
            inner: Mutex::new(StoreInner {
                state,
                last_write: None,
            }),
        }
    }

    pub fn state(&self) -> Option<SavedWindowState> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .state
            .clone()
    }

    /// Remember a geometry snapshot, writing it when due (or when forced).
    pub fn record(&self, state: SavedWindowState, force: bool) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let changed = inner.state.as_ref() != Some(&state);
        inner.state = Some(state.clone());
        if !changed {
            return;
        }
        let due = force
            || inner
                .last_write
                .map(|last| last.elapsed() >= SAVE_INTERVAL)
                .unwrap_or(true);
        if !due {
            return;
        }
        match save_file(&self.path, &state) {
            Ok(()) => inner.last_write = Some(Instant::now()),
            Err(error) => eprintln!(
                "window state: could not save {}: {error}",
                self.path.display()
            ),
        }
    }

    /// Write the last known state immediately (application exit).
    pub fn flush(&self) {
        let state = self.state();
        if let Some(state) = state {
            if let Err(error) = save_file(&self.path, &state) {
                eprintln!(
                    "window state: could not save {}: {error}",
                    self.path.display()
                );
            }
        }
    }
}

// ------------------------------------------------------------------- runtime

/// Tao caches a `MAXIMIZED` flag that can lag behind external changes (a
/// programmatic resize, a Snap, the OS restoring placement). Ask Windows.
pub fn is_maximized(window: &tauri::WebviewWindow) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::IsZoomed;
        if let Ok(handle) = window.hwnd() {
            return unsafe { IsZoomed(handle.0) } != 0;
        }
    }
    window.is_maximized().unwrap_or(false)
}

fn set_zoomed(window: &tauri::WebviewWindow, maximize: bool) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_MAXIMIZE, SW_RESTORE};
        if let Ok(handle) = window.hwnd() {
            unsafe {
                ShowWindow(handle.0, if maximize { SW_MAXIMIZE } else { SW_RESTORE });
            }
            return;
        }
    }
    let result = if maximize {
        window.maximize()
    } else {
        window.unmaximize()
    };
    if let Err(error) = result {
        eprintln!("window state: could not change zoom state: {error}");
    }
}

pub fn maximize(window: &tauri::WebviewWindow) {
    set_zoomed(window, true);
}

fn monitor_rect(monitor: &tauri::Monitor) -> MonitorRect {
    let position = monitor.position();
    let size = monitor.size();
    MonitorRect::new(
        position.x,
        position.y,
        size.width,
        size.height,
        monitor.scale_factor(),
    )
}

fn monitor_rects(window: &tauri::WebviewWindow) -> (Vec<MonitorRect>, MonitorRect) {
    let monitors = window
        .available_monitors()
        .map(|list| list.iter().map(monitor_rect).collect::<Vec<_>>())
        .unwrap_or_default();
    let primary = window
        .primary_monitor()
        .ok()
        .flatten()
        .map(|monitor| monitor_rect(&monitor))
        .or_else(|| monitors.first().copied())
        .unwrap_or_else(|| MonitorRect::new(0, 0, 1920, 1080, 1.0));
    (monitors, primary)
}

/// Apply the saved geometry to the main window. Always safe to call: a
/// missing, malformed or unusable state leaves the configured geometry.
///
/// Returns whether the window should be maximized *after* it is shown.
pub fn restore(window: &tauri::WebviewWindow, store: &WindowStateStore) -> bool {
    let Some(saved) = store.state() else {
        return false;
    };
    let (monitors, primary) = monitor_rects(window);
    let resolved = sanitize(&saved, &monitors, primary);

    // The OS may have its own remembered placement; start from normal so the
    // validated rectangle wins, then maximize after showing if requested.
    set_zoomed(window, false);
    if let Err(error) = window.set_size(tauri::PhysicalSize::new(
        resolved.rect.width,
        resolved.rect.height,
    )) {
        eprintln!("window state: could not restore size: {error}");
    }
    if let Err(error) = window.set_position(tauri::PhysicalPosition::new(
        resolved.rect.x,
        resolved.rect.y,
    )) {
        eprintln!("window state: could not restore position: {error}");
    }

    // The sanitized rectangle is the new baseline, even when nothing moved.
    store.record(
        SavedWindowState::new(resolved.rect, resolved.maximized, saved.monitor),
        true,
    );
    resolved.maximized
}

fn capture(
    window: &tauri::WebviewWindow,
    previous: Option<SavedWindowState>,
) -> Option<SavedWindowState> {
    if window.is_minimized().unwrap_or(false) {
        // Minimized geometry is a placeholder, never a user preference.
        return None;
    }
    let maximized = is_maximized(window);
    let mut state = previous.unwrap_or_else(|| {
        SavedWindowState::new(
            SavedRect {
                x: 0,
                y: 0,
                width: 0,
                height: 0,
            },
            false,
            None,
        )
    });
    state.maximized = maximized;
    state.monitor = window
        .current_monitor()
        .ok()
        .flatten()
        .and_then(|monitor| monitor.name().cloned());

    if !maximized {
        if let (Ok(position), Ok(size)) = (window.outer_position(), window.inner_size()) {
            if size.width >= 320 && size.height >= 240 {
                state.normal = SavedRect {
                    x: position.x,
                    y: position.y,
                    width: size.width,
                    height: size.height,
                };
            }
        }
    }
    if state.normal.width == 0 || state.normal.height == 0 {
        return None;
    }
    Some(state)
}

/// Feed native window events into the store.
pub fn track(app: &tauri::AppHandle, label: &str, event: &tauri::WindowEvent) {
    use tauri::Manager;
    if label != "main" {
        return;
    }
    let Some(store) = app.try_state::<WindowStateStore>() else {
        return;
    };
    match event {
        tauri::WindowEvent::Resized(_)
        | tauri::WindowEvent::Moved(_)
        | tauri::WindowEvent::ScaleFactorChanged { .. } => {
            if let Some(window) = app.get_webview_window(label) {
                if let Some(state) = capture(&window, store.state()) {
                    store.record(state, false);
                }
            }
        }
        tauri::WindowEvent::CloseRequested { .. } => {
            if let Some(window) = app.get_webview_window(label) {
                if let Some(state) = capture(&window, store.state()) {
                    store.record(state, true);
                }
            }
        }
        tauri::WindowEvent::Destroyed => store.flush(),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn primary() -> MonitorRect {
        MonitorRect::new(0, 0, 1920, 1080, 1.0)
    }

    fn saved(x: i32, y: i32, width: u32, height: u32, maximized: bool) -> SavedWindowState {
        SavedWindowState::new(
            SavedRect {
                x,
                y,
                width,
                height,
            },
            maximized,
            None,
        )
    }

    #[test]
    fn keeps_a_visible_window_unchanged() {
        let resolved = sanitize(&saved(300, 200, 1280, 820, false), &[primary()], primary());
        assert_eq!(
            resolved.rect,
            SavedRect {
                x: 300,
                y: 200,
                width: 1280,
                height: 820
            }
        );
        assert!(!resolved.maximized);
    }

    #[test]
    fn recenters_when_the_saved_monitor_is_gone() {
        // Saved on a display that no longer exists.
        let resolved = sanitize(&saved(3000, 200, 1280, 820, false), &[primary()], primary());
        assert_eq!(resolved.rect.width, 1280);
        assert_eq!(resolved.rect.x, (1920 - 1280) / 2);
        assert_eq!(resolved.rect.y, (1080 - 820) / 2);
    }

    #[test]
    fn keeps_a_window_on_a_negative_secondary_monitor() {
        let secondary = MonitorRect::new(-1920, 0, 1920, 1080, 1.0);
        let resolved = sanitize(
            &saved(-1500, 100, 1200, 800, false),
            &[primary(), secondary],
            primary(),
        );
        assert_eq!(
            resolved.rect,
            SavedRect {
                x: -1500,
                y: 100,
                width: 1200,
                height: 800
            }
        );
    }

    #[test]
    fn clamps_to_a_shrunk_resolution() {
        let small = MonitorRect::new(0, 0, 1280, 720, 1.0);
        let resolved = sanitize(&saved(400, 300, 1600, 900, false), &[small], small);
        assert_eq!(resolved.rect.width, 1280);
        assert_eq!(resolved.rect.height, 720);
        assert!(resolved.rect.x <= 1280 - MIN_VISIBLE_WIDTH as i32);
        assert!(resolved.rect.y <= 720 - MIN_VISIBLE_HEIGHT as i32);
    }

    #[test]
    fn respects_the_dpi_when_applying_logical_minimums() {
        let hidpi = MonitorRect::new(0, 0, 3840, 2160, 2.0);
        let resolved = sanitize(&saved(100, 100, 1280, 820, false), &[hidpi], hidpi);
        // 960x640 logical is 1920x1280 physical at 200%.
        assert_eq!(resolved.rect.width, 1920);
        assert_eq!(resolved.rect.height, 1280);
    }

    #[test]
    fn keeps_the_titlebar_reachable_when_partly_offscreen() {
        let resolved = sanitize(
            &saved(-1200, -500, 1280, 820, false),
            &[primary()],
            primary(),
        );
        assert!(resolved.rect.x >= -1200 + MIN_VISIBLE_WIDTH as i32);
        assert!(resolved.rect.y >= 0);
        assert!(resolved.rect.y <= 1080 - MIN_VISIBLE_HEIGHT as i32);
    }

    #[test]
    fn preserves_the_maximized_flag() {
        let resolved = sanitize(&saved(200, 100, 1200, 800, true), &[primary()], primary());
        assert!(resolved.maximized);
        assert_eq!(resolved.rect.width, 1200);
    }

    #[test]
    fn repairs_zero_sized_state() {
        let resolved = sanitize(&saved(10, 10, 0, 0, false), &[primary()], primary());
        assert!(resolved.rect.width >= MIN_LOGICAL.0);
        assert!(resolved.rect.height >= MIN_LOGICAL.1);
    }

    #[test]
    fn falls_back_to_the_primary_when_no_monitor_is_reported() {
        let resolved = sanitize(&saved(300, 200, 1000, 700, false), &[], primary());
        assert_eq!(
            resolved.rect,
            SavedRect {
                x: (1920 - 1000) / 2,
                y: (1080 - 700) / 2,
                width: 1000,
                height: 700
            }
        );
    }

    #[test]
    fn store_roundtrips_and_ignores_corrupt_files() {
        let dir = tempdir().unwrap();
        let path = dir.path().join(STATE_FILE);
        let store = WindowStateStore::new(path.clone());
        assert!(store.state().is_none());

        let state = saved(120, 80, 1440, 900, true);
        store.record(state.clone(), true);
        assert_eq!(WindowStateStore::new(path.clone()).state(), Some(state));

        fs::write(&path, b"{not json").unwrap();
        assert!(WindowStateStore::new(path).state().is_none());
    }

    #[test]
    fn store_rejects_an_unknown_version() {
        let dir = tempdir().unwrap();
        let path = dir.path().join(STATE_FILE);
        let mut state = saved(0, 0, 1000, 700, false);
        state.version = STATE_VERSION + 1;
        fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
        assert!(WindowStateStore::new(path).state().is_none());
    }
}
