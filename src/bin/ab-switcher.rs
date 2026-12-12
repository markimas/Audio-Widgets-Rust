//! A/B Output Switcher for Windows 11 (Rust version)
//! -------------------------------------------------
//! A small floating button that swaps your sound output between two groups of
//! devices, "A" and "B" (for example A = speakers, B = headphones), so you don't
//! have to dig through the Win+Ctrl+V list every time.
//!
//! - Invisible until you rest the cursor on it, then it fades in (OLED-friendly)
//! - Click-through while hidden: clicks land on whatever is underneath it
//! - After a swap it briefly shows which device is now playing, then hides again
//! - Left-click        : swap to the other group (A -> B, B -> A)
//! - Mouse wheel       : step to the next device inside the current group
//! - Hotkey            : swap from anywhere (Ctrl+Alt+S by default)
//! - Drag              : move it anywhere (when not locked)
//! - Right-click       : put each output device in A, B or "Not used";
//!                       lock position, start with Windows, exit
//!
//! When you swap to a group it goes back to the device you last used in that
//! group (if it's still plugged in), otherwise the first connected one.
//! The change applies to every role (normal sound, games and calls), just like
//! picking a device in Win+Ctrl+V.
//!
//! Settings: %APPDATA%\ABOutputSwitcher\settings-rust.json (the top values can be
//! edited in Notepad while the switcher is closed). Log: %APPDATA%\ABOutputSwitcher\switcher.log

#![windows_subsystem = "windows"]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::RECT;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::HiDpi::GetDpiForSystem;

use widget_core::audio::{Audio, Device, Flow};
use widget_core::canvas::{parse_color, rect, Canvas};
use widget_core::log;
use widget_core::sys::{self, SingleInstance};
use widget_core::widget::{self, menu_text, App, Menu, Options, Widget};

const APP_DIR: &str = "ABOutputSwitcher";
const RUN_NAME: &str = "ABOutputSwitcher"; // same as the PowerShell version, so this replaces it
const CLASS_NAME: &str = "ABOutputSwitcherRust";
const MUTEX: &str = "Local\\ABOutputSwitcher_SingleInstance";
const TIMER_DISPLAY: usize = 100;
const HOTKEY_ID: i32 = 0xAB01;

// ============================ SETTINGS YOU CAN EDIT ============================
// These are the defaults. Your own values live in settings-rust.json.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct Settings {
    /// size: 1.0 = normal, 1.5 = 50% bigger
    scale: f32,
    /// 0.0 = fully invisible when idle, e.g. 0.15 = faint ghost
    idle_opacity: f32,
    /// how visible it is while the cursor is over it
    hover_opacity: f32,
    /// fade speed in milliseconds
    fade_ms: u32,
    /// how long to rest the cursor on it before it appears and takes clicks
    reveal_ms: u32,
    /// after a swap, show the new device this long (0 = don't)
    flash_seconds: f32,
    /// show the current device's name next to the A/B letter
    show_name: bool,
    /// longest the name may get before it is cut off with "..."
    name_max_width: f32,
    /// swap A/B from anywhere, e.g. "Ctrl+Alt+S", "Ctrl+Shift+F9". "" = no hotkey
    hotkey: String,
    /// blue
    color_a: String,
    /// orange
    color_b: String,

    /// show where the buttons are (both of them), e.g. "Ctrl+Alt+F". "" = no hotkey
    locate_hotkey: String,

    // ---- remembered by the switcher ----
    left: Option<i32>,
    top: Option<i32>,
    locked: bool,
    /// device id -> "A" or "B"
    assign: BTreeMap<String, String>,
    last_a: Option<String>,
    last_b: Option<String>,
}
// ===============================================================================

impl Default for Settings {
    fn default() -> Self {
        Settings {
            scale: 1.5,
            idle_opacity: 0.0,
            hover_opacity: 1.0,
            fade_ms: 150,
            reveal_ms: 200,
            flash_seconds: 2.0,
            show_name: true,
            name_max_width: 170.0,
            hotkey: "Ctrl+Alt+S".into(),
            color_a: "#FF2F7BEF".into(),
            color_b: "#FFF0961E".into(),
            locate_hotkey: "Ctrl+Alt+F".into(),
            left: None,
            top: None,
            locked: false,
            assign: BTreeMap::new(),
            last_a: None,
            last_b: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Group {
    A,
    B,
}

impl Group {
    fn from(s: &str) -> Option<Group> {
        match s {
            "A" => Some(Group::A),
            "B" => Some(Group::B),
            _ => None,
        }
    }
    fn letter(self) -> &'static str {
        match self {
            Group::A => "A",
            Group::B => "B",
        }
    }
    fn other(self) -> Group {
        match self {
            Group::A => Group::B,
            Group::B => Group::A,
        }
    }
}

struct Switcher {
    s: Settings,
    file: PathBuf,
    audio: Audio,
    devs: Vec<Device>,
    /// The device the button currently shows (None = not shown yet).
    shown_id: Option<Option<String>>,
    note_until: Option<Instant>,
    name_text: String,
    name_visible: bool,
    letter: &'static str,
    badge: u32,
    name_w: f32,
    color_a: u32,
    color_b: u32,
    hotkey_on: bool,
    menu_devs: Vec<Device>,
    first_run: bool,
}

const COLOR_NONE: u32 = 0xFF555555;

impl Switcher {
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

    fn group_of(&self, id: &str) -> Option<Group> {
        self.s.assign.get(id).and_then(|g| Group::from(g))
    }

    fn last(&self, g: Group) -> Option<&String> {
        match g {
            Group::A => self.s.last_a.as_ref(),
            Group::B => self.s.last_b.as_ref(),
        }
    }

    fn set_last(&mut self, g: Group, id: Option<String>) {
        match g {
            Group::A => self.s.last_a = id,
            Group::B => self.s.last_b = id,
        }
    }

    fn update_devices(&mut self) {
        match self.audio.list() {
            Ok(d) => self.devs = d,
            Err(e) => log::error(&format!("Could not list devices: {e}")),
        }
    }

    fn group_devices(&self, g: Group) -> Vec<Device> {
        self.devs
            .iter()
            .filter(|d| self.group_of(&d.id) == Some(g))
            .cloned()
            .collect()
    }

    fn show_note(&mut self, w: &mut Widget, text: &str, seconds: u64) {
        self.name_text = text.to_string();
        self.name_visible = true;
        self.note_until = Some(Instant::now() + Duration::from_secs(seconds));
        w.show_for(Duration::from_secs(seconds)); // keep it visible while the message is up
        w.redraw();
    }

    /// Show the current default device: its group letter + colour, and its name.
    fn update_display(&mut self, w: &mut Widget, force: bool) {
        let id = self.audio.default_id();
        if !force {
            let note_on = self.note_until.map(|t| Instant::now() < t).unwrap_or(false);
            let note_expired = !note_on && self.note_until.is_some();
            if note_on {
                return; // leave the message up
            }
            if self.shown_id.as_ref() == Some(&id) && !note_expired {
                return; // nothing changed
            }
        }

        if self.shown_id.as_ref() != Some(&id) || force {
            self.update_devices();
        }
        self.shown_id = Some(id.clone());
        self.note_until = None;

        let g = id.as_deref().and_then(|i| self.group_of(i));
        let (letter, badge) = match g {
            Some(Group::A) => ("A", self.color_a),
            Some(Group::B) => ("B", self.color_b),
            None => ("?", COLOR_NONE),
        };
        self.letter = letter;
        self.badge = badge;
        if let Some(g) = g {
            self.set_last(g, id.clone());
        }

        let name = match &id {
            Some(i) => self
                .devs
                .iter()
                .find(|d| &d.id == i)
                .map(|d| d.name.clone())
                .unwrap_or_else(|| "Unknown device".into()),
            None => "No output device".into(),
        };
        self.name_text = name.clone();
        self.name_visible = self.s.show_name;

        let group_text = match g {
            Some(g) => format!(" (group {})", g.letter()),
            None => " (not in A or B)".into(),
        };
        let hk = if self.hotkey_on {
            format!("\r\nHotkey: {}", self.s.hotkey)
        } else {
            String::new()
        };
        w.set_tooltip(&format!(
            "Now playing on: {name}{group_text}\r\n\r\nClick: swap A / B\r\nWheel: next device in this group\r\nRight-click: choose which devices are A and B{hk}"
        ));
        w.redraw();
    }

    fn switch_to_device(&mut self, w: &mut Widget, dev: &Device, g: Group) {
        match self.audio.set_default(&dev.id) {
            Ok(()) => {
                self.set_last(g, Some(dev.id.clone()));
                self.save(Some(w));
                self.update_display(w, true);
                // Flash the new device for a moment (handy when swapping with the hotkey).
                if self.s.flash_seconds > 0.0 {
                    w.show_for(Duration::from_secs_f32(self.s.flash_seconds));
                }
            }
            Err(e) => {
                log::error(&format!("Could not switch to '{}': {e}", dev.name));
                self.show_note(w, &format!("Couldn't switch to {}", dev.name), 4);
            }
        }
    }

    fn switch_group(&mut self, w: &mut Widget, g: Group) {
        self.update_devices();
        let list = self.group_devices(g);
        if list.is_empty() {
            self.show_note(
                w,
                &format!("No {} devices yet - right-click to pick some", g.letter()),
                4,
            );
            return;
        }
        let pick = self
            .last(g)
            .and_then(|last| list.iter().find(|d| &d.id == last))
            .unwrap_or(&list[0])
            .clone();
        self.switch_to_device(w, &pick, g);
    }

    fn swap_group(&mut self, w: &mut Widget) {
        let cur = self.audio.default_id().and_then(|id| self.group_of(&id));
        let target = match cur {
            Some(g) => g.other(),
            None => Group::A,
        };
        self.switch_group(w, target);
    }

    /// Mouse wheel: step through the devices of the group you're in.
    fn step_in_group(&mut self, w: &mut Widget, dir: i32) {
        self.update_devices();
        let id = self.audio.default_id();
        let Some(g) = id.as_deref().and_then(|i| self.group_of(i)) else {
            self.show_note(w, "This device is not in A or B", 3);
            return;
        };
        let list = self.group_devices(g);
        if list.len() < 2 {
            self.show_note(w, &format!("Only one {} device", g.letter()), 2);
            return;
        }
        let i = list
            .iter()
            .position(|d| Some(&d.id) == id.as_ref())
            .unwrap_or(0) as i32;
        let n = list.len() as i32;
        let next = list[(((i + dir) % n + n) % n) as usize].clone();
        self.switch_to_device(w, &next, g);
    }

    fn set_assign(&mut self, w: &mut Widget, id: &str, g: Option<Group>) {
        match g {
            Some(g) => {
                self.s.assign.insert(id.to_string(), g.letter().to_string());
            }
            None => {
                self.s.assign.remove(id);
            }
        }
        for k in [Group::A, Group::B] {
            if self.last(k).map(|s| s.as_str()) == Some(id) && g != Some(k) {
                self.set_last(k, None);
            }
        }
        self.save(Some(w));
        self.update_display(w, true);
    }
}

// Menu command ids. Device entries are 1000 + device index * 3 + (0 = A, 1 = B, 2 = not used).
const ID_SWITCH_A: u32 = 1;
const ID_SWITCH_B: u32 = 2;
const ID_SOUND_SETTINGS: u32 = 3;
const ID_LOCK: u32 = 4;
const ID_STARTUP: u32 = 5;
const ID_EXIT: u32 = 9;
const ID_DEVICE_BASE: u32 = 1000;

impl App for Switcher {
    fn measure(&mut self, c: &Canvas, k: f32) -> (i32, i32) {
        let s = self.s.scale;
        let (m, pad, b, badge) = (4.0 * s * k, 5.0 * s * k, (1.0 * k).max(1.0), 30.0 * s * k);
        self.name_w = if self.name_visible {
            c.measure(
                &self.name_text,
                "Segoe UI",
                12.0 * s * k,
                400,
                self.s.name_max_width * s * k,
            )
            .unwrap_or(0.0)
        } else {
            0.0
        };
        let name_block = if self.name_visible {
            16.0 * s * k + self.name_w
        } else {
            0.0
        };
        let w = 2.0 * (m + b + pad) + badge + name_block;
        let h = 2.0 * (m + b + pad) + badge;
        (w.ceil() as i32, h.ceil() as i32)
    }

    fn draw(&mut self, c: &Canvas, k: f32) {
        let s = self.s.scale;
        let (w, h) = (c.w as f32, c.h as f32);
        let (m, pad, b, badge) = (4.0 * s * k, 5.0 * s * k, (1.0 * k).max(1.0), 30.0 * s * k);
        let _ = c.pill(
            rect(m, m, w - m, h - m),
            20.0 * s * k,
            0xE61F1F1F,
            0x40FFFFFF,
            b,
        );

        let bx = m + b + pad;
        let by = (h - badge) / 2.0;
        let _ = c.circle(bx + badge / 2.0, by + badge / 2.0, badge / 2.0, self.badge);
        let _ = c.text(
            self.letter,
            "Segoe UI",
            17.0 * s * k,
            700,
            0xFFFFFFFF,
            rect(bx, by, bx + badge, by + badge),
            true,
        );

        if self.name_visible {
            let nx = bx + badge + 8.0 * s * k;
            let _ = c.text(
                &self.name_text,
                "Segoe UI",
                12.0 * s * k,
                400,
                0xFFEDEDED,
                rect(nx, m, nx + self.name_w + 1.0, h - m),
                false,
            );
        }
    }

    fn saved_position(&self) -> Option<(i32, i32)> {
        Some((self.s.left?, self.s.top?))
    }

    fn default_position(&self, work: RECT, _screen: RECT, k: f32, _size: (i32, i32)) -> (i32, i32) {
        let s = self.s.scale;
        (
            work.right - (320.0 * s * k) as i32,
            work.bottom - (70.0 * s * k) as i32,
        )
    }

    fn locked(&self) -> bool {
        self.s.locked
    }

    fn on_start(&mut self, w: &mut Widget) {
        // Global hotkey.
        if !self.s.hotkey.trim().is_empty() {
            match sys::parse_hotkey(&self.s.hotkey) {
                Some((mods, vk)) => {
                    self.hotkey_on = w.register_hotkey(HOTKEY_ID, mods, vk);
                    if self.hotkey_on {
                        log::info(&format!("Hotkey {} registered.", self.s.hotkey));
                    } else {
                        log::warn(&format!(
                            "Hotkey {} is already used by another program; pick another in the settings.",
                            self.s.hotkey
                        ));
                    }
                }
                None => log::warn(&format!("Could not understand hotkey '{}'.", self.s.hotkey)),
            }
        }

        // On first run, put whatever is playing now in group A so the button has a starting point.
        if self.first_run {
            if let Some(d) = self.audio.default_id() {
                self.s.assign.insert(d.clone(), "A".into());
                self.s.last_a = Some(d);
            }
        }

        self.update_display(w, true);
        w.show_for(Duration::from_secs(3)); // show it at launch so you can find it
        if self.first_run {
            self.show_note(w, "Right-click me to choose your A and B devices", 10);
            self.save(Some(w));
        }
        // Check about once a second so the button follows changes made elsewhere
        // (Win+Ctrl+V, unplugging headphones, etc.).
        w.set_timer(TIMER_DISPLAY, 1000);
    }

    fn on_timer(&mut self, w: &mut Widget, id: usize) {
        if id == TIMER_DISPLAY {
            self.update_display(w, false);
        }
    }

    fn on_click(&mut self, w: &mut Widget) {
        self.swap_group(w);
    }

    fn on_wheel(&mut self, w: &mut Widget, delta: i32) {
        self.step_in_group(w, if delta > 0 { -1 } else { 1 });
    }

    fn on_hotkey(&mut self, w: &mut Widget, id: i32) {
        if id == HOTKEY_ID {
            self.swap_group(w);
        }
    }

    // Rebuilt every time it opens, so newly plugged-in devices show up.
    fn build_menu(&mut self, _w: &mut Widget) -> Menu {
        self.update_devices();
        let cur = self.audio.default_id();
        let m = Menu::new();
        m.item(0, "Output devices - choose A, B or not used:", false, false);
        for (i, d) in self.devs.iter().enumerate() {
            let g = self.group_of(&d.id);
            let tag = match g {
                Some(g) => format!("[{}]", g.letter()),
                None => "[ - ]".into(),
            };
            let now = if Some(&d.id) == cur.as_ref() {
                "   (playing now)"
            } else {
                ""
            };
            let sub = Menu::new();
            let base = ID_DEVICE_BASE + i as u32 * 3;
            sub.item(base, "Group A", g == Some(Group::A), true);
            sub.item(base + 1, "Group B", g == Some(Group::B), true);
            sub.item(base + 2, "Not used", g.is_none(), true);
            m.submenu(&format!("{tag}  {}{now}", menu_text(&d.name)), sub);
        }
        if self.devs.is_empty() {
            m.item(0, "(no output devices found)", false, false);
        }
        self.menu_devs = self.devs.clone();

        m.separator();
        m.item(ID_SWITCH_A, "Switch to A", false, true);
        m.item(ID_SWITCH_B, "Switch to B", false, true);
        m.item(ID_SOUND_SETTINGS, "Sound settings...", false, true);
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
            ID_SWITCH_A => self.switch_group(w, Group::A),
            ID_SWITCH_B => self.switch_group(w, Group::B),
            ID_SOUND_SETTINGS => sys::open("ms-settings:sound"),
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
            id if id >= ID_DEVICE_BASE => {
                let idx = ((id - ID_DEVICE_BASE) / 3) as usize;
                let g = match (id - ID_DEVICE_BASE) % 3 {
                    0 => Some(Group::A),
                    1 => Some(Group::B),
                    _ => None,
                };
                if let Some(d) = self.menu_devs.get(idx).cloned() {
                    self.set_assign(w, &d.id, g);
                }
            }
            _ => {}
        }
    }

    fn on_moved(&mut self, w: &mut Widget) {
        self.save(Some(w));
    }

    fn on_exit(&mut self, w: &mut Widget) {
        self.save(Some(w));
        if self.hotkey_on {
            w.unregister_hotkey(HOTKEY_ID);
        }
        log::info("Exited.");
    }
}

/// Settings from the PowerShell version (settings.json), so the first Rust run
/// keeps your A/B groups, position and choices. Its positions were in 96-DPI units.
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
    if let Some(obj) = v["Assign"].as_object() {
        for (id, g) in obj {
            if let Some(g) = g.as_str().filter(|g| *g == "A" || *g == "B") {
                s.assign.insert(id.clone(), g.to_string());
            }
        }
    }
    s.last_a = v["LastA"].as_str().map(String::from);
    s.last_b = v["LastB"].as_str().map(String::from);
    log::info(&format!(
        "Imported settings from the PowerShell version ({} devices in A/B).",
        s.assign.len()
    ));
    true
}

fn main() {
    let dir = log::app_dir(APP_DIR);
    log::init(dir.clone(), "switcher");
    sys::enable_dpi_awareness();

    let Some(_instance) = SingleInstance::acquire(MUTEX) else {
        // Already running: if it's the Rust version, make it show where it is.
        if widget::ping_existing(CLASS_NAME) {
            log::info("Already running; showed where it is.");
            return;
        }
        log::info("Another copy (probably the PowerShell version) is already running; exiting.");
        sys::message_box(
            "A/B Output Switcher",
            "The A/B Output Switcher is already running.\n\nIf the old PowerShell version is running, right-click it and choose Exit, then start this one again.",
        );
        return;
    };

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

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

    let v = sys::windows_version();
    log::info(&format!(
        "Started (Rust). Windows build {}.{} ({})",
        v.build, v.ubr, v.display
    ));

    let audio = match Audio::new(Flow::Output) {
        Ok(a) => a,
        Err(e) => {
            log::error(&format!("Fatal: could not open Windows audio: {e}"));
            return;
        }
    };

    let opts = Options {
        class_name: CLASS_NAME,
        title: "A/B Output Switcher",
        idle_opacity: s.idle_opacity,
        hover_opacity: s.hover_opacity,
        fade_ms: s.fade_ms,
        reveal_ms: s.reveal_ms,
        inset: 4.0 * s.scale, // the clear margin around the pill doesn't count as "on it"
        locate_hotkey: s.locate_hotkey.clone(),
    };

    let color_a = parse_color(&s.color_a, 0xFF2F7BEF);
    let color_b = parse_color(&s.color_b, 0xFFF0961E);
    let name_visible = s.show_name;
    let app = Switcher {
        s,
        file,
        audio,
        devs: Vec::new(),
        shown_id: None,
        note_until: None,
        name_text: String::new(),
        name_visible,
        letter: "?",
        badge: COLOR_NONE,
        name_w: 0.0,
        color_a,
        color_b,
        hotkey_on: false,
        menu_devs: Vec::new(),
        first_run,
    };
    if let Err(e) = widget::run(opts, app) {
        log::error(&format!("Fatal: {e}"));
    }
}
