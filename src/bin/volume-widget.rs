//! Volume Widget for Windows 11 (Rust version)
//! -------------------------------------------
//! A tiny floating button that opens the Windows volume panel. It is meant for
//! people who keep the taskbar on auto-hide (e.g. to protect an OLED screen).
//!
//! - Invisible until you hover over it, then it fades in (OLED-friendly)
//! - Click-through while hidden: clicks land on whatever is underneath it
//! - Left-click        : open the volume panel (Win+Ctrl+V by default)
//! - Mouse wheel       : volume up / down (shows Windows' own volume pop-up)
//! - Middle-click      : mute / unmute
//! - Drag              : move it anywhere (when not locked)
//! - Right-click       : menu (lock position, open on hover, start with Windows, exit)
//!
//! Settings: %APPDATA%\VolumeWidget\settings-rust.json (the top values can be
//! edited in Notepad while the widget is closed). Log: %APPDATA%\VolumeWidget\widget.log

#![windows_subsystem = "windows"]

use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::HiDpi::GetDpiForSystem;

use widget_core::canvas::{rect, Canvas};
use widget_core::log;
use widget_core::sys::{self, SingleInstance};
use widget_core::widget::{self, App, Menu, Options, Widget};

const APP_DIR: &str = "VolumeWidget";
const RUN_NAME: &str = "VolumeWidget"; // same as the PowerShell version, so this replaces it
const CLASS_NAME: &str = "VolumeWidgetRust";
const MUTEX: &str = "Local\\VolumeWidget_SingleInstance";
const TIMER_HOVER_OPEN: usize = 100;

// ============================ SETTINGS YOU CAN EDIT ============================
// These are the defaults. Your own values live in settings-rust.json.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct Settings {
    /// size: 1.0 = normal, 1.25 = 25% bigger, 1.5 = 50% bigger
    scale: f32,
    /// 0.0 = fully invisible when idle, e.g. 0.15 = faint ghost
    idle_opacity: f32,
    /// how visible it is while the cursor is over it
    hover_opacity: f32,
    /// fade speed in milliseconds
    fade_ms: u32,
    /// how long to rest the cursor on it before it appears and takes clicks
    reveal_ms: u32,
    /// how long to hover before it opens (only if "Open on hover" is on)
    hover_delay_ms: u32,
    /// "Mixer" = Win+Ctrl+V, "QuickSettings" = Win+A, "SoundSettings" = Settings > System > Sound
    click_action: String,

    /// show where the buttons are (both of them), e.g. "Ctrl+Alt+F". "" = no hotkey
    locate_hotkey: String,

    // ---- remembered by the widget ----
    left: Option<i32>,
    top: Option<i32>,
    locked: bool,
    open_on_hover: bool,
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
            hover_delay_ms: 350,
            click_action: "Mixer".into(),
            locate_hotkey: "Ctrl+Alt+F".into(),
            left: None,
            top: None,
            locked: false,
            open_on_hover: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum ClickAction {
    Mixer,
    QuickSettings,
    SoundSettings,
}

struct VolumeWidget {
    s: Settings,
    file: PathBuf,
    action: ClickAction,
    icon_font: String,
    hover_fired: bool,
    first_run: bool,
}

impl VolumeWidget {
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

    fn open_panel(&self) {
        match self.action {
            ClickAction::Mixer => sys::win_ctrl_v(),
            ClickAction::QuickSettings => sys::win_a(),
            ClickAction::SoundSettings => sys::open("ms-settings:sound"),
        }
    }
}

const ID_OPEN: u32 = 1;
const ID_LOCK: u32 = 2;
const ID_HOVER: u32 = 3;
const ID_STARTUP: u32 = 4;
const ID_EXIT: u32 = 9;

impl App for VolumeWidget {
    fn measure(&mut self, _c: &Canvas, k: f32) -> (i32, i32) {
        let side = (52.0 * self.s.scale * k).round() as i32;
        (side, side)
    }

    fn draw(&mut self, c: &Canvas, k: f32) {
        let s = self.s.scale;
        let side = c.w as f32;
        let m = 4.0 * s * k;
        let r = rect(m, m, side - m, side - m);
        let _ = c.pill(r, 22.0 * s * k, 0xE61F1F1F, 0x40FFFFFF, (1.0 * k).max(1.0));
        // U+E767 = the speaker icon in Segoe Fluent Icons / Segoe MDL2 Assets
        let _ = c.text(
            "\u{E767}",
            &self.icon_font,
            19.0 * s * k,
            400,
            0xFFEDEDED,
            r,
            true,
        );
    }

    fn saved_position(&self) -> Option<(i32, i32)> {
        Some((self.s.left?, self.s.top?))
    }

    fn default_position(&self, _work: RECT, screen: RECT, k: f32, size: (i32, i32)) -> (i32, i32) {
        // Bottom-right corner, just above where the taskbar pops up.
        let x = screen.right - (160.0 * k) as i32;
        let y = screen.bottom - (12.0 * k) as i32 - size.1;
        (x, y)
    }

    fn locked(&self) -> bool {
        self.s.locked
    }

    fn on_start(&mut self, w: &mut Widget) {
        // Show it clearly for a few seconds at launch so you can find it, then fade out.
        w.show_for(Duration::from_secs(if self.first_run { 8 } else { 3 }));
        if self.first_run {
            self.save(Some(w));
        }
    }

    fn on_click(&mut self, _w: &mut Widget) {
        self.open_panel();
    }

    fn on_wheel(&mut self, _w: &mut Widget, delta: i32) {
        sys::tap_media_key(if delta > 0 {
            sys::VK_VOLUME_UP
        } else {
            sys::VK_VOLUME_DOWN
        });
    }

    fn on_middle_click(&mut self, _w: &mut Widget) {
        sys::tap_media_key(sys::VK_VOLUME_MUTE);
    }

    fn on_hover(&mut self, w: &mut Widget, hovering: bool) {
        if hovering {
            if self.s.open_on_hover {
                w.set_timer(TIMER_HOVER_OPEN, self.s.hover_delay_ms.max(1));
            }
        } else {
            self.hover_fired = false;
            w.kill_timer(TIMER_HOVER_OPEN);
        }
    }

    fn on_timer(&mut self, w: &mut Widget, id: usize) {
        if id == TIMER_HOVER_OPEN {
            w.kill_timer(TIMER_HOVER_OPEN);
            if w.hovering && !self.hover_fired && self.s.open_on_hover {
                self.hover_fired = true;
                self.open_panel();
            }
        }
    }

    fn build_menu(&mut self, _w: &mut Widget) -> Menu {
        let m = Menu::new();
        m.item(ID_OPEN, "Open volume panel", false, true);
        m.separator();
        m.item(ID_LOCK, "Lock position", self.s.locked, true);
        m.item(ID_HOVER, "Open on hover", self.s.open_on_hover, true);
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
            ID_OPEN => self.open_panel(),
            ID_LOCK => {
                self.s.locked = !self.s.locked;
                self.save(Some(w));
            }
            ID_HOVER => {
                self.s.open_on_hover = !self.s.open_on_hover;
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

/// Settings from the PowerShell version (settings.json), so the first Rust run
/// keeps your position and choices. Its positions were in 96-DPI units.
fn import_old(dir: &std::path::Path, s: &mut Settings) -> bool {
    let Ok(text) = std::fs::read_to_string(dir.join("settings.json")) else {
        return false;
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}'))
    else {
        return false;
    };
    let k = unsafe { GetDpiForSystem() } as f64 / 96.0;
    if let (Some(l), Some(t)) = (v["Left"].as_f64(), v["Top"].as_f64()) {
        s.left = Some((l * k).round() as i32);
        s.top = Some((t * k).round() as i32);
    }
    if let Some(b) = v["Locked"].as_bool() {
        s.locked = b;
    }
    if let Some(b) = v["OpenOnHover"].as_bool() {
        s.open_on_hover = b;
    }
    log::info("Imported settings from the PowerShell version.");
    true
}

fn main() {
    let dir = log::app_dir(APP_DIR);
    log::init(dir.clone(), "widget");
    sys::enable_dpi_awareness();

    let Some(_instance) = SingleInstance::acquire(MUTEX) else {
        // Already running: if it's the Rust version, make it show where it is.
        if widget::ping_existing(CLASS_NAME) {
            log::info("Already running; showed where it is.");
            return;
        }
        log::info("Another copy (probably the PowerShell version) is already running; exiting.");
        sys::message_box(
            "Volume Widget",
            "The Volume Widget is already running.\n\nIf the old PowerShell version is running, right-click it and choose Exit, then start this one again.",
        );
        return;
    };

    // Settings: the Rust file, or the PowerShell version's on the first run.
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
            let mut s = Settings::default();
            first_run = !import_old(&dir, &mut s);
            s
        }
    };
    s.scale = s.scale.clamp(0.5, 6.0);

    // Win+Ctrl+V (the sound output / volume mixer panel) first shipped in Windows 11
    // 22H2 with the September 2023 update (build 22621.2361) and is in every build
    // from 23H2 (22631) on. On older builds the shortcut does nothing, so fall back.
    let v = sys::windows_version();
    let has_win_ctrl_v = v.build >= 22631 || (v.build == 22621 && v.ubr >= 2361);
    log::info(&format!(
        "Started (Rust). Windows build {}.{} ({}), ClickAction={}",
        v.build, v.ubr, v.display, s.click_action
    ));

    let mut action = match s.click_action.to_ascii_lowercase().as_str() {
        "mixer" => ClickAction::Mixer,
        "quicksettings" => ClickAction::QuickSettings,
        "soundsettings" => ClickAction::SoundSettings,
        other => {
            log::warn(&format!("Unknown ClickAction '{other}'; using Mixer."));
            ClickAction::Mixer
        }
    };
    if action == ClickAction::Mixer && !has_win_ctrl_v {
        // Win+A is Quick Settings (with a volume slider) on every Windows 11 build.
        // Before Windows 11 (build 22000) it opens a different panel, so use Settings.
        action = if v.build >= 22000 {
            ClickAction::QuickSettings
        } else {
            ClickAction::SoundSettings
        };
        log::warn(&format!(
            "This build has no Win+Ctrl+V volume panel; using {action:?} instead."
        ));
    }

    let opts = Options {
        class_name: CLASS_NAME,
        title: "Volume Widget",
        idle_opacity: s.idle_opacity,
        hover_opacity: s.hover_opacity,
        fade_ms: s.fade_ms,
        reveal_ms: s.reveal_ms,
        inset: 4.0 * s.scale, // the clear margin around the pill doesn't count as "on it"
        locate_hotkey: s.locate_hotkey.clone(),
    };

    let icon_font = match widget_core::canvas::Canvas::new() {
        Ok(c) => c.pick_font(&["Segoe Fluent Icons", "Segoe MDL2 Assets"]),
        Err(_) => "Segoe MDL2 Assets".into(),
    };

    let app = VolumeWidget {
        s,
        file,
        action,
        icon_font,
        hover_fired: false,
        first_run,
    };
    if let Err(e) = widget::run(opts, app) {
        log::error(&format!("Fatal: {e}"));
    }
}
