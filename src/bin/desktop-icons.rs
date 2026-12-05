//! Desktop Icons Toggle for Windows 11 (Rust version)
//! ---------------------------------------------------
//! A tiny floating button, the same size and style as the Volume Widget, that
//! hides and shows the icons on your desktop.
//!
//! - Invisible until you hover over it, then it fades in (OLED-friendly)
//! - Click-through while hidden: clicks land on whatever is underneath it
//! - Left-click        : hide the desktop icons; click again to show them
//! - Drag              : move it anywhere (when not locked)
//! - Right-click       : menu (lock position, start with Windows, exit)
//! - Ctrl+Alt+F        : shows where it is, together with the other two buttons
//!
//! It flips the same "Show desktop icons" setting as right-click on the desktop
//! > View, so the two always agree.
//!
//! Settings: %APPDATA%\DesktopIconsToggle\settings-rust.json (the top values can be
//! edited in Notepad while the button is closed). Log: %APPDATA%\DesktopIconsToggle\icons.log

#![windows_subsystem = "windows"]

use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, FindWindowW, IsWindowVisible, SendMessageW, WM_COMMAND,
};

use widget_core::canvas::{rect, Canvas};
use widget_core::log;
use widget_core::sys::{self, SingleInstance};
use widget_core::widget::{self, App, Menu, Options, Widget};

const APP_DIR: &str = "DesktopIconsToggle";
const RUN_NAME: &str = "DesktopIconsToggle";
const CLASS_NAME: &str = "DesktopIconsToggleRust";
const MUTEX: &str = "Local\\DesktopIconsToggle_SingleInstance";

/// The desktop's own "View > Show desktop icons" command. Sending it to the
/// desktop window flips the setting exactly as the right-click menu does.
const CMD_TOGGLE_DESKTOP_ICONS: usize = 0x7402;

// ============================ SETTINGS YOU CAN EDIT ============================
// These are the defaults. Your own values live in settings-rust.json.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct Settings {
    /// size: 1.0 = normal, 1.25 = 25% bigger, 1.5 = 50% bigger (2.0 = same as the Volume Widget)
    scale: f32,
    /// 0.0 = fully invisible when idle, e.g. 0.15 = faint ghost
    idle_opacity: f32,
    /// how visible it is while the cursor is over it
    hover_opacity: f32,
    /// fade speed in milliseconds
    fade_ms: u32,
    /// how long to rest the cursor on it before it appears and takes clicks
    reveal_ms: u32,

    /// show where the buttons are (all of them), e.g. "Ctrl+Alt+F". "" = no hotkey
    locate_hotkey: String,

    // ---- remembered by the button ----
    left: Option<i32>,
    top: Option<i32>,
    locked: bool,
}
// ===============================================================================

impl Default for Settings {
    fn default() -> Self {
        Settings {
            scale: 2.0,
            idle_opacity: 0.0,
            hover_opacity: 1.0,
            fade_ms: 150,
            reveal_ms: 200,
            locate_hotkey: "Ctrl+Alt+F".into(),
            left: None,
            top: None,
            locked: false,
        }
    }
}

// ------------------------------ the desktop ------------------------------

/// The window that holds the desktop icons ("SHELLDLL_DefView"). Usually it sits
/// in "Progman"; with a wallpaper slideshow Windows moves it into a "WorkerW".
fn desktop_view() -> Option<HWND> {
    unsafe {
        if let Ok(progman) = FindWindowW(w!("Progman"), PCWSTR::null()) {
            if let Ok(view) = FindWindowExW(Some(progman), None, w!("SHELLDLL_DefView"), PCWSTR::null()) {
                if !view.is_invalid() {
                    return Some(view);
                }
            }
        }
        let mut found = HWND(std::ptr::null_mut());
        let _ = EnumWindows(
            Some(find_view_in_workerw),
            LPARAM(&mut found as *mut HWND as isize),
        );
        if found.is_invalid() {
            None
        } else {
            Some(found)
        }
    }
}

unsafe extern "system" fn find_view_in_workerw(top: HWND, out: LPARAM) -> BOOL {
    if let Ok(view) = FindWindowExW(Some(top), None, w!("SHELLDLL_DefView"), PCWSTR::null()) {
        if !view.is_invalid() {
            *(out.0 as *mut HWND) = view;
            return BOOL(0); // found it, stop looking
        }
    }
    BOOL(1)
}

/// The list of icons itself, inside the desktop window.
fn icon_list() -> Option<HWND> {
    let view = desktop_view()?;
    unsafe {
        FindWindowExW(Some(view), None, w!("SysListView32"), PCWSTR::null())
            .ok()
            .filter(|h| !h.is_invalid())
    }
}

/// Are the desktop icons showing right now?
fn icons_visible() -> bool {
    match icon_list() {
        Some(list) => unsafe { IsWindowVisible(list).as_bool() },
        None => true,
    }
}

/// Flip "Show desktop icons". Returns false if the desktop couldn't be found.
fn toggle_icons() -> bool {
    let Some(view) = desktop_view() else {
        return false;
    };
    unsafe {
        SendMessageW(
            view,
            WM_COMMAND,
            Some(WPARAM(CMD_TOGGLE_DESKTOP_ICONS)),
            Some(LPARAM(0)),
        );
    }
    true
}

// ------------------------------ the button ------------------------------

struct IconsToggle {
    s: Settings,
    file: PathBuf,
    icon_font: String,
    /// what the button last showed, so it can catch changes made elsewhere
    showing: bool,
    first_run: bool,
}

impl IconsToggle {
    fn save(&mut self, w: Option<&Widget>) {
        if let Some(w) = w {
            let (x, y) = w.position();
            self.s.left = Some(x);
            self.s.top = Some(y);
        }
        let result = serde_json::to_string_pretty(&self.s)
            .map_err(|e| e.to_string())
            .and_then(|json| {
                if let Some(dir) = self.file.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                std::fs::write(&self.file, json).map_err(|e| e.to_string())
            });
        if let Err(e) = result {
            log::error(&format!("Could not save settings: {e}"));
        }
    }

    /// Re-read the real state and update the picture and tooltip if it changed.
    fn refresh(&mut self, w: &mut Widget) {
        let now = icons_visible();
        if now != self.showing {
            self.showing = now;
            w.redraw();
        }
        w.set_tooltip(if self.showing {
            "Hide desktop icons"
        } else {
            "Show desktop icons"
        });
    }

    fn toggle(&mut self, w: &mut Widget) {
        if toggle_icons() {
            // The desktop takes a moment to apply it; read it back afterwards.
            std::thread::sleep(Duration::from_millis(60));
            self.showing = icons_visible();
            log::info(&format!(
                "Desktop icons are now {}.",
                if self.showing { "shown" } else { "hidden" }
            ));
        } else {
            log::error("Could not find the desktop window, so nothing was changed.");
        }
        w.redraw();
        self.refresh(w);
    }
}

const ID_TOGGLE: u32 = 1;
const ID_LOCK: u32 = 2;
const ID_STARTUP: u32 = 4;
const ID_EXIT: u32 = 9;

impl App for IconsToggle {
    fn measure(&mut self, _c: &Canvas, k: f32) -> (i32, i32) {
        // Same size as the Volume Widget.
        let side = (52.0 * self.s.scale * k).round() as i32;
        (side, side)
    }

    fn draw(&mut self, c: &Canvas, k: f32) {
        let s = self.s.scale;
        let side = c.w as f32;
        let m = 4.0 * s * k;
        let r = rect(m, m, side - m, side - m);
        let _ = c.pill(r, 22.0 * s * k, 0xE61F1F1F, 0x40FFFFFF, (1.0 * k).max(1.0));
        // Segoe Fluent Icons / Segoe MDL2 Assets:
        // U+E890 = open eye (icons showing), U+ED1A = crossed-out eye (icons hidden)
        let (glyph, color) = if self.showing {
            ("\u{E890}", 0xFFEDEDED)
        } else {
            ("\u{ED1A}", 0xFF9A9A9A)
        };
        let _ = c.text(glyph, &self.icon_font, 19.0 * s * k, 400, color, r, true);
    }

    fn saved_position(&self) -> Option<(i32, i32)> {
        Some((self.s.left?, self.s.top?))
    }

    fn default_position(&self, _work: RECT, screen: RECT, k: f32, size: (i32, i32)) -> (i32, i32) {
        // Bottom-right, a little to the left of where the Volume Widget starts.
        let x = screen.right - (280.0 * k) as i32;
        let y = screen.bottom - (12.0 * k) as i32 - size.1;
        (x, y)
    }

    fn locked(&self) -> bool {
        self.s.locked
    }

    fn on_start(&mut self, w: &mut Widget) {
        self.showing = icons_visible();
        self.refresh(w);
        w.redraw();
        // Show it clearly for a few seconds at launch so you can find it, then fade out.
        w.show_for(Duration::from_secs(if self.first_run { 8 } else { 3 }));
        if self.first_run {
            self.save(Some(w));
        }
    }

    fn on_click(&mut self, w: &mut Widget) {
        self.toggle(w);
    }

    fn on_hover(&mut self, w: &mut Widget, hovering: bool) {
        // Catch changes made from the desktop's own right-click menu.
        if hovering {
            self.refresh(w);
        }
    }

    fn build_menu(&mut self, w: &mut Widget) -> Menu {
        self.refresh(w);
        let m = Menu::new();
        m.item(
            ID_TOGGLE,
            if self.showing {
                "Hide desktop icons"
            } else {
                "Show desktop icons"
            },
            false,
            true,
        );
        m.separator();
        m.item(ID_LOCK, "Lock position", self.s.locked, true);
        m.item(
            ID_STARTUP,
            "Start with Windows",
            sys::startup_enabled(RUN_NAME),
            true,
        );
        m.separator();
        m.item(ID_EXIT, "Exit", false, true);
        m
    }

    fn on_command(&mut self, w: &mut Widget, id: u32) {
        match id {
            ID_TOGGLE => self.toggle(w),
            ID_LOCK => {
                self.s.locked = !self.s.locked;
                self.save(Some(w));
            }
            ID_STARTUP => {
                let on = !sys::startup_enabled(RUN_NAME);
                match sys::set_startup(RUN_NAME, on) {
                    Ok(()) => log::info(&format!("Start with Windows set to {on}.")),
                    Err(e) => log::error(&format!("Could not change Start with Windows: {e}")),
                }
            }
            ID_EXIT => w.close(),
            _ => {}
        }
    }

    fn on_moved(&mut self, w: &mut Widget) {
        self.save(Some(w));
    }

    fn on_exit(&mut self, w: &mut Widget) {
        self.save(Some(w));
        log::info("Exited.");
    }
}

fn main() {
    let dir = log::app_dir(APP_DIR);
    log::init(dir.clone(), "icons");
    sys::enable_dpi_awareness();

    let Some(_instance) = SingleInstance::acquire(MUTEX) else {
        // Already running: make it show where it is.
        widget::ping_existing(CLASS_NAME);
        log::info("Already running; showed where it is.");
        return;
    };

    let file = dir.join("settings-rust.json");
    let mut first_run = false;
    let mut s: Settings = match std::fs::read_to_string(&file) {
        Ok(text) => serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_else(|e| {
            log::warn(&format!(
                "Could not read settings-rust.json, using defaults: {e}"
            ));
            Settings::default()
        }),
        Err(_) => {
            first_run = true;
            Settings::default()
        }
    };
    s.scale = s.scale.clamp(0.5, 6.0);
    log::info("Started (Rust).");

    let opts = Options {
        class_name: CLASS_NAME,
        title: "Desktop Icons Toggle",
        idle_opacity: s.idle_opacity,
        hover_opacity: s.hover_opacity,
        fade_ms: s.fade_ms,
        reveal_ms: s.reveal_ms,
        inset: 4.0 * s.scale,
        locate_hotkey: s.locate_hotkey.clone(),
    };

    let icon_font = match widget_core::canvas::Canvas::new() {
        Ok(c) => c.pick_font(&["Segoe Fluent Icons", "Segoe MDL2 Assets"]),
        Err(_) => "Segoe MDL2 Assets".into(),
    };

    let app = IconsToggle {
        s,
        file,
        icon_font,
        showing: true,
        first_run,
    };
    if let Err(e) = widget::run(opts, app) {
        log::error(&format!("Fatal: {e}"));
    }
}
