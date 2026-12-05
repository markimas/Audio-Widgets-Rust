//! The floating button both programs are built on.
//!
//! - Invisible until you rest the cursor on it, then it fades in (OLED-friendly)
//! - Click-through while hidden: clicks land on whatever is underneath it
//! - Drag to move (unless locked), right-click for a menu, optional tooltip
//!
//! Each program supplies an `App`: what the button looks like and what
//! clicks, the wheel, the menu and so on do. This file does the rest.

use std::cell::RefCell;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::{Duration, Instant};

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONULL, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, ICC_WIN95_CLASSES, INITCOMMONCONTROLSEX, TOOLTIPS_CLASSW, TTF_IDISHWND,
    TTF_SUBCLASS, TTM_ADDTOOLW, TTM_SETMAXTIPWIDTH, TTM_UPDATETIPTEXTW, TTS_ALWAYSTIP,
    TTS_NOPREFIX, TTTOOLINFOW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, ReleaseCapture, SetCapture, UnregisterHotKey, HOT_KEY_MODIFIERS,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::canvas::Canvas;
use crate::log;
use crate::sys::wide;

// Timer ids used here. Programs should use ids from 100 up.
const TIMER_POLL: usize = 1;
const TIMER_FADE: usize = 2;
const TIMER_PING: usize = 3;
const TIMER_HOTKEY_RETRY: usize = 4;
const POLL_MS: u32 = 50;
const FADE_STEP_MS: u32 = 15;

// "Where are you?" ping: rings shrink in around the button, like Windows'
// Ctrl pointer locator, and the button stays visible for a few seconds.
const LOCATE_HOTKEY_ID: i32 = 0x7F01;
const PING_FRAME_MS: u32 = 16;
const PING_PULSE_SECS: f32 = 0.6;
const PING_PULSES: f32 = 2.0;
const PING_SHOW_SECS: u64 = 3;
const PING_CLASS: &str = "AudioWidgetsPingRings";

/// The message that asks every running button to show where it is.
fn locate_message() -> u32 {
    static MSG: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *MSG.get_or_init(|| unsafe { RegisterWindowMessageW(windows::core::w!("AudioWidgets.Locate")) })
}

/// Ask every running button (volume and A/B) to show where it is.
pub fn locate_all() {
    unsafe {
        let _ = PostMessageW(
            Some(HWND(0xFFFF as *mut _)),
            locate_message(),
            WPARAM(0),
            LPARAM(0),
        );
    }
}

/// If a copy with this window class is already running, make it show where it
/// is and return true. (Used when you start a program that's already running.)
pub fn ping_existing(class_name: &str) -> bool {
    let c = wide(class_name);
    unsafe {
        match FindWindowW(PCWSTR(c.as_ptr()), PCWSTR::null()) {
            Ok(h) if !h.is_invalid() => {
                let _ = PostMessageW(Some(h), locate_message(), WPARAM(0), LPARAM(0));
                true
            }
            _ => false,
        }
    }
}

/// Settings that control how the button hides and shows itself.
pub struct Options {
    pub class_name: &'static str,
    pub title: &'static str,
    pub idle_opacity: f32,
    pub hover_opacity: f32,
    pub fade_ms: u32,
    pub reveal_ms: u32,
    /// Clear border (in unscaled pixels, scale already applied) that doesn't count as "on it".
    pub inset: f32,
    /// Hotkey that makes every button show where it is, e.g. "Ctrl+Alt+F". "" = none.
    pub locate_hotkey: String,
}

/// What each program supplies.
#[allow(unused_variables)]
pub trait App {
    /// Size of the window in physical pixels, for scale factor `k` (1.0 = 100% display scaling).
    fn measure(&mut self, c: &Canvas, k: f32) -> (i32, i32);
    /// Draw the button. The canvas is already the size `measure` returned.
    fn draw(&mut self, c: &Canvas, k: f32);
    /// Saved position (physical pixels), if any.
    fn saved_position(&self) -> Option<(i32, i32)>;
    /// Where to put it when there's no usable saved position.
    /// `work` is the main screen minus the taskbar, `screen` the whole main screen.
    fn default_position(&self, work: RECT, screen: RECT, k: f32, size: (i32, i32)) -> (i32, i32);
    fn locked(&self) -> bool;

    fn on_start(&mut self, w: &mut Widget) {}
    fn on_click(&mut self, w: &mut Widget) {}
    fn on_wheel(&mut self, w: &mut Widget, delta: i32) {}
    fn on_middle_click(&mut self, w: &mut Widget) {}
    fn on_hover(&mut self, w: &mut Widget, hovering: bool) {}
    fn on_timer(&mut self, w: &mut Widget, id: usize) {}
    fn on_hotkey(&mut self, w: &mut Widget, id: i32) {}
    fn build_menu(&mut self, w: &mut Widget) -> Menu;
    fn on_command(&mut self, w: &mut Widget, id: u32) {}
    /// Called after the button was dragged somewhere new.
    fn on_moved(&mut self, w: &mut Widget) {}
    fn on_exit(&mut self, w: &mut Widget) {}
}

// ------------------------------ right-click menu ------------------------------

pub struct Menu(HMENU);

impl Menu {
    pub fn new() -> Menu {
        Menu(unsafe { CreatePopupMenu().unwrap_or_default() })
    }

    pub fn item(&self, id: u32, text: &str, checked: bool, enabled: bool) {
        let mut flags = MF_STRING;
        if checked {
            flags |= MF_CHECKED;
        }
        if !enabled {
            flags |= MF_GRAYED;
        }
        let t = wide(text);
        unsafe {
            let _ = AppendMenuW(self.0, flags, id as usize, PCWSTR(t.as_ptr()));
        }
    }

    pub fn separator(&self) {
        unsafe {
            let _ = AppendMenuW(self.0, MF_SEPARATOR, 0, PCWSTR::null());
        }
    }

    pub fn submenu(&self, text: &str, sub: Menu) {
        let t = wide(text);
        unsafe {
            let _ = AppendMenuW(
                self.0,
                MF_POPUP | MF_STRING,
                sub.0 .0 as usize,
                PCWSTR(t.as_ptr()),
            );
        }
        std::mem::forget(sub); // now owned by this menu
    }
}

/// Menus treat "&" as a shortcut marker; this shows it as a real "&".
pub fn menu_text(s: &str) -> String {
    s.replace('&', "&&")
}

// ------------------------------ the button ------------------------------

pub struct Widget {
    pub hwnd: HWND,
    pub canvas: Canvas,
    /// Display scaling of the monitor it's on (1.0 = 100%, 1.5 = 150%).
    pub k: f32,
    opts: Options,
    opacity: f32,
    fade_from: f32,
    fade_to: f32,
    fade_start: Option<Instant>,
    /// The cursor is resting on it and it's clickable.
    pub hovering: bool,
    over_since: Option<Instant>,
    shown: bool,
    show_until: Instant,
    menu_open: bool,
    click_through: bool,
    drag: Option<Drag>,
    tooltip: HWND,
    dirty: bool,
    exit: bool,
    locate_hk: Option<(u32, u32)>,
    locate_owned: bool,
    ping_start: Option<Instant>,
    overlay: HWND,
    overlay_canvas: Option<Canvas>,
}

struct Drag {
    start_cursor: POINT,
    start_window: (i32, i32),
    moved: bool,
}

impl Widget {
    /// Redraw the button soon (after the current event).
    pub fn redraw(&mut self) {
        self.dirty = true;
    }

    /// Keep it visible for at least this long (e.g. after a swap, or at startup).
    pub fn show_for(&mut self, d: Duration) {
        let until = Instant::now() + d;
        if until > self.show_until {
            self.show_until = until;
        }
        self.update_visibility();
    }

    pub fn set_timer(&self, id: usize, ms: u32) {
        unsafe {
            SetTimer(Some(self.hwnd), id, ms, None);
        }
    }

    pub fn kill_timer(&self, id: usize) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), id);
        }
    }

    /// Register a system-wide hotkey. `mods` uses the MOD_* values (Alt=1, Ctrl=2, Shift=4, Win=8).
    pub fn register_hotkey(&self, id: i32, mods: u32, vk: u32) -> bool {
        unsafe {
            RegisterHotKey(
                Some(self.hwnd),
                id,
                HOT_KEY_MODIFIERS(mods | 0x4000 /* no repeat */),
                vk,
            )
            .is_ok()
        }
    }

    pub fn unregister_hotkey(&self, id: i32) {
        unsafe {
            let _ = UnregisterHotKey(Some(self.hwnd), id);
        }
    }

    /// Top-left corner in physical pixels.
    pub fn position(&self) -> (i32, i32) {
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut r);
        }
        (r.left, r.top)
    }

    /// Close the program (after the current event).
    pub fn close(&mut self) {
        self.exit = true;
    }

    pub fn set_tooltip(&mut self, text: &str) {
        if self.tooltip.is_invalid() {
            return;
        }
        let mut t = wide(text);
        let mut ti = tool_info(self.hwnd);
        ti.lpszText = PWSTR(t.as_mut_ptr());
        unsafe {
            SendMessageW(
                self.tooltip,
                TTM_UPDATETIPTEXTW,
                None,
                Some(LPARAM(&ti as *const _ as isize)),
            );
        }
    }

    /// Show where the button is: fade it in, draw shrinking rings around it,
    /// and keep it visible for a few seconds.
    pub fn ping(&mut self) {
        self.show_for(Duration::from_secs(PING_SHOW_SECS));
        if self.overlay.is_invalid() {
            return;
        }
        if self.overlay_canvas.is_none() {
            self.overlay_canvas = Canvas::new().ok();
        }
        self.ping_start = Some(Instant::now());
        self.set_timer(TIMER_PING, PING_FRAME_MS);
        self.ping_step();
    }

    fn ping_step(&mut self) {
        let Some(start) = self.ping_start else {
            self.kill_timer(TIMER_PING);
            return;
        };
        let t = start.elapsed().as_secs_f32();
        if t >= PING_PULSE_SECS * PING_PULSES {
            self.ping_start = None;
            self.kill_timer(TIMER_PING);
            unsafe {
                let _ = ShowWindow(self.overlay, SW_HIDE);
            }
            return;
        }
        let Some(c) = self.overlay_canvas.as_mut() else {
            return;
        };

        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut r);
        }
        let k = self.k;
        let (bw, bh) = ((r.right - r.left) as f32, (r.bottom - r.top) as f32);
        let inner = bw.max(bh) / 2.0 + 6.0 * k; // just outside the button
        let outer = inner + 110.0 * k;
        let side = (2.0 * (outer + 8.0 * k)).ceil() as i32;
        let (cx, cy) = (r.left + (bw / 2.0) as i32, r.top + (bh / 2.0) as i32);

        // Each pulse: a ring shrinks from far out to just around the button.
        let phase = (t % PING_PULSE_SECS) / PING_PULSE_SECS;
        let ease = 1.0 - (1.0 - phase) * (1.0 - phase);
        let radius = outer + (inner - outer) * ease;
        let fade = (phase * std::f32::consts::PI).sin().clamp(0.0, 1.0);
        let alpha = |a: u32| (((a as f32) * fade) as u32) << 24;

        if c.resize(side, side).is_err() || c.begin().is_err() {
            return;
        }
        let mid = side as f32 / 2.0;
        // Dark edge + white ring, so it shows up on light and dark backgrounds.
        let _ = c.ring(mid, mid, radius, alpha(0x90), 6.0 * k);
        let _ = c.ring(mid, mid, radius, alpha(0xFF) | 0xFFFFFF, 3.0 * k);
        let _ = c.end();
        unsafe {
            let _ = SetWindowPos(
                self.overlay,
                Some(HWND_TOPMOST),
                cx - side / 2,
                cy - side / 2,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        c.present(self.overlay, 1.0);
    }

    /// Two programs can't hold the same hotkey, so whichever starts first holds
    /// it and tells the other one; the other keeps trying in case the first closes.
    fn try_register_locate(&mut self) {
        let Some((mods, vk)) = self.locate_hk else {
            return;
        };
        if self.locate_owned {
            return;
        }
        self.locate_owned = self.register_hotkey(LOCATE_HOTKEY_ID, mods, vk);
        if self.locate_owned {
            self.kill_timer(TIMER_HOTKEY_RETRY);
        } else {
            self.set_timer(TIMER_HOTKEY_RETRY, 2000);
        }
    }

    fn set_click_through(&mut self, on: bool) {
        if self.click_through == on {
            return;
        }
        self.click_through = on;
        unsafe {
            let ex = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            let t = WS_EX_TRANSPARENT.0 as isize;
            SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, if on { ex | t } else { ex & !t });
        }
    }

    fn inset_px(&self) -> i32 {
        (self.opts.inset * self.k).round() as i32
    }

    fn cursor_over(&self) -> bool {
        let mut p = POINT::default();
        let mut r = RECT::default();
        unsafe {
            if GetCursorPos(&mut p).is_err() || GetWindowRect(self.hwnd, &mut r).is_err() {
                return false;
            }
        }
        let i = self.inset_px();
        p.x >= r.left + i && p.x < r.right - i && p.y >= r.top + i && p.y < r.bottom - i
    }

    fn update_visibility(&mut self) {
        let want = self.hovering
            || self.menu_open
            || self.drag.is_some()
            || Instant::now() < self.show_until;
        if want != self.shown {
            self.shown = want;
            let target = if want {
                self.opts.hover_opacity
            } else {
                self.opts.idle_opacity
            };
            self.fade_to(target);
        }
    }

    fn fade_to(&mut self, target: f32) {
        if self.opts.fade_ms == 0 {
            self.opacity = target;
            self.canvas.present(self.hwnd, self.opacity);
            return;
        }
        self.fade_from = self.opacity;
        self.fade_to = target;
        self.fade_start = Some(Instant::now());
        self.set_timer(TIMER_FADE, FADE_STEP_MS);
    }

    fn fade_step(&mut self) {
        let Some(start) = self.fade_start else {
            self.kill_timer(TIMER_FADE);
            return;
        };
        let t = (start.elapsed().as_secs_f32() * 1000.0 / self.opts.fade_ms as f32).min(1.0);
        self.opacity = self.fade_from + (self.fade_to - self.fade_from) * t;
        self.canvas.present(self.hwnd, self.opacity);
        if t >= 1.0 {
            self.fade_start = None;
            self.kill_timer(TIMER_FADE);
        }
    }
}

fn tool_info(hwnd: HWND) -> TTTOOLINFOW {
    TTTOOLINFOW {
        // The older (shorter) size works with every version of the tooltip control.
        cbSize: (std::mem::size_of::<TTTOOLINFOW>() - std::mem::size_of::<*mut core::ffi::c_void>())
            as u32,
        uFlags: TTF_IDISHWND | TTF_SUBCLASS,
        hwnd,
        uId: hwnd.0 as usize,
        ..Default::default()
    }
}

// ------------------------------ the program around it ------------------------------

struct Host<A: App> {
    w: Widget,
    app: A,
}

/// What the window procedure has to do once the program's code has finished
/// (these steps run code that can call back into the window).
#[derive(Default)]
struct After {
    result: Option<LRESULT>,
    menu: Option<HMENU>,
    destroy: bool,
}

trait HostDyn {
    fn message(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> After;
    fn menu_done(&mut self, cmd: u32) -> After;
}

thread_local! {
    static HOST: RefCell<Option<Box<dyn HostDyn>>> = RefCell::new(None);
}

impl<A: App> Host<A> {
    fn finish(&mut self) -> After {
        let mut after = After::default();
        if self.w.dirty {
            self.render();
        }
        if self.w.exit {
            // Only once: closing the window sends it more messages, and each one
            // ends up here. Running this again would start a second close from
            // inside the first, and Windows then never sends WM_DESTROY.
            self.w.exit = false;
            self.app.on_exit(&mut self.w);
            after.destroy = true;
        }
        after
    }

    fn render(&mut self) {
        self.w.dirty = false;
        let k = self.w.k;
        let (wpx, hpx) = self.app.measure(&self.w.canvas, k);
        if let Err(e) = self.w.canvas.resize(wpx, hpx) {
            log::error(&format!("Could not resize the drawing area: {e}"));
            return;
        }
        if self.w.canvas.begin().is_ok() {
            self.app.draw(&self.w.canvas, k);
            if let Err(e) = self.w.canvas.end() {
                log::error(&format!("Drawing failed: {e}"));
            }
        }
        self.w.canvas.present(self.w.hwnd, self.w.opacity);
    }

    fn check_dpi(&mut self) {
        let dpi = unsafe { GetDpiForWindow(self.w.hwnd) };
        if dpi > 0 {
            let k = dpi as f32 / 96.0;
            if (k - self.w.k).abs() > 0.001 {
                self.w.k = k;
                self.w.dirty = true;
            }
        }
    }

    fn poll(&mut self) {
        let w = &mut self.w;
        if !w.menu_open && w.drag.is_none() {
            if w.cursor_over() {
                if !w.hovering {
                    match w.over_since {
                        None => w.over_since = Some(Instant::now()),
                        Some(t)
                            if t.elapsed() >= Duration::from_millis(w.opts.reveal_ms as u64) =>
                        {
                            w.hovering = true;
                            w.set_click_through(false);
                            self.app.on_hover(&mut self.w, true);
                        }
                        _ => {}
                    }
                }
            } else {
                w.over_since = None;
                if w.hovering {
                    w.hovering = false;
                    w.set_click_through(true);
                    self.app.on_hover(&mut self.w, false);
                }
            }
        }
        self.w.update_visibility();
        self.check_dpi();
    }
}

fn lo(lp: LPARAM) -> i32 {
    (lp.0 & 0xFFFF) as i16 as i32
}
fn hi(lp: LPARAM) -> i32 {
    ((lp.0 >> 16) & 0xFFFF) as i16 as i32
}

impl<A: App> HostDyn for Host<A> {
    fn message(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> After {
        let mut result = None;
        let mut menu = None;
        match msg {
            WM_TIMER => match wp.0 {
                TIMER_POLL => self.poll(),
                TIMER_FADE => self.w.fade_step(),
                TIMER_PING => self.w.ping_step(),
                TIMER_HOTKEY_RETRY => self.w.try_register_locate(),
                id => self.app.on_timer(&mut self.w, id),
            },
            WM_MOUSEACTIVATE => result = Some(LRESULT(MA_NOACTIVATE as isize)),
            WM_LBUTTONDOWN => {
                let mut p = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut p);
                    SetCapture(self.w.hwnd);
                }
                self.w.drag = Some(Drag {
                    start_cursor: p,
                    start_window: self.w.position(),
                    moved: false,
                });
                result = Some(LRESULT(0));
            }
            WM_MOUSEMOVE => {
                let locked = self.app.locked();
                if let Some(d) = self.w.drag.as_mut() {
                    let mut p = POINT::default();
                    unsafe {
                        let _ = GetCursorPos(&mut p);
                    }
                    let (dx, dy) = (p.x - d.start_cursor.x, p.y - d.start_cursor.y);
                    if !d.moved && !locked && (dx.abs() > 4 || dy.abs() > 4) {
                        d.moved = true;
                    }
                    if d.moved {
                        let (x, y) = (d.start_window.0 + dx, d.start_window.1 + dy);
                        unsafe {
                            let _ = SetWindowPos(
                                self.w.hwnd,
                                None,
                                x,
                                y,
                                0,
                                0,
                                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                            );
                        }
                        self.check_dpi();
                    }
                }
                result = Some(LRESULT(0));
            }
            WM_LBUTTONUP => {
                if let Some(d) = self.w.drag.take() {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    if d.moved {
                        self.app.on_moved(&mut self.w);
                    } else {
                        self.app.on_click(&mut self.w);
                    }
                }
                result = Some(LRESULT(0));
            }
            WM_CAPTURECHANGED => {
                // Capture lost mid-drag (e.g. Alt+Tab): keep wherever it got to.
                if let Some(d) = self.w.drag.take() {
                    if d.moved {
                        self.app.on_moved(&mut self.w);
                    }
                }
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as i32;
                self.app.on_wheel(&mut self.w, delta);
                result = Some(LRESULT(0));
            }
            WM_MBUTTONDOWN => {
                self.app.on_middle_click(&mut self.w);
                result = Some(LRESULT(0));
            }
            WM_RBUTTONUP => {
                self.w.menu_open = true;
                self.w.update_visibility();
                menu = Some(self.app.build_menu(&mut self.w).0);
                result = Some(LRESULT(0));
            }
            WM_HOTKEY if wp.0 as i32 == LOCATE_HOTKEY_ID => locate_all(),
            WM_HOTKEY => self.app.on_hotkey(&mut self.w, wp.0 as i32),
            m if m == locate_message() => {
                self.w.ping();
                result = Some(LRESULT(0));
            }
            WM_DPICHANGED => {
                self.w.k = (wp.0 & 0xFFFF) as f32 / 96.0;
                let r = unsafe { &*(lp.0 as *const RECT) };
                unsafe {
                    let _ = SetWindowPos(
                        self.w.hwnd,
                        None,
                        r.left,
                        r.top,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                self.w.dirty = true;
                result = Some(LRESULT(0));
            }
            WM_CLOSE => {
                self.w.exit = true;
                result = Some(LRESULT(0));
            }
            _ => {}
        }
        let _ = (lo(lp), hi(lp));
        let mut after = self.finish();
        after.result = result;
        after.menu = menu;
        after
    }

    fn menu_done(&mut self, cmd: u32) -> After {
        self.w.menu_open = false;
        if cmd != 0 {
            self.app.on_command(&mut self.w, cmd);
        }
        self.w.update_visibility();
        self.finish()
    }
}

/// Run code against the program's state, unless it's already busy (Windows
/// sometimes sends a message while another one is still being handled; those
/// get the default handling). A crash in the program's code is logged and the
/// button keeps running, like the PowerShell versions did.
fn with_host<F: FnOnce(&mut dyn HostDyn) -> After>(f: F) -> Option<After> {
    HOST.with(|h| {
        let mut guard = h.try_borrow_mut().ok()?;
        let host = guard.as_mut()?;
        match catch_unwind(AssertUnwindSafe(|| f(host.as_mut()))) {
            Ok(a) => Some(a),
            Err(_) => {
                log::error("Recovered from an error while handling an event.");
                Some(After::default())
            }
        }
    })
}

extern "system" fn overlay_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // End the program once the window is gone. WM_NCDESTROY is the very last
    // message a window gets, so it's a safety net in case WM_DESTROY is missed.
    if msg == WM_DESTROY || msg == WM_NCDESTROY {
        unsafe { PostQuitMessage(0) };
        if msg == WM_NCDESTROY {
            return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
        }
        return LRESULT(0);
    }
    let Some(after) = with_host(|h| h.message(msg, wp, lp)) else {
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    };

    let mut after = after;
    if let Some(menu) = after.menu.take() {
        // Show the menu at the cursor and wait for a choice.
        let mut p = POINT::default();
        let cmd = unsafe {
            let _ = GetCursorPos(&mut p);
            let _ = SetForegroundWindow(hwnd);
            let c = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
                p.x,
                p.y,
                None,
                hwnd,
                None,
            );
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            c.0 as u32
        };
        if let Some(a) = with_host(|h| h.menu_done(cmd)) {
            after.destroy |= a.destroy;
        }
    }
    if after.destroy {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return LRESULT(0);
    }
    match after.result {
        Some(r) => r,
        None => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// The main screen: (whole screen, screen minus taskbar, scale factor).
fn primary_monitor() -> (RECT, RECT, f32) {
    unsafe {
        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        (mi.rcMonitor, mi.rcWork, dx as f32 / 96.0)
    }
}

/// Is this point on any screen?
pub fn on_screen(x: i32, y: i32) -> bool {
    unsafe { !MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL).is_invalid() }
}

/// Create the button and run until it is closed.
pub fn run<A: App + 'static>(opts: Options, app: A) -> windows::core::Result<()> {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = wide(opts.class_name);
        let title = wide(opts.title);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        RegisterClassExW(&wc);

        let ex =
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TRANSPARENT;
        let hwnd = CreateWindowExW(
            ex,
            PCWSTR(class.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinst),
            None,
        )?;

        // Tooltip (shown only if the program sets some text).
        let icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_WIN95_CLASSES,
        };
        let _ = InitCommonControlsEx(&icc);
        let tooltip = CreateWindowExW(
            WS_EX_TOPMOST,
            TOOLTIPS_CLASSW,
            PCWSTR::null(),
            WS_POPUP | WINDOW_STYLE(TTS_ALWAYSTIP | TTS_NOPREFIX),
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            Some(hwnd),
            None,
            Some(hinst),
            None,
        )
        .unwrap_or_default();
        if !tooltip.is_invalid() {
            let mut empty = wide("");
            let mut ti = tool_info(hwnd);
            ti.lpszText = PWSTR(empty.as_mut_ptr());
            SendMessageW(
                tooltip,
                TTM_ADDTOOLW,
                None,
                Some(LPARAM(&ti as *const _ as isize)),
            );
            SendMessageW(tooltip, TTM_SETMAXTIPWIDTH, None, Some(LPARAM(600)));
        }

        // See-through window for the "here I am" rings (hidden until used).
        let ping_class = wide(PING_CLASS);
        let pwc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(overlay_proc),
            hInstance: hinst,
            lpszClassName: PCWSTR(ping_class.as_ptr()),
            ..Default::default()
        };
        RegisterClassExW(&pwc);
        let overlay = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            PCWSTR(ping_class.as_ptr()),
            PCWSTR::null(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinst),
            None,
        )
        .unwrap_or_default();

        let locate_hk = if opts.locate_hotkey.trim().is_empty() {
            None
        } else {
            let hk = crate::sys::parse_hotkey(&opts.locate_hotkey);
            if hk.is_none() {
                log::warn(&format!(
                    "Could not understand LocateHotkey '{}'.",
                    opts.locate_hotkey
                ));
            }
            hk
        };

        let (screen, work, primary_k) = primary_monitor();
        let mut w = Widget {
            hwnd,
            canvas: Canvas::new()?,
            k: primary_k,
            opts,
            opacity: 1.0, // shown at launch so you can find it
            fade_from: 1.0,
            fade_to: 1.0,
            fade_start: None,
            hovering: false,
            over_since: None,
            shown: true,
            show_until: Instant::now(),
            menu_open: false,
            click_through: true,
            drag: None,
            tooltip,
            dirty: true,
            exit: false,
            locate_hk,
            locate_owned: false,
            ping_start: None,
            overlay,
            overlay_canvas: None,
        };
        let mut app = app;

        // Position: the saved spot if it's still on a screen, otherwise the program's default.
        let size = app.measure(&w.canvas, w.k);
        let (x, y) = match app.saved_position() {
            Some((x, y)) if on_screen(x + 20, y + 20) => (x, y),
            _ => app.default_position(work, screen, w.k, size),
        };
        let _ = SetWindowPos(
            hwnd,
            None,
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        let dpi = GetDpiForWindow(hwnd);
        if dpi > 0 {
            w.k = dpi as f32 / 96.0;
        }

        app.on_start(&mut w);
        let mut host = Host { w, app };
        host.render();
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        host.w.set_timer(TIMER_POLL, POLL_MS);
        host.w.try_register_locate();
        HOST.with(|h| *h.borrow_mut() = Some(Box::new(host)));

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        HOST.with(|h| h.borrow_mut().take());
    }
    Ok(())
}
