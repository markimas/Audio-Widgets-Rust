//! Shared code for the Volume Widget and the A/B Output Switcher.
//!
//! - `log`     : the small log file each program writes (it has no console)
//! - `sys`     : Windows helpers (startup entry, single instance, key presses, ...)
//! - `canvas`  : draws the button with Direct2D onto a see-through window
//! - `widget`  : the floating button itself: hide until hover, fade, click-through,
//!               drag, right-click menu, tooltip, timers
//! - `audio`   : lists output devices and sets the default one (used by the A/B switcher)

pub mod audio;
pub mod canvas;
pub mod log;
pub mod sys;
pub mod widget;
