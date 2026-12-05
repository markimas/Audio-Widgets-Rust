//! A tiny log file. The programs run without a console window, so anything
//! that goes wrong is written here instead. When the log passes 256 KB it is
//! renamed to `<name>.old.log` and a fresh one is started.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;

use windows::Win32::System::SystemInformation::GetLocalTime;

const MAX_BYTES: u64 = 256 * 1024;

struct Log {
    dir: PathBuf,
    file: PathBuf,
    old: PathBuf,
}

static LOG: OnceLock<Log> = OnceLock::new();

/// The folder in %APPDATA% where a program keeps its settings and log.
pub fn app_dir(name: &str) -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join(name)
}

/// Call once at startup. `file_stem` is e.g. "widget" for widget.log / widget.old.log.
pub fn init(dir: PathBuf, file_stem: &str) {
    let file = dir.join(format!("{file_stem}.log"));
    let old = dir.join(format!("{file_stem}.old.log"));
    let _ = LOG.set(Log { dir, file, old });

    // A crash (Rust "panic") is logged before anything else happens.
    std::panic::set_hook(Box::new(|info| {
        error(&format!("Crash: {info}"));
    }));
}

pub fn write(level: &str, msg: &str) {
    let Some(log) = LOG.get() else { return };
    // Logging must never take the program down, so every error is ignored.
    let _ = fs::create_dir_all(&log.dir);
    if let Ok(meta) = fs::metadata(&log.file) {
        if meta.len() > MAX_BYTES {
            let _ = fs::rename(&log.file, &log.old);
        }
    }
    let t = unsafe { GetLocalTime() };
    let line = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} [{}] {}\r\n",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, level, msg
    );
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log.file) {
        let _ = f.write_all(line.as_bytes());
    }
}

pub fn info(msg: &str) {
    write("INFO", msg)
}
pub fn warn(msg: &str) {
    write("WARN", msg)
}
pub fn error(msg: &str) {
    write("ERROR", msg)
}
