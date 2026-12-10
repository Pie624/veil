//! The `veil` terminal command. Shipped as veil.com next to Veil.exe: Windows tries .com
//! before .exe, so typing `veil` in a terminal runs this console program (which can print),
//! while double-clicking Veil.exe still opens the app.

#[path = "ipc.rs"]
mod ipc;

use std::os::windows::process::CommandExt;
use std::process::{exit, Command, Stdio};
use std::time::{Duration, Instant};

const HELP: &str = "\
Veil - VLESS + REALITY client

Usage: veil <command>

  on                 Connect (starts Veil in the tray if it isn't running)
  off                Disconnect
  toggle             Connect if off, disconnect if on
  status             Show the connection (exit code 0 = connected, 1 = not)
  servers            List your servers
  use <number|name>  Switch server (reconnects if connected)
  tun on|off         TUN mode: send every app through Veil (asks for admin once)
  log [lines]        Show Veil's recent log (default 40 lines)
  open               Open the Veil window
  icon <image file>  Use an image as Veil's icon (taskbar, tray, Veil.exe)
  icon reset         Go back to the default icon
  quit               Disconnect and close Veil
  help               Show this help

Dashes are optional: veil -on and veil --on work too.";

fn canonical(word: &str) -> Option<&'static str> {
    let w = word.trim_start_matches(['-', '/']).to_ascii_lowercase();
    Some(match w.as_str() {
        "on" | "connect" | "up" | "start" => "on",
        "off" | "disconnect" | "down" | "stop" => "off",
        "toggle" => "toggle",
        "status" | "s" | "st" => "status",
        "servers" | "list" | "ls" => "servers",
        "use" | "select" | "server" => "use",
        "open" | "show" => "show",
        "icon" => "icon",
        "tun" => "tun",
        "log" | "logs" => "log",
        "quit" | "exit" => "quit",
        "help" | "h" | "?" => "help",
        "version" | "v" => "version",
        _ => return None,
    })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(first) = args.first() else {
        println!("{HELP}");
        return;
    };
    let Some(cmd) = canonical(first) else {
        eprintln!("Unknown command '{first}'. Run 'veil help' to see the commands.");
        exit(2);
    };
    let rest = args[1..].join(" ");
    match cmd {
        "help" => println!("{HELP}"),
        "version" => println!("veil {}", env!("CARGO_PKG_VERSION")),
        "use" if rest.trim().is_empty() => {
            eprintln!("Which server? Run 'veil servers', then for example 'veil use 2'.");
            exit(2);
        }
        "icon" => {
            let arg = rest.trim().trim_matches('"');
            if arg.is_empty() {
                eprintln!("Usage: veil icon <image file>   or   veil icon reset");
                exit(2);
            }
            let target = if arg.eq_ignore_ascii_case("reset") || arg.eq_ignore_ascii_case("default") {
                "reset".to_string()
            } else {
                // Veil runs in a different folder, so send it a full path.
                match std::fs::canonicalize(arg) {
                    Ok(p) => p.to_string_lossy().trim_start_matches(r"\\?\").to_string(),
                    Err(_) => {
                        eprintln!("Can't find '{arg}'.");
                        exit(2);
                    }
                }
            };
            exit(run("icon", &format!("icon {target}")));
        }
        _ => {
            let line = if rest.is_empty() { cmd.to_string() } else { format!("{cmd} {rest}") };
            exit(run(cmd, &line));
        }
    }
}

fn run(cmd: &str, line: &str) -> i32 {
    match ipc::request(line) {
        Ok((code, text)) => finish(code, &text),
        Err(ipc::Error::Failed(e)) => {
            eprintln!("Couldn't talk to Veil: {e}");
            1
        }
        Err(ipc::Error::NotRunning) => match cmd {
            "status" | "log" => finish(1, "Veil isn't running."),
            "off" | "quit" => finish(0, "Veil isn't running."),
            "show" => match launch(false) {
                Ok(()) => 0,
                Err(e) => finish(1, &e),
            },
            _ => {
                // on, toggle, servers, use: start Veil quietly in the tray, then ask again.
                if let Err(e) = launch(true) {
                    return finish(1, &e);
                }
                let start = Instant::now();
                let mut hinted = false;
                loop {
                    std::thread::sleep(Duration::from_millis(150));
                    match ipc::request(line) {
                        Ok((code, text)) => return finish(code, &text),
                        // TUN mode restarts Veil as administrator, which waits on a UAC prompt.
                        Err(ipc::Error::NotRunning) if start.elapsed() < Duration::from_secs(90) => {
                            if !hinted && start.elapsed() > Duration::from_secs(3) {
                                println!("Waiting for Veil... (if Windows asks for administrator permission, choose Yes)");
                                hinted = true;
                            }
                        }
                        Err(ipc::Error::NotRunning) => return finish(1, "Veil didn't start."),
                        Err(ipc::Error::Failed(e)) => return finish(1, &format!("Couldn't talk to Veil: {e}")),
                    }
                }
            }
        },
    }
}

fn finish(code: i32, text: &str) -> i32 {
    if !text.is_empty() {
        println!("{text}");
    }
    code
}

/// Our stdin/stdout/stderr may be pipes owned by whoever ran `veil` (e.g. `$x = veil on` in
/// PowerShell). If Veil inherited them, that caller would wait until Veil exits, so make
/// them non-inheritable before starting it.
fn keep_handles_private() {
    use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        unsafe {
            let h = GetStdHandle(which);
            if !h.is_null() && h != INVALID_HANDLE_VALUE {
                SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

fn launch(tray: bool) -> Result<(), String> {
    keep_handles_private();
    let exe = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .with_file_name("Veil.exe");
    if !exe.is_file() {
        return Err(format!("Can't find {}", exe.display()));
    }
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    let spawn = |flags: u32| {
        let mut c = Command::new(&exe);
        if tray {
            c.arg("--tray");
        }
        c.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(flags)
            .spawn()
    };
    // Break away from the terminal's job (if any) so closing the terminal can't take Veil down.
    spawn(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB)
        .or_else(|_| spawn(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP))
        .map(|_| ())
        .map_err(|e| format!("Couldn't start Veil: {e}"))
}
