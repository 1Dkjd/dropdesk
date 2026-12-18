//! Windows shell glue: one running copy, tray icon, start with Windows.
//! Plain Win32 calls and `reg.exe`, so no extra crates beyond `tray-icon`.

use crate::miner::Cmd;
use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::process::Command;
use crate::rules::TrayKind;
use crate::store::TrayClick;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

pub const TITLE: &str = "DropDesk";
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_NAME: &str = "DropDesk";
const NO_WINDOW: u32 = 0x0800_0000;
const ERROR_ALREADY_EXISTS: u32 = 183;

unsafe extern "system" {
    fn FindWindowW(class: *const u16, title: *const u16) -> *mut c_void;
    fn ShowWindow(hwnd: *mut c_void, cmd: i32) -> i32;
    fn SetForegroundWindow(hwnd: *mut c_void) -> i32;
    fn CreateMutexW(attrs: *const c_void, owner: i32, name: *const u16) -> *mut c_void;
    fn GetLastError() -> u32;
    fn GetSystemPowerStatus(status: *mut [u8; 12]) -> i32;
    fn RegisterHotKey(hwnd: *mut c_void, id: i32, modifiers: u32, vk: u32) -> i32;
    fn UnregisterHotKey(hwnd: *mut c_void, id: i32) -> i32;
    fn GetMessageW(msg: *mut Msg, hwnd: *mut c_void, min: u32, max: u32) -> i32;
    fn PeekMessageW(msg: *mut Msg, hwnd: *mut c_void, min: u32, max: u32, remove: u32) -> i32;
    fn PostThreadMessageW(thread: u32, msg: u32, w: usize, l: isize) -> i32;
    fn GetCurrentThreadId() -> u32;
    fn TranslateMessage(msg: *const Msg) -> i32;
    fn DispatchMessageW(msg: *const Msg) -> isize;
}

#[repr(C)]
struct Msg {
    hwnd: *mut c_void,
    message: u32,
    w: usize,
    l: isize,
    time: u32,
    pt_x: i32,
    pt_y: i32,
}

static COMPACT_REQ: AtomicBool = AtomicBool::new(false);

/// True once after the tray's "Compact mode" item was clicked.
pub fn take_compact_request() -> bool {
    COMPACT_REQ.swap(false, Ordering::Relaxed)
}

/// True when the PC is running on battery (AC line status 0). Unknown counts as mains.
pub fn on_battery() -> bool {
    let mut st = [0u8; 12]; // SYSTEM_POWER_STATUS: byte 0 is ACLineStatus
    unsafe { GetSystemPowerStatus(&mut st) != 0 && st[0] == 0 }
}

/// App icon for toasts, written to the data folder so Windows can read it.
const TOAST_ICON: &[u8] = include_bytes!("../assets/icon-256.png");

/// Registers DropDesk as its own notification sender (name and icon in the toast header, instead of "Windows
/// PowerShell"), downloads the picture to a local file, and shows a Windows toast. Runs PowerShell hidden, only
/// when something happens; everything goes through environment variables so nothing needs quoting.
///
/// `body` is the bold second line, `extra` the small grey line at the bottom, `image` an https picture shown
/// beside the text (the app icon when empty or when the download fails).
pub fn toast_rich(title: &str, body: &str, extra: &str, image: &str) {
    const SCRIPT: &str = r#"$ErrorActionPreference='Stop'; $id='DropDesk.Miner'; $k='HKCU:\Software\Classes\AppUserModelId\'+$id; if(-not(Test-Path $k)){New-Item $k -Force|Out-Null}; New-ItemProperty $k -Name DisplayName -Value 'DropDesk' -Force|Out-Null; New-ItemProperty $k -Name IconUri -Value $env:TL_ICON -Force|Out-Null; New-ItemProperty $k -Name IconBackgroundColor -Value 'FF18181C' -Force|Out-Null; $img=''; if($env:TL_IMG){try{$h=[BitConverter]::ToString([Security.Cryptography.SHA1]::Create().ComputeHash([Text.Encoding]::UTF8.GetBytes($env:TL_IMG))).Replace('-','');$f=Join-Path $env:TL_CACHE ($h+'.png');if(-not(Test-Path $f)){Invoke-WebRequest -Uri $env:TL_IMG -OutFile $f -TimeoutSec 6 -UseBasicParsing};$img=$f}catch{}}; if(-not $img){$img=$env:TL_ICON}; $e={param($s)[Security.SecurityElement]::Escape($s)}; $xml='<toast><visual><binding template="ToastGeneric"><image placement="appLogoOverride" src="'+(& $e $img)+'"/><text>'+(& $e $env:TL_TITLE)+'</text><text>'+(& $e $env:TL_BODY)+'</text>'; if($env:TL_EXTRA){$xml+='<text placement="attribution">'+(& $e $env:TL_EXTRA)+'</text>'}; $xml+='</binding></visual></toast>'; [void][Windows.UI.Notifications.ToastNotificationManager,Windows.UI.Notifications,ContentType=WindowsRuntime]; [void][Windows.UI.Notifications.ToastNotification,Windows.UI.Notifications,ContentType=WindowsRuntime]; [void][Windows.Data.Xml.Dom.XmlDocument,Windows.Data.Xml.Dom,ContentType=WindowsRuntime]; $d=New-Object Windows.Data.Xml.Dom.XmlDocument; $d.LoadXml($xml); $n=[Windows.UI.Notifications.ToastNotification]::new($d); [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($id).Show($n)"#;
    let dir = crate::store::dir().join("toast");
    let _ = std::fs::create_dir_all(&dir);
    let icon = dir.join("icon.png");
    if std::fs::metadata(&icon).map(|m| m.len() != TOAST_ICON.len() as u64).unwrap_or(true) {
        let _ = std::fs::write(&icon, TOAST_ICON);
    }
    let (title, body, extra, image) = (title.to_string(), body.to_string(), extra.to_string(), image.to_string());
    std::thread::spawn(move || {
        let r = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", SCRIPT])
            .env("TL_TITLE", &title)
            .env("TL_BODY", &body)
            .env("TL_EXTRA", &extra)
            .env("TL_IMG", &image)
            .env("TL_ICON", &icon)
            .env("TL_CACHE", &dir)
            .creation_flags(NO_WINDOW)
            .output();
        match r {
            Ok(o) if o.status.success() => crate::dlog!("toast shown: {title}"),
            Ok(o) => crate::dlog!("toast failed: {}", String::from_utf8_lossy(&o.stderr).chars().take(200).collect::<String>()),
            Err(e) => crate::dlog!("toast failed: {e}"),
        }
    });
}

/// A plain toast: title and one line of text.
pub fn toast(title: &str, body: &str) {
    toast_rich(title, body, "", "");
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn main_window() -> *mut c_void {
    unsafe { FindWindowW(std::ptr::null(), wide(TITLE).as_ptr()) }
}

pub fn show_window() {
    let h = main_window();
    if !h.is_null() {
        unsafe {
            ShowWindow(h, 5); // SW_SHOW
            ShowWindow(h, 9); // SW_RESTORE (un-minimise)
            SetForegroundWindow(h);
        }
    }
}

pub fn hide_window() {
    let h = main_window();
    if !h.is_null() {
        unsafe { ShowWindow(h, 0) }; // SW_HIDE
    }
}

/// Deletes the previous exe left behind by an update (a running exe can be renamed but not deleted).
pub fn remove_old_exe() {
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())) {
        let _ = std::fs::remove_file(dir.join("dropdesk.old"));
        let _ = std::fs::remove_file(dir.join("dropdesk.update"));
    }
}

/// Starts a fresh copy of the exe (the new version after an update) and ends this one.
pub fn restart() {
    if let Ok(exe) = std::env::current_exe() {
        if Command::new(exe).arg("--restarted").spawn().is_ok() {
            std::process::exit(0);
        }
    }
}

/// False when another copy is already running (that copy's window is brought forward).
pub fn single_instance() -> bool {
    let h = unsafe { CreateMutexW(std::ptr::null(), 0, wide("Local\\DropDeskMiner").as_ptr()) };
    // the handle is kept for the life of the process on purpose
    if h.is_null() || unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
        return true;
    }
    show_window();
    false
}

fn reg(args: &[&str]) -> bool {
    Command::new("reg").args(args).creation_flags(NO_WINDOW).output().map(|o| o.status.success()).unwrap_or(false)
}

pub fn autostart_enabled() -> bool {
    reg(&["query", RUN_KEY, "/v", RUN_NAME])
}

pub fn set_autostart(on: bool) -> bool {
    if !on {
        return reg(&["delete", RUN_KEY, "/v", RUN_NAME, "/f"]);
    }
    let Ok(exe) = std::env::current_exe() else { return false };
    let cmd = format!("\"{}\" --minimized", exe.display());
    reg(&["add", RUN_KEY, "/v", RUN_NAME, "/t", "REG_SZ", "/d", &cmd, "/f"])
}

/// If start-with-Windows is on, point it at where the exe is now (it may have been moved or updated).
pub fn refresh_autostart() {
    if autostart_enabled() {
        set_autostart(true);
    }
}

thread_local! {
    // The icon lives on the tray thread, which owns its window and pumps its messages. tray-icon updates
    // go through SendMessage to that window, so no other thread may call them while holding a lock the
    // tray thread could wait on; other threads only leave a note in `PENDING` and wake this thread.
    static TRAY: std::cell::RefCell<Option<TrayIcon>> = const { std::cell::RefCell::new(None) };
}
static PENDING: Mutex<Option<(TrayKind, String)>> = Mutex::new(None);
static LAST_TRAY: Mutex<Option<(TrayKind, String)>> = Mutex::new(None);
static TRAY_THREAD: AtomicU32 = AtomicU32::new(0);
static CLICK: AtomicU8 = AtomicU8::new(0);

pub fn set_tray_click(c: TrayClick) {
    CLICK.store(c as u8, Ordering::Relaxed);
}

/// Asks the tray thread to change the icon colour and hover text. Never blocks; unchanged values are skipped.
pub fn set_tray(kind: TrayKind, text: &str) {
    {
        let Ok(mut last) = LAST_TRAY.lock() else { return };
        if last.as_ref().is_some_and(|(k, t)| *k == kind && t == text) {
            return;
        }
        *last = Some((kind, text.to_string()));
    }
    if let Ok(mut p) = PENDING.lock() {
        *p = Some((kind, text.to_string()));
    }
    let t = TRAY_THREAD.load(Ordering::Relaxed);
    if t != 0 {
        unsafe { PostThreadMessageW(t, WM_APP, 0, 0) };
    }
}

fn apply_pending(shown: &mut Option<TrayKind>) {
    let Some((kind, text)) = PENDING.lock().ok().and_then(|mut p| p.take()) else { return };
    TRAY.with(|t| {
        if let Some(t) = t.borrow().as_ref() {
            if *shown != Some(kind) {
                let _ = t.set_icon(Some(icon(kind)));
                *shown = Some(kind);
            }
            let _ = t.set_tooltip(Some(text));
        }
    });
}

// ------------------------------------------------------------ global hotkeys

static HOTKEYS_ON: AtomicBool = AtomicBool::new(false);
static HOTKEY_THREAD: AtomicU32 = AtomicU32::new(0);
static HOTKEYS_FAILED: AtomicBool = AtomicBool::new(false);
const WM_APP: u32 = 0x8000;
const WM_HOTKEY: u32 = 0x0312;
const MOD_ALT_CTRL_NOREPEAT: u32 = 0x0001 | 0x0002 | 0x4000;
const HK_PAUSE: i32 = 1;
const HK_COMPACT: i32 = 2;

/// True when Windows refused a hotkey (another program already owns it).
pub fn hotkeys_failed() -> bool {
    HOTKEYS_FAILED.load(Ordering::Relaxed)
}

/// Turns Ctrl+Alt+P (pause or resume) and Ctrl+Alt+C (compact window) on or off.
pub fn set_hotkeys(on: bool) {
    HOTKEYS_ON.store(on, Ordering::Relaxed);
    let t = HOTKEY_THREAD.load(Ordering::Relaxed);
    if t != 0 {
        unsafe { PostThreadMessageW(t, WM_APP, 0, 0) };
    }
}

/// One thread that sleeps in `GetMessageW` (no polling) and only wakes for a hotkey or a switch.
pub fn start_hotkeys(ctx: &eframe::egui::Context, tx: std::sync::mpsc::Sender<Cmd>, on: bool) {
    HOTKEYS_ON.store(on, Ordering::Relaxed);
    let ctx = ctx.clone();
    let _ = std::thread::Builder::new().name("hotkeys".into()).spawn(move || {
        let mut msg = Msg { hwnd: std::ptr::null_mut(), message: 0, w: 0, l: 0, time: 0, pt_x: 0, pt_y: 0 };
        let mut registered = false;
        unsafe {
            PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, 0); // creates this thread's message queue
            HOTKEY_THREAD.store(GetCurrentThreadId(), Ordering::Relaxed);
        }
        loop {
            let want = HOTKEYS_ON.load(Ordering::Relaxed);
            if want != registered {
                unsafe {
                    if want {
                        let a = RegisterHotKey(std::ptr::null_mut(), HK_PAUSE, MOD_ALT_CTRL_NOREPEAT, 0x50) != 0;
                        let b = RegisterHotKey(std::ptr::null_mut(), HK_COMPACT, MOD_ALT_CTRL_NOREPEAT, 0x43) != 0;
                        HOTKEYS_FAILED.store(!(a && b), Ordering::Relaxed);
                        crate::dlog!("hotkeys: on (pause ok={a}, compact ok={b})");
                    } else {
                        UnregisterHotKey(std::ptr::null_mut(), HK_PAUSE);
                        UnregisterHotKey(std::ptr::null_mut(), HK_COMPACT);
                        HOTKEYS_FAILED.store(false, Ordering::Relaxed);
                        crate::dlog!("hotkeys: off");
                    }
                }
                registered = want;
            }
            if unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } <= 0 {
                break;
            }
            if msg.message == WM_HOTKEY {
                match msg.w as i32 {
                    HK_PAUSE => {
                        let _ = tx.send(Cmd::TogglePause);
                    }
                    HK_COMPACT => {
                        COMPACT_REQ.store(true, Ordering::Relaxed);
                        show_window();
                        ctx.request_repaint();
                    }
                    _ => {}
                }
            }
        }
    });
}

fn icon(kind: TrayKind) -> Icon {
    const N: u32 = 32;
    let mut px = crate::brand::tray_pixels();
    if kind == TrayKind::Idle {
        // signed out / not mining: the same logo, dimmed
        for p in px.chunks_exact_mut(4) {
            for c in &mut p[..3] {
                *c = (*c as f32 * 0.5) as u8;
            }
        }
    }
    // status dot, bottom right: amber = expiring soon, red = login expired, grey = paused
    let dot = match kind {
        TrayKind::Expiring => Some([245, 165, 20, 255]),
        TrayKind::AuthExpired => Some([225, 55, 55, 255]),
        TrayKind::Paused => Some([150, 150, 160, 255]),
        TrayKind::Mining | TrayKind::Idle => None,
    };
    if let Some(dot) = dot {
        for y in 0..N {
            for x in 0..N {
                let d2 = (x as f32 - 24.5).powi(2) + (y as f32 - 24.5).powi(2);
                if d2 <= 7.5f32.powi(2) {
                    let i = ((y * N + x) * 4) as usize;
                    px[i..i + 4].copy_from_slice(&if d2 > 5.5f32.powi(2) { [20, 20, 28, 255] } else { dot });
                }
            }
        }
    }
    Icon::from_rgba(px, N, N).expect("32x32 rgba")
}

/// Puts the icon in the tray, on its own thread with its own message loop (it sleeps until a click or update).
pub fn start_tray(ctx: &eframe::egui::Context, tx: std::sync::mpsc::Sender<Cmd>) {
    let ctx = ctx.clone();
    let _ = std::thread::Builder::new().name("tray".into()).spawn(move || run_tray(ctx, tx));
}

fn run_tray(ctx: eframe::egui::Context, tx: std::sync::mpsc::Sender<Cmd>) {
    let open = MenuItem::new("Open DropDesk", true, None);
    let pause = MenuItem::new("Pause / Resume", true, None);
    let snooze = MenuItem::new("Pause for 1 hour", true, None);
    let sync = MenuItem::new("Sync now", true, None);
    let compact = MenuItem::new("Compact mode", true, None);
    let folder = MenuItem::new("Open data folder", true, None);
    let quit = MenuItem::new("Quit (stops mining)", true, None);
    let menu = Menu::new();
    let sep = PredefinedMenuItem::separator();
    let sep2 = PredefinedMenuItem::separator();
    if menu.append_items(&[&open, &sep, &pause, &snooze, &sync, &compact, &folder, &sep2, &quit]).is_err() {
        return;
    }
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip(TITLE)
        .with_icon(icon(TrayKind::Idle))
        .build();
    let Ok(tray) = tray else {
        crate::dlog!("tray: could not create the icon");
        return;
    };
    TRAY.with(|t| *t.borrow_mut() = Some(tray));
    let (open_id, quit_id, pause_id, sync_id, compact_id, folder_id, snooze_id) =
        (open.id().clone(), quit.id().clone(), pause.id().clone(), sync.id().clone(), compact.id().clone(), folder.id().clone(), snooze.id().clone());
    let tx = Arc::new(Mutex::new(tx));
    let click_tx = tx.clone();
    let c = ctx.clone();
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
        if e.id == open_id {
            show_window();
            c.request_repaint();
        } else if e.id == pause_id {
            let _ = tx.lock().map(|t| t.send(Cmd::TogglePause));
        } else if e.id == snooze_id {
            let _ = tx.lock().map(|t| t.send(Cmd::Snooze(crate::rules::Snooze::Hours(1))));
        } else if e.id == sync_id {
            let _ = tx.lock().map(|t| t.send(Cmd::SyncNow));
        } else if e.id == compact_id {
            COMPACT_REQ.store(true, Ordering::Relaxed);
            show_window();
            c.request_repaint();
        } else if e.id == folder_id {
            let _ = Command::new("explorer").arg(crate::store::dir()).spawn();
        } else if e.id == quit_id {
            crate::dlog!("quit from tray");
            TRAY.with(|t| t.borrow_mut().take()); // remove the icon so no ghost is left behind
            std::process::exit(0);
        }
    })));
    let c = ctx.clone();
    TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
            match CLICK.load(Ordering::Relaxed) {
                1 => {
                    COMPACT_REQ.store(true, Ordering::Relaxed);
                    show_window();
                }
                2 => {
                    let _ = click_tx.lock().map(|t| t.send(Cmd::TogglePause));
                }
                _ => show_window(),
            }
            c.request_repaint();
        }
    }));
    let mut msg = Msg { hwnd: std::ptr::null_mut(), message: 0, w: 0, l: 0, time: 0, pt_x: 0, pt_y: 0 };
    let mut shown = Some(TrayKind::Idle);
    unsafe {
        PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, 0); // creates this thread's message queue
        TRAY_THREAD.store(GetCurrentThreadId(), Ordering::Relaxed);
    }
    apply_pending(&mut shown); // anything that arrived before the loop started
    loop {
        if unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } <= 0 {
            break;
        }
        if msg.hwnd.is_null() && msg.message == WM_APP {
            apply_pending(&mut shown);
            continue;
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
