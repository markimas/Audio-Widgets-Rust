//! Small Windows helpers shared by both programs.

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND};
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
    REG_SZ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, VIRTUAL_KEY,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, MB_ICONINFORMATION, MB_OK, SW_SHOWNORMAL,
};

/// Text for Windows API calls: UTF-16 with a 0 at the end.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Sharp scaling on every monitor. The manifest already asks for this in the
/// normal (MSVC) build; this covers other builds. Errors are fine to ignore.
pub fn enable_dpi_awareness() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// Only one copy at a time. Returns None if another copy (Rust or the old
/// PowerShell version, which uses the same name) is already running.
pub struct SingleInstance(HANDLE);

impl SingleInstance {
    pub fn acquire(name: &str) -> Option<SingleInstance> {
        let n = wide(name);
        unsafe {
            let h = CreateMutexW(None, true, PCWSTR(n.as_ptr())).ok()?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(h);
                return None;
            }
            Some(SingleInstance(h))
        }
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

pub fn message_box(title: &str, text: &str) {
    let t = wide(title);
    let m = wide(text);
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(m.as_ptr()),
            PCWSTR(t.as_ptr()),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

// ------------------------------ Start with Windows ------------------------------

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

/// Is there an entry with this name in HKCU\...\Run?
pub fn startup_enabled(name: &str) -> bool {
    let n = wide(name);
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            PCWSTR(n.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            None,
            None,
        )
        .is_ok()
    }
}

/// Add or remove the startup entry. The entry points at this .exe. It uses the
/// same name as the PowerShell version, so it replaces that one.
pub fn set_startup(name: &str, on: bool) -> Result<(), String> {
    let n = wide(name);
    unsafe {
        if on {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let value = wide(&format!("\"{}\"", exe.display()));
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                PCWSTR(n.as_ptr()),
                REG_SZ.0,
                Some(value.as_ptr() as *const _),
                (value.len() * 2) as u32,
            )
            .ok()
            .map_err(|e| e.to_string())
        } else {
            let r = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, PCWSTR(n.as_ptr()));
            if r.is_ok() || r.0 == 2 {
                Ok(()) // 2 = it wasn't there, which is fine
            } else {
                Err(r.to_hresult().message())
            }
        }
    }
}

// ------------------------------ Windows version ------------------------------

pub struct WinVersion {
    pub build: u32,
    pub ubr: u32,
    pub display: String,
}

fn reg_string(key: PCWSTR, name: PCWSTR) -> Option<String> {
    let mut buf = [0u16; 128];
    let mut size = (buf.len() * 2) as u32;
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key,
            name,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
        .ok()
        .ok()?;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

pub fn windows_version() -> WinVersion {
    let key = w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
    let build = reg_string(key, w!("CurrentBuildNumber"))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let display = reg_string(key, w!("DisplayVersion")).unwrap_or_else(|| "?".into());
    let mut ubr: u32 = 0;
    let mut size = 4u32;
    unsafe {
        let _ = RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key,
            w!("UBR"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut ubr as *mut u32 as *mut _),
            Some(&mut size),
        );
    }
    WinVersion {
        build,
        ubr,
        display,
    }
}

// ------------------------------ key presses ------------------------------

fn key(vk: u16, ext: bool, up: bool) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if ext {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Press keys in order, then release them in reverse order.
/// Each entry is (virtual key, is it an "extended" key).
pub fn chord(keys: &[(u16, bool)]) {
    let mut inputs: Vec<INPUT> = keys.iter().map(|&(vk, ext)| key(vk, ext, false)).collect();
    inputs.extend(keys.iter().rev().map(|&(vk, ext)| key(vk, ext, true)));
    unsafe {
        SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

pub const VK_VOLUME_MUTE: u16 = 0xAD;
pub const VK_VOLUME_DOWN: u16 = 0xAE;
pub const VK_VOLUME_UP: u16 = 0xAF;
const VK_CONTROL: u16 = 0x11;
const VK_LWIN: u16 = 0x5B;

pub fn tap_media_key(vk: u16) {
    chord(&[(vk, true)]);
}

/// Win + Ctrl + V: the sound output / volume mixer panel.
pub fn win_ctrl_v() {
    chord(&[(VK_CONTROL, false), (VK_LWIN, true), (0x56, false)]);
}

/// Win + A: Quick Settings.
pub fn win_a() {
    chord(&[(VK_LWIN, true), (0x41, false)]);
}

/// Open a link such as "ms-settings:sound".
pub fn open(target: &str) {
    let t = wide(target);
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(t.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// Used where an HWND is needed but none exists yet.
pub fn no_window() -> HWND {
    HWND(std::ptr::null_mut())
}

// ------------------------------ hotkeys ------------------------------

/// "Ctrl+Alt+S" -> (modifiers, virtual key). None if it can't be understood.
pub fn parse_hotkey(text: &str) -> Option<(u32, u32)> {
    let mut mods = 0u32;
    let mut vk = 0u32;
    for part in text.split('+').map(|p| p.trim()).filter(|p| !p.is_empty()) {
        let p = part.to_ascii_lowercase();
        match p.as_str() {
            "ctrl" | "control" => mods |= 2,
            "alt" => mods |= 1,
            "shift" => mods |= 4,
            "win" | "windows" => mods |= 8,
            _ => vk = key_code(&p)?,
        }
    }
    if vk == 0 {
        None
    } else {
        Some((mods, vk))
    }
}

fn key_code(p: &str) -> Option<u32> {
    let bytes = p.as_bytes();
    // Single letter or digit
    if bytes.len() == 1 && (bytes[0].is_ascii_alphabetic() || bytes[0].is_ascii_digit()) {
        return Some(bytes[0].to_ascii_uppercase() as u32);
    }
    // D0-D9 (WPF style names)
    if bytes.len() == 2 && bytes[0] == b'd' && bytes[1].is_ascii_digit() {
        return Some(bytes[1] as u32);
    }
    // F1-F24
    if let Some(n) = p.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
        if (1..=24).contains(&n) {
            return Some(0x70 + n - 1);
        }
    }
    // NumPad0-9
    if let Some(n) = p.strip_prefix("numpad").and_then(|n| n.parse::<u32>().ok()) {
        if n <= 9 {
            return Some(0x60 + n);
        }
    }
    Some(match p {
        "space" => 0x20,
        "enter" | "return" => 0x0D,
        "tab" => 0x09,
        "esc" | "escape" => 0x1B,
        "backspace" | "back" => 0x08,
        "insert" | "ins" => 0x2D,
        "delete" | "del" => 0x2E,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" | "pgup" | "prior" => 0x21,
        "pagedown" | "pgdn" | "next" => 0x22,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "pause" => 0x13,
        "scroll" | "scrolllock" => 0x91,
        "printscreen" | "prtsc" => 0x2C,
        "oemtilde" | "`" | "~" => 0xC0,
        "oemminus" | "-" => 0xBD,
        "oemplus" | "=" => 0xBB,
        "oemcomma" | "," => 0xBC,
        "oemperiod" | "." => 0xBE,
        "multiply" => 0x6A,
        "add" => 0x6B,
        "subtract" => 0x6D,
        "divide" => 0x6F,
        _ => return None,
    })
}
