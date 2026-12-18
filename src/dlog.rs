//! Debug log: every request, retry and decision goes to %APPDATA%\DropDesk\debug.log (rotated at 2 MB).
//! Never write tokens or response bodies of auth endpoints here.

use std::io::Write;
use std::sync::Mutex;

static LOCK: Mutex<()> = Mutex::new(());
const MAX_BYTES: u64 = 2 * 1024 * 1024;

pub fn log(msg: impl AsRef<str>) {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = crate::store::dir().join("debug.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_BYTES) {
        let _ = std::fs::rename(&path, crate::store::dir().join("debug.old.log"));
    }
    let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) else { return };
    let t = chrono::Local::now().format("%H:%M:%S%.3f");
    let th = std::thread::current();
    let _ = writeln!(f, "{t} [{}] {}", th.name().unwrap_or("?"), msg.as_ref());
}

/// `dlog!("x {}", y)` formats only when called, nothing else to set up.
#[macro_export]
macro_rules! dlog {
    ($($arg:tt)*) => { $crate::dlog::log(format!($($arg)*)) };
}
