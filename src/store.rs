//! Persistent state, kept in %APPDATA%\Veil\veil.json.

use crate::server::Server;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub socks_port: u16,
    pub http_port: u16,
    pub set_system_proxy: bool,
    pub allow_lan: bool,
    pub auto_connect: bool,
    /// Extra domains / IPs / CIDRs that should not go through the proxy, one per line.
    pub bypass: String,
    /// 0 = follow Windows, 1 = light, 2 = dark
    pub appearance: i32,
    /// Capture every app's traffic through a virtual network adapter (needs admin).
    pub tun: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            socks_port: 10808,
            http_port: 10809,
            set_system_proxy: true,
            allow_lan: false,
            auto_connect: false,
            bypass: String::new(),
            appearance: 0,
            tun: false,
        }
    }
}

impl Settings {
    pub fn bypass_entries(&self) -> Vec<String> {
        self.bypass
            .split(|c: char| c == '\n' || c == ',' || c == ';' || c.is_whitespace())
            .map(|s| s.trim().trim_start_matches("*.").trim_start_matches('.').to_string())
            .filter(|s| !s.is_empty())
            .collect()
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Store {
    pub servers: Vec<Server>,
    pub selected: usize,
    pub settings: Settings,
    /// WinINet proxy flags from before Veil switched the system proxy on, so they can be put
    /// back even after a crash or power loss.
    pub saved_proxy_flags: Option<u32>,
}

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir());
    base.join("Veil")
}

impl Store {
    fn path() -> PathBuf {
        data_dir().join("veil.json")
    }

    pub fn load() -> Store {
        let text = std::fs::read_to_string(Self::path()).ok();
        let mut s: Store = match text.as_deref().map(|t| t.trim_start_matches('\u{feff}')) {
            Some(t) => match serde_json::from_str(t) {
                Ok(s) => s,
                Err(_) => {
                    // Keep the unreadable file instead of silently overwriting it later.
                    let _ = std::fs::copy(Self::path(), data_dir().join("veil.json.unreadable"));
                    Store::default()
                }
            },
            None => Store::default(),
        };
        if s.selected >= s.servers.len() {
            s.selected = 0;
        }
        s
    }

    pub fn save(&self) {
        let dir = data_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let tmp = dir.join("veil.json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, Self::path());
            }
        }
    }

    pub fn selected_server(&self) -> Option<&Server> {
        self.servers.get(self.selected)
    }
}
