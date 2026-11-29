//! The app's own log and crash report, in `%LOCALAPPDATA%\<identifier>\logs`:
//! - `yorimichi.log`: one line per event (start, exit, failures). Past 1 MB it becomes
//!   `yorimichi.log.1` and a new file starts, so it never grows without bound.
//! - `crash.log`: written by the panic hook, with the thread, message and backtrace.
//!
//! Only events and error messages are written, never the contents of the VRChat logs.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

const MAX_BYTES: u64 = 1024 * 1024;

/// Same folder Tauri uses for the app's local data (the identifier in tauri.conf.json); known
/// here without Tauri, so the panic hook works before the app is built.
const APP_DIR: &str = "io.github.khlizard.yorimichi";

static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
/// Keeps lines from two threads from interleaving and the rotation from racing a write.
static WRITE: Mutex<()> = Mutex::new(());

pub fn dir() -> Option<PathBuf> {
    DIR.get_or_init(|| {
        let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).or_else(dirs::data_local_dir)?;
        let dir = base.join(APP_DIR).join("logs");
        std::fs::create_dir_all(&dir).ok()?;
        Some(dir)
    })
    .clone()
}

fn now() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

fn write_line(level: &str, msg: &str) {
    let Some(dir) = dir() else { return };
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let path = dir.join("yorimichi.log");
    if std::fs::metadata(&path).map(|m| m.len() >= MAX_BYTES).unwrap_or(false) {
        let _ = std::fs::rename(&path, dir.join("yorimichi.log.1"));
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        // One event per line, so a message with line breaks is folded.
        let _ = writeln!(f, "{} {level} {}", now(), msg.replace(['\r', '\n'], " "));
    }
}

pub fn info(msg: &str) {
    write_line("INFO", msg);
}

pub fn error(msg: &str) {
    write_line("ERROR", msg);
}

/// Records panics in `crash.log` (and the log), keeping the previous hook so the default
/// message still goes to stderr. Call first thing in `run()`.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("unnamed");
        let backtrace = std::backtrace::Backtrace::force_capture();
        error(&format!("panic in thread '{name}': {info}"));
        if let Some(dir) = dir() {
            if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(dir.join("crash.log")) {
                let _ = writeln!(
                    f,
                    "==== {} Yorimichi {}\nthread '{name}': {info}\n{backtrace}\n",
                    now(),
                    env!("CARGO_PKG_VERSION")
                );
            }
        }
        previous(info);
    }));
}

/// Tells the user why the app cannot start (e.g. the WebView2 runtime is missing) and exits.
/// With the release build's windows subsystem there is no console to print to.
pub fn fatal(msg: &str) -> ! {
    error(&format!("fatal: {msg}"));
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let text = wide(msg);
        let title = wide("Yorimichi");
        // SAFETY: both pointers are NUL-terminated UTF-16 buffers that outlive the call; a null
        // owner window is allowed.
        unsafe {
            MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR);
        }
    }
    std::process::exit(1)
}
