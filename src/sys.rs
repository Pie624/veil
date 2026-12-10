//! Small Windows helpers: system proxy (WinINet), job object, single instance,
//! launch-at-login, clipboard and a session-end hook.

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Networking::WinInet::*;
use windows_sys::Win32::System::JobObjects::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// ---------------------------------------------------------------------------
// System proxy
// ---------------------------------------------------------------------------

pub mod proxy {
    use super::*;

    /// Flags Windows ships with: direct + "automatically detect settings".
    pub const DEFAULT_FLAGS: u32 = PROXY_TYPE_DIRECT | PROXY_TYPE_AUTO_DETECT;

    static ACTIVE: AtomicBool = AtomicBool::new(false);
    static SAVED: AtomicU32 = AtomicU32::new(DEFAULT_FLAGS);

    pub struct Current {
        pub flags: u32,
        pub server: String,
    }

    pub fn query() -> Option<Current> {
        unsafe {
            let mut opts: [INTERNET_PER_CONN_OPTIONW; 2] = Default::default();
            opts[0].dwOption = INTERNET_PER_CONN_FLAGS;
            opts[1].dwOption = INTERNET_PER_CONN_PROXY_SERVER;
            let mut list = INTERNET_PER_CONN_OPTION_LISTW {
                dwSize: std::mem::size_of::<INTERNET_PER_CONN_OPTION_LISTW>() as u32,
                pszConnection: null_mut(),
                dwOptionCount: 2,
                dwOptionError: 0,
                pOptions: opts.as_mut_ptr(),
            };
            let mut len = list.dwSize;
            if InternetQueryOptionW(
                null(),
                INTERNET_OPTION_PER_CONNECTION_OPTION,
                &mut list as *mut _ as *mut c_void,
                &mut len,
            ) == 0
            {
                return None;
            }
            let flags = opts[0].Value.dwValue;
            let p = opts[1].Value.pszValue;
            let server = if p.is_null() {
                String::new()
            } else {
                let mut n = 0;
                while *p.add(n) != 0 {
                    n += 1;
                }
                let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
                GlobalFree(p as _);
                s
            };
            Some(Current { flags, server })
        }
    }

    fn apply(flags: u32, server: Option<&str>, bypass: Option<&str>) -> bool {
        unsafe {
            let server_w = server.map(wide);
            let bypass_w = bypass.map(wide);
            let mut opts: Vec<INTERNET_PER_CONN_OPTIONW> = Vec::new();
            let mut o = INTERNET_PER_CONN_OPTIONW::default();
            o.dwOption = INTERNET_PER_CONN_FLAGS;
            o.Value.dwValue = flags;
            opts.push(o);
            if let Some(s) = &server_w {
                let mut o = INTERNET_PER_CONN_OPTIONW::default();
                o.dwOption = INTERNET_PER_CONN_PROXY_SERVER;
                o.Value.pszValue = s.as_ptr() as *mut u16;
                opts.push(o);
            }
            if let Some(b) = &bypass_w {
                let mut o = INTERNET_PER_CONN_OPTIONW::default();
                o.dwOption = INTERNET_PER_CONN_PROXY_BYPASS;
                o.Value.pszValue = b.as_ptr() as *mut u16;
                opts.push(o);
            }
            let list = INTERNET_PER_CONN_OPTION_LISTW {
                dwSize: std::mem::size_of::<INTERNET_PER_CONN_OPTION_LISTW>() as u32,
                pszConnection: null_mut(),
                dwOptionCount: opts.len() as u32,
                dwOptionError: 0,
                pOptions: opts.as_mut_ptr(),
            };
            let ok = InternetSetOptionW(
                null(),
                INTERNET_OPTION_PER_CONNECTION_OPTION,
                &list as *const _ as *const c_void,
                list.dwSize,
            ) != 0;
            InternetSetOptionW(null(), INTERNET_OPTION_SETTINGS_CHANGED, null(), 0);
            InternetSetOptionW(null(), INTERNET_OPTION_REFRESH, null(), 0);
            ok
        }
    }

    pub fn bypass_list(extra: &[String]) -> String {
        let mut items: Vec<String> = vec![
            "localhost".into(),
            "127.*".into(),
            "10.*".into(),
            "192.168.*".into(),
            "169.254.*".into(),
            "*.local".into(),
        ];
        for n in 16..=31 {
            items.push(format!("172.{n}.*"));
        }
        for e in extra {
            if e.parse::<std::net::IpAddr>().is_ok() {
                items.push(e.clone());
            } else if !e.contains('/') && !e.contains(':') {
                items.push(e.clone());
                items.push(format!("*.{e}"));
            }
        }
        items.push("<local>".into());
        items.join(";")
    }

    /// Points Windows at our local HTTP proxy. Returns the flags that were in place
    /// beforehand (the caller persists them for crash recovery).
    pub fn enable(http_port: u16, bypass: &str) -> u32 {
        if !ACTIVE.load(Ordering::SeqCst) {
            let prev = query().map(|c| c.flags).unwrap_or(DEFAULT_FLAGS);
            SAVED.store(prev, Ordering::SeqCst);
        }
        apply(
            PROXY_TYPE_DIRECT | PROXY_TYPE_PROXY,
            Some(&format!("127.0.0.1:{http_port}")),
            Some(bypass),
        );
        ACTIVE.store(true, Ordering::SeqCst);
        SAVED.load(Ordering::SeqCst)
    }

    pub fn is_active() -> bool {
        ACTIVE.load(Ordering::SeqCst)
    }

    /// Restores the user's previous flags (minus the proxy bit). Safe to call any time.
    pub fn disable() {
        if ACTIVE.swap(false, Ordering::SeqCst) {
            restore(SAVED.load(Ordering::SeqCst));
        }
    }

    pub fn restore(flags: u32) {
        apply((flags & !PROXY_TYPE_PROXY) | PROXY_TYPE_DIRECT, None, None);
    }

    /// True if the system proxy is currently switched on and pointing at `127.0.0.1:port`
    /// (i.e. left behind by an earlier Veil session that didn't shut down cleanly).
    pub fn points_at(port: u16) -> bool {
        match query() {
            Some(c) => {
                c.flags & PROXY_TYPE_PROXY != 0
                    && c.server.trim().eq_ignore_ascii_case(&format!("127.0.0.1:{port}"))
            }
            None => false,
        }
    }
}

// ---------------------------------------------------------------------------
// Job object: Xray dies with us, even if Veil crashes or is killed.
// ---------------------------------------------------------------------------

pub struct Job(HANDLE);

impl Job {
    pub fn new() -> Option<Job> {
        unsafe {
            let h = CreateJobObjectW(null(), null());
            if h.is_null() {
                return None;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                h,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            Some(Job(h))
        }
    }

    pub fn assign(&self, process: HANDLE) -> bool {
        unsafe { AssignProcessToJobObject(self.0, process) != 0 }
    }
}

/// Duplicates a process handle so another thread can wait on it independently.
pub fn dup_handle(h: HANDLE) -> Option<usize> {
    unsafe {
        let mut out: HANDLE = null_mut();
        let me = GetCurrentProcess();
        if DuplicateHandle(me, h, me, &mut out, 0, 0, DUPLICATE_SAME_ACCESS) == 0 {
            return None;
        }
        Some(out as usize)
    }
}

/// Returns true once the process has exited (or the wait failed).
pub fn wait_process(h: usize, timeout_ms: u32) -> bool {
    unsafe { WaitForSingleObject(h as HANDLE, timeout_ms) != WAIT_TIMEOUT }
}

pub fn close_handle(h: usize) {
    unsafe {
        CloseHandle(h as HANDLE);
    }
}

// ---------------------------------------------------------------------------
// Single instance
// ---------------------------------------------------------------------------

const MUTEX_NAME: &str = "Local\\Veil.SingleInstance.v1";
pub const SHOW_EVENT: &str = "Local\\Veil.ShowWindow.v1";
pub const QUIT_EVENT: &str = "Local\\Veil.Quit.v1";

/// Returns false if another Veil is already running; in that case it is sent `signal`
/// (SHOW_EVENT or QUIT_EVENT).
pub fn claim_single_instance(signal: &str) -> bool {
    unsafe {
        let name = wide(MUTEX_NAME);
        let h = CreateMutexW(object_security() as _, 0, name.as_ptr());
        let err = GetLastError();
        // Access denied also means it exists (owned by an administrator Veil).
        if (!h.is_null() && err == ERROR_ALREADY_EXISTS) || (h.is_null() && err == ERROR_ACCESS_DENIED) {
            let ev = OpenEventW(EVENT_MODIFY_STATE, 0, wide(signal).as_ptr());
            if !ev.is_null() {
                SetEvent(ev);
                CloseHandle(ev);
            }
            return false;
        }
        // The mutex handle is intentionally leaked: it lives as long as the process.
        true
    }
}

/// Calls `f` (on a background thread) whenever another launch sends us `event`.
pub fn on_signal(event: &str, f: impl Fn() + Send + 'static) {
    let ev = unsafe { CreateEventW(object_security() as _, 0, 0, wide(event).as_ptr()) } as usize;
    if ev == 0 {
        return;
    }
    std::thread::spawn(move || loop {
        unsafe {
            if WaitForSingleObject(ev as HANDLE, INFINITE) != WAIT_OBJECT_0 {
                return;
            }
        }
        f();
    });
}

// ---------------------------------------------------------------------------
// Administrator rights (TUN mode)
// ---------------------------------------------------------------------------

use windows_sys::Win32::Security::*;

fn with_token<T>(f: impl FnOnce(HANDLE) -> Option<T>) -> Option<T> {
    unsafe {
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let r = f(token);
        CloseHandle(token);
        r
    }
}

pub fn is_elevated() -> bool {
    with_token(|t| unsafe {
        let mut e = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut len = 0u32;
        let ok = GetTokenInformation(
            t,
            TokenElevation,
            &mut e as *mut _ as *mut c_void,
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        ) != 0;
        Some(ok && e.TokenIsElevated != 0)
    })
    .unwrap_or(false)
}

/// The current user's SID as a string, e.g. "S-1-5-21-...".
pub fn user_sid() -> Option<String> {
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    with_token(|t| unsafe {
        let mut len = 0u32;
        GetTokenInformation(t, TokenUser, null_mut(), 0, &mut len);
        let mut buf = vec![0u8; len as usize];
        if GetTokenInformation(t, TokenUser, buf.as_mut_ptr() as *mut c_void, len, &mut len) == 0 {
            return None;
        }
        let tu = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut s: *mut u16 = null_mut();
        if ConvertSidToStringSidW(tu.User.Sid, &mut s) == 0 {
            return None;
        }
        let mut n = 0;
        while *s.add(n) != 0 {
            n += 1;
        }
        let out = String::from_utf16_lossy(std::slice::from_raw_parts(s, n));
        LocalFree(s as _);
        Some(out)
    })
}

/// Security for Veil's named objects (mutex, events, control pipe): only this user, admins
/// and SYSTEM, labelled medium integrity so that a normal (non-admin) launch of Veil or the
/// `veil` command can still reach a Veil that runs as administrator for TUN mode.
/// Returns a pointer to a SECURITY_ATTRIBUTES (0 = use Windows' defaults).
pub fn object_security() -> usize {
    use std::sync::OnceLock;
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    static SA: OnceLock<usize> = OnceLock::new();
    *SA.get_or_init(|| unsafe {
        let Some(sid) = user_sid() else { return 0 };
        let sddl = wide(&format!("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;{sid})S:(ML;;NW;;;ME)"));
        let mut sd: PSECURITY_DESCRIPTOR = null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            null_mut(),
        ) == 0
        {
            return 0;
        }
        let sa = Box::new(SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        });
        Box::into_raw(sa) as usize // lives for the whole process
    })
}

pub enum Elevate {
    Started,
    Cancelled,
    Failed(String),
}

/// Starts Veil.exe again with administrator rights (Windows shows its UAC prompt).
pub fn relaunch_elevated(args: &str, owner: isize) -> Elevate {
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW};
    let Ok(exe) = std::env::current_exe() else {
        return Elevate::Failed("can't find Veil.exe".into());
    };
    unsafe {
        let file = wide(&exe.to_string_lossy());
        let verb = wide("runas");
        let params = wide(args);
        let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOASYNC;
        info.hwnd = owner as _;
        info.lpVerb = verb.as_ptr();
        info.lpFile = file.as_ptr();
        info.lpParameters = params.as_ptr();
        info.nShow = SW_SHOWNORMAL;
        if ShellExecuteExW(&mut info) != 0 {
            Elevate::Started
        } else if GetLastError() == ERROR_CANCELLED {
            Elevate::Cancelled
        } else {
            Elevate::Failed(std::io::Error::last_os_error().to_string())
        }
    }
}

/// Waits (up to `timeout_ms`) for another process to exit.
pub fn wait_for_pid(pid: u32, timeout_ms: u32) {
    unsafe {
        let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if !h.is_null() {
            WaitForSingleObject(h, timeout_ms);
            CloseHandle(h);
        }
    }
}

/// Asks a console process started with CREATE_NEW_PROCESS_GROUP (Xray) to shut down
/// cleanly, like pressing Ctrl+Break, so it can remove its routes and TUN adapter.
pub fn console_break(pid: u32) -> bool {
    use windows_sys::Win32::System::Console::*;
    unsafe {
        FreeConsole();
        if AttachConsole(pid) == 0 {
            return false;
        }
        let ok = GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, pid) != 0;
        FreeConsole();
        ok
    }
}

// ---------------------------------------------------------------------------
// Session end: put the proxy back before Windows logs off / shuts down.
// ---------------------------------------------------------------------------

static mut SESSION_END_CB: Option<fn()> = None;

unsafe extern "system" fn session_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_QUERYENDSESSION => return 1,
        WM_ENDSESSION => {
            if wp != 0 {
                #[allow(static_mut_refs)]
                if let Some(cb) = SESSION_END_CB {
                    cb();
                }
            }
            return 0;
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

pub fn install_session_end_hook(cb: fn()) {
    unsafe {
        SESSION_END_CB = Some(cb);
        let class = wide("VeilSessionWatcher");
        let hinst = GetModuleHandleW(null());
        let wc = WNDCLASSW {
            lpfnWndProc: Some(session_wndproc),
            hInstance: hinst,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassW(&wc);
        // A hidden top-level window (message-only windows don't get session broadcasts).
        CreateWindowExW(
            0,
            class.as_ptr(),
            null(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        );
    }
}

// ---------------------------------------------------------------------------
// Window placement helper (used before the window exists)
// ---------------------------------------------------------------------------

/// Returns (x, y) in physical pixels to center a window of the given logical size
/// in the primary monitor's work area.
pub fn centered_position(w_logical: f64, h_logical: f64) -> Option<(i32, i32)> {
    unsafe {
        let mut rc: RECT = std::mem::zeroed();
        if SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut rc as *mut _ as *mut c_void, 0) == 0 {
            return None;
        }
        let dpi = windows_sys::Win32::UI::HiDpi::GetDpiForSystem();
        let scale = if dpi == 0 { 1.0 } else { dpi as f64 / 96.0 };
        let (w, h) = ((w_logical * scale) as i32, (h_logical * scale) as i32);
        let x = rc.left + ((rc.right - rc.left) - w) / 2;
        let y = rc.top + ((rc.bottom - rc.top) - h) / 2;
        Some((x.max(rc.left), y.max(rc.top)))
    }
}

/// Size the shell wants for tray icons at the current DPI (16 at 100%, 20 at 125%...).
pub fn small_icon_size() -> u32 {
    unsafe {
        let dpi = windows_sys::Win32::UI::HiDpi::GetDpiForSystem();
        let v = windows_sys::Win32::UI::HiDpi::GetSystemMetricsForDpi(SM_CXSMICON, dpi);
        if v > 0 {
            v as u32
        } else {
            16
        }
    }
}

// ---------------------------------------------------------------------------
// Launch at login
// ---------------------------------------------------------------------------

pub mod autostart {
    use winreg::enums::*;
    use winreg::RegKey;

    use std::os::windows::process::CommandExt;

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const NAME: &str = "Veil";
    const TASK: &str = "Veil";
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fn command() -> Option<String> {
        let exe = std::env::current_exe().ok()?;
        Some(format!("\"{}\" --tray", exe.display()))
    }

    fn run_key_enabled() -> bool {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        hkcu.open_subkey(RUN)
            .and_then(|k| k.get_value::<String, _>(NAME))
            .map(|v| Some(v) == command())
            .unwrap_or(false)
    }

    fn set_run_key(enable: bool) -> std::io::Result<()> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (key, _) = hkcu.create_subkey(RUN)?;
        if enable {
            key.set_value(NAME, &command().unwrap_or_default())
        } else {
            match key.delete_value(NAME) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            }
        }
    }

    fn schtasks(args: &[&str]) -> bool {
        std::process::Command::new("schtasks.exe")
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    fn task_exists() -> bool {
        schtasks(&["/Query", "/TN", TASK])
    }

    fn xml_escape(s: &str) -> String {
        s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
    }

    /// A logon task that starts Veil with administrator rights without a UAC prompt
    /// (needed for TUN mode). Must be called from an elevated Veil.
    fn create_task() -> std::io::Result<()> {
        let exe = std::env::current_exe()?;
        let sid = super::user_sid().ok_or_else(|| std::io::Error::other("no user SID"))?;
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Starts Veil at sign-in with administrator rights (TUN mode).</Description></RegistrationInfo>
  <Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{sid}</UserId></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>{sid}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings><StopOnIdleEnd>false</StopOnIdleEnd><RestartOnIdle>false</RestartOnIdle></IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author"><Exec><Command>{exe}</Command><Arguments>--tray</Arguments></Exec></Actions>
</Task>
"#,
            exe = xml_escape(&exe.to_string_lossy()),
        );
        let path = crate::store::data_dir().join("autostart-task.xml");
        let _ = std::fs::create_dir_all(crate::store::data_dir());
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend(xml.encode_utf16().flat_map(|c| c.to_le_bytes()));
        std::fs::write(&path, bytes)?;
        let ok = schtasks(&["/Create", "/TN", TASK, "/XML", &path.to_string_lossy(), "/F"]);
        let _ = std::fs::remove_file(&path);
        if ok {
            Ok(())
        } else {
            Err(std::io::Error::other("Task Scheduler refused the startup task"))
        }
    }

    /// `check_task` also asks Task Scheduler (slower: it runs schtasks.exe).
    pub fn is_enabled(check_task: bool) -> bool {
        run_key_enabled() || (check_task && task_exists())
    }

    /// `elevated_task`: start with administrator rights through Task Scheduler (TUN mode)
    /// instead of the normal Run key.
    pub fn set(enable: bool, elevated_task: bool) -> std::io::Result<()> {
        if !enable {
            if task_exists() {
                schtasks(&["/Delete", "/TN", TASK, "/F"]);
            }
            return set_run_key(false);
        }
        if elevated_task {
            create_task()?;
            set_run_key(false)
        } else {
            set_run_key(true)?;
            if task_exists() {
                schtasks(&["/Delete", "/TN", TASK, "/F"]);
            }
            Ok(())
        }
    }
}

// ---------------------------------------------------------------------------
// Terminal command: put Veil's folder on the user PATH
// ---------------------------------------------------------------------------

pub mod path_env {
    use std::borrow::Cow;
    use winreg::enums::*;
    use winreg::{RegKey, RegValue};

    fn exe_dir() -> Option<String> {
        let exe = std::env::current_exe().ok()?;
        Some(exe.parent()?.to_string_lossy().into_owned())
    }

    fn norm(s: &str) -> String {
        s.trim().trim_matches('"').trim_end_matches('\\').to_ascii_lowercase()
    }

    fn read(key: &RegKey) -> std::io::Result<(String, RegType)> {
        match key.get_raw_value("Path") {
            Ok(v) => {
                let units: Vec<u16> =
                    v.bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
                let s = String::from_utf16_lossy(&units);
                Ok((s.trim_end_matches('\0').to_string(), v.vtype))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((String::new(), REG_EXPAND_SZ)),
            Err(e) => Err(e),
        }
    }

    pub fn contains_exe_dir() -> bool {
        let Some(dir) = exe_dir() else { return false };
        let Ok(key) = RegKey::predef(HKEY_CURRENT_USER).open_subkey("Environment") else {
            return false;
        };
        read(&key)
            .map(|(p, _)| p.split(';').any(|e| norm(e) == norm(&dir)))
            .unwrap_or(false)
    }

    /// The new PATH string, or None if nothing needs to change. Only `dir` is added or
    /// removed; every other entry is kept exactly as it was.
    pub fn edit(current: &str, dir: &str, enable: bool) -> Option<String> {
        let present = current.split(';').any(|e| norm(e) == norm(dir));
        if enable == present {
            return None;
        }
        Some(if enable {
            if current.is_empty() {
                dir.to_string()
            } else if current.ends_with(';') {
                format!("{current}{dir}")
            } else {
                format!("{current};{dir}")
            }
        } else {
            current.split(';').filter(|e| norm(e) != norm(dir)).collect::<Vec<_>>().join(";")
        })
    }

    /// Applies `edit` to the "Path" value of `key`, keeping its registry type. Returns
    /// whether anything changed.
    pub fn apply(key: &RegKey, dir: &str, enable: bool) -> std::io::Result<bool> {
        let (current, vtype) = read(key)?;
        let Some(updated) = edit(&current, dir, enable) else {
            return Ok(false);
        };
        let vtype = if matches!(vtype, REG_SZ | REG_EXPAND_SZ) { vtype } else { REG_EXPAND_SZ };
        let bytes: Vec<u8> =
            updated.encode_utf16().chain(Some(0)).flat_map(|c| c.to_le_bytes()).collect();
        key.set_raw_value("Path", &RegValue { bytes: Cow::Owned(bytes), vtype })?;
        Ok(true)
    }

    /// Adds or removes Veil's folder in the user PATH (backing up the original first).
    pub fn set(enable: bool) -> Result<(), String> {
        let dir = exe_dir().ok_or("Can't find Veil's folder.")?;
        let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
            .create_subkey("Environment")
            .map_err(|e| e.to_string())?;
        let backup = crate::store::data_dir().join("path-backup.txt");
        if !backup.exists() {
            if let Ok((current, _)) = read(&key) {
                let _ = std::fs::create_dir_all(crate::store::data_dir());
                let _ = std::fs::write(&backup, current);
            }
        }
        if apply(&key, &dir, enable).map_err(|e| e.to_string())? {
            super::broadcast_environment_change();
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn edit_only_touches_our_dir() {
            let d = r"C:\Apps\Veil";
            assert_eq!(edit(r"C:\A;%USERPROFILE%\B", d, true).unwrap(), r"C:\A;%USERPROFILE%\B;C:\Apps\Veil");
            assert_eq!(edit(r"C:\A;", d, true).unwrap(), r"C:\A;C:\Apps\Veil");
            assert_eq!(edit("", d, true).unwrap(), d);
            assert_eq!(edit(r"C:\A;c:\apps\veil\;C:\B", d, true), None);
            assert_eq!(edit(r"C:\A;c:\apps\veil\;C:\B", d, false).unwrap(), r"C:\A;C:\B");
            assert_eq!(edit(r"C:\A;C:\B", d, false), None);
        }

        /// Round trip through a scratch registry key (never the real PATH).
        #[test]
        fn registry_round_trip_keeps_type_and_text() {
            let name = format!(r"Software\VeilTest-{}", std::process::id());
            let hkcu = RegKey::predef(HKEY_CURRENT_USER);
            let (key, _) = hkcu.create_subkey(&name).unwrap();
            let original = r"C:\A;%USERPROFILE%\B;C:\Ünïcode";
            let bytes: Vec<u8> =
                original.encode_utf16().chain(Some(0)).flat_map(|c| c.to_le_bytes()).collect();
            key.set_raw_value("Path", &RegValue { bytes: Cow::Owned(bytes), vtype: REG_EXPAND_SZ })
                .unwrap();
            let dir = r"C:\Apps\Veil";
            assert!(apply(&key, dir, true).unwrap());
            assert!(!apply(&key, dir, true).unwrap());
            let (added, t) = read(&key).unwrap();
            assert_eq!(added, format!("{original};{dir}"));
            assert!(matches!(t, REG_EXPAND_SZ));
            assert!(apply(&key, dir, false).unwrap());
            let (back, t) = read(&key).unwrap();
            assert_eq!(back, original);
            assert!(matches!(t, REG_EXPAND_SZ));
            hkcu.delete_subkey_all(&name).unwrap();
        }
    }
}

/// Tells Explorer (and so new terminals) that environment variables changed.
pub fn broadcast_environment_change() {
    std::thread::spawn(|| unsafe {
        let s = wide("Environment");
        let mut result = 0usize;
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            s.as_ptr() as LPARAM,
            SMTO_ABORTIFHUNG,
            3000,
            &mut result,
        );
    });
}

pub fn cli_installed() -> bool {
    std::env::current_exe()
        .map(|e| e.with_file_name("veil.com").is_file())
        .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// Clipboard
// ---------------------------------------------------------------------------

pub fn clipboard_get() -> Option<String> {
    arboard::Clipboard::new().ok()?.get_text().ok()
}

pub fn clipboard_set(text: &str) -> bool {
    arboard::Clipboard::new()
        .and_then(|mut c| c.set_text(text.to_string()))
        .is_ok()
}

pub fn open_folder(path: &std::path::Path) {
    let _ = std::process::Command::new("explorer.exe").arg(path).spawn();
}
