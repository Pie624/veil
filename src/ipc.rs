//! Tiny request/response channel between the `veil` terminal command and the running app,
//! over a per-user named pipe. Request: one line ("on", "use 2", ...). Reply: "<exit code>\n<text>".
//! Shared by both binaries.

#![allow(dead_code)]

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::time::{Duration, Instant};

pub fn pipe_name() -> String {
    let user: String = std::env::var("USERNAME")
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_' || *c == '.')
        .collect();
    format!(r"\\.\pipe\Veil.{user}.control")
}

pub enum Error {
    NotRunning,
    Failed(String),
}

/// Sends one command to the running Veil and returns (exit code, message).
pub fn request(line: &str) -> Result<(i32, String), Error> {
    let name = pipe_name();
    let start = Instant::now();
    let mut pipe: File = loop {
        match OpenOptions::new().read(true).write(true).open(&name) {
            Ok(f) => break f,
            // All instances busy: the server makes a new one right after each connect.
            Err(e) if e.raw_os_error() == Some(231) && start.elapsed() < Duration::from_secs(3) => {
                std::thread::sleep(Duration::from_millis(40));
            }
            Err(e) if e.raw_os_error() == Some(2) => return Err(Error::NotRunning),
            Err(e) => return Err(Error::Failed(e.to_string())),
        }
    };
    pipe.write_all(format!("{}\n", line.trim()).as_bytes())
        .map_err(|e| Error::Failed(e.to_string()))?;
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match pipe.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&chunk[..n]),
            // 109 broken pipe / 233 not connected: the server hung up after answering.
            Err(e) if matches!(e.raw_os_error(), Some(109) | Some(233)) => break,
            Err(e) => return Err(Error::Failed(e.to_string())),
        }
    }
    let reply = String::from_utf8_lossy(&raw).into_owned();
    if reply.is_empty() {
        return Err(Error::Failed("Veil closed the connection without answering.".into()));
    }
    let (code, text) = reply.split_once('\n').unwrap_or((reply.as_str(), ""));
    Ok((code.trim().parse().unwrap_or(1), text.trim_end().to_string()))
}

pub fn reply(code: i32, text: impl AsRef<str>) -> String {
    format!("{code}\n{}", text.as_ref())
}

/// Serves requests on a background thread; `handler` may block until it has an answer.
/// `security` is a SECURITY_ATTRIBUTES pointer (0 = defaults) so a non-admin `veil` command
/// can reach an administrator Veil.
#[cfg(windows)]
pub fn serve(security: usize, handler: impl Fn(String) -> String + Send + Sync + 'static) {
    use std::os::windows::io::FromRawHandle;
    use std::sync::Arc;
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::Storage::FileSystem::*;
    use windows_sys::Win32::System::Pipes::*;

    let handler = Arc::new(handler);
    std::thread::spawn(move || {
        let name: Vec<u16> = pipe_name().encode_utf16().chain(Some(0)).collect();
        let mut first = true;
        let mut failures = 0;
        loop {
            let h = unsafe {
                CreateNamedPipeW(
                    name.as_ptr(),
                    PIPE_ACCESS_DUPLEX | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 },
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    PIPE_UNLIMITED_INSTANCES,
                    4096,
                    4096,
                    0,
                    security as _,
                )
            };
            if h == INVALID_HANDLE_VALUE {
                // Someone else owns the name (or something is badly wrong): give up quietly.
                return;
            }
            first = false;
            let connected = unsafe {
                ConnectNamedPipe(h, std::ptr::null_mut()) != 0 || GetLastError() == ERROR_PIPE_CONNECTED
            };
            if !connected {
                unsafe { CloseHandle(h) };
                failures += 1;
                if failures > 50 {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            failures = 0;
            let handler = handler.clone();
            let raw = h as usize;
            std::thread::spawn(move || {
                let mut pipe = unsafe { File::from_raw_handle(raw as _) };
                let mut buf = Vec::new();
                let mut chunk = [0u8; 512];
                while !buf.contains(&b'\n') && buf.len() < 4096 {
                    match pipe.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let line = String::from_utf8_lossy(&buf).lines().next().unwrap_or("").trim().to_string();
                let answer = handler(line);
                let _ = pipe.write_all(answer.as_bytes());
                // Wait until the client has read everything, then just close our end: the
                // client sees a clean end-of-file instead of "not connected".
                unsafe {
                    FlushFileBuffers(raw as _);
                }
                drop(pipe);
            });
        }
    });
}
