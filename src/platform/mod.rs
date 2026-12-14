use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

pub fn to_wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

pub mod autostart;
pub mod elevation;
pub mod single_instance;
pub mod tray;
pub mod window;
