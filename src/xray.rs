//! Xray-core: config generation, process lifecycle, stats and latency probes.

use crate::server::Server;
use crate::store::Settings;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
const PRIVATE_CIDRS: &[&str] = &[
    "127.0.0.0/8",
    "10.0.0.0/8",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "169.254.0.0/16",
    "100.64.0.0/10",
    "::1/128",
    "fc00::/7",
    "fe80::/10",
];

pub type LogBuffer = Arc<Mutex<VecDeque<String>>>;

pub fn find_xray() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    [dir.join("core").join("xray.exe"), dir.join("xray.exe")]
        .into_iter()
        .find(|p| p.is_file())
}

pub fn xray_version(path: &Path) -> Option<String> {
    let out = Command::new(path)
        .arg("version")
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let first = text.lines().next()?;
    // "Xray 26.11.9 (Xray, Penetrates Everything.) ..."
    first.split_whitespace().nth(1).map(|v| v.to_string())
}

pub fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .unwrap_or(10813)
}

// ---------------------------------------------------------------------------
// Config
// ---------------------------------------------------------------------------

fn outbound(s: &Server) -> Value {
    let mut user = json!({
        "id": s.uuid,
        "encryption": if s.encryption.is_empty() { "none" } else { s.encryption.as_str() },
    });
    if !s.flow.is_empty() {
        user["flow"] = json!(s.flow);
    }
    let network = match s.network.as_str() {
        "" | "tcp" | "raw" => "raw",
        other => other,
    };
    let mut stream = json!({ "network": network });
    let fp = if s.fingerprint.is_empty() { "chrome" } else { s.fingerprint.as_str() };
    match s.security.as_str() {
        "reality" => {
            let mut r = json!({
                "serverName": s.sni,
                "fingerprint": fp,
                "publicKey": s.public_key,
                "shortId": s.short_id,
                "spiderX": s.spider_x,
            });
            if !s.mldsa65_verify.is_empty() {
                r["mldsa65Verify"] = json!(s.mldsa65_verify);
            }
            stream["security"] = json!("reality");
            stream["realitySettings"] = r;
        }
        "tls" => {
            let mut t = json!({
                "serverName": if s.sni.is_empty() { &s.address } else { &s.sni },
                "fingerprint": fp,
            });
            if !s.alpn.is_empty() {
                t["alpn"] = json!(s.alpn.split(',').map(str::trim).collect::<Vec<_>>());
            }
            if s.allow_insecure {
                t["allowInsecure"] = json!(true);
            }
            stream["security"] = json!("tls");
            stream["tlsSettings"] = t;
        }
        _ => {}
    }
    match network {
        "xhttp" => {
            stream["xhttpSettings"] = json!({
                "path": if s.path.is_empty() { "/" } else { s.path.as_str() },
                "host": s.host,
                "mode": if s.mode.is_empty() { "auto" } else { s.mode.as_str() },
            });
        }
        "grpc" => {
            stream["grpcSettings"] = json!({
                "serviceName": s.service_name,
                "multiMode": s.mode == "multi",
            });
        }
        "ws" => {
            stream["wsSettings"] = json!({ "path": s.path, "host": s.host });
        }
        "httpupgrade" => {
            stream["httpupgradeSettings"] = json!({ "path": s.path, "host": s.host });
        }
        _ => {}
    }
    json!({
        "tag": "proxy",
        "protocol": "vless",
        "settings": { "vnext": [{ "address": s.address, "port": s.port, "users": [user] }] },
        "streamSettings": stream,
    })
}

/// The TUN inbound: a "Veil" network adapter that takes all IPv4 traffic. Xray adds the
/// routes, keeps its own connections on the real adapter, and uses Windows Filtering
/// Platform filters so DNS can't leak around the tunnel and IPv6 (not routed) is blocked
/// rather than bypassing it. The filters vanish when Xray exits, even if it crashes.
fn tun_inbound(sniff: &Value) -> Value {
    json!({
        "tag": "tun",
        "protocol": "tun",
        "settings": {
            "name": "Veil",
            "desc": "Veil",
            "mtu": 1500,
            "gateway": ["172.19.0.1/30"],
            "dns": ["1.1.1.1", "8.8.8.8"],
            "autoSystemRoutingTable": ["0.0.0.0/0"],
            "autoOutboundsInterface": "auto",
            "autoSystemWfpBlockLeak": ["dns", "misconfigtun"]
        },
        "sniffing": sniff,
    })
}

pub fn build_config(server: &Server, settings: &Settings, metrics_port: u16, tun: bool) -> Value {
    let listen = if settings.allow_lan { "0.0.0.0" } else { "127.0.0.1" };
    let sniff = json!({ "enabled": true, "destOverride": ["http", "tls", "quic"], "routeOnly": true });

    let mut domains: Vec<String> = vec!["full:localhost".into(), "domain:local".into()];
    let mut ips: Vec<String> = PRIVATE_CIDRS.iter().map(|s| s.to_string()).collect();
    for e in settings.bypass_entries() {
        let is_ip = e.parse::<std::net::IpAddr>().is_ok()
            || e.split_once('/').is_some_and(|(a, b)| {
                a.parse::<std::net::IpAddr>().is_ok() && b.parse::<u8>().is_ok()
            });
        if is_ip {
            ips.push(e);
        } else if e.contains(':') {
            // Already an Xray matcher such as "full:", "regexp:" or "keyword:".
            domains.push(e);
        } else {
            domains.push(format!("domain:{e}"));
        }
    }

    let mut proxy = outbound(server);
    if tun && server.address.parse::<std::net::IpAddr>().is_err() {
        // Resolve the server's hostname through Xray's cached DNS rather than once per
        // connection (what happens with TUN's outbound binding otherwise).
        proxy["streamSettings"]["sockopt"] = json!({ "domainStrategy": "UseIPv4" });
    }

    let mut cfg = json!({
        "log": { "loglevel": "warning" },
        "stats": {},
        "metrics": { "tag": "metrics", "listen": format!("127.0.0.1:{metrics_port}") },
        "policy": {
            "system": { "statsOutboundUplink": true, "statsOutboundDownlink": true }
        },
        "inbounds": [
            {
                "tag": "socks", "listen": listen, "port": settings.socks_port,
                "protocol": "socks", "settings": { "udp": true },
                "sniffing": sniff,
            },
            {
                "tag": "http", "listen": listen, "port": settings.http_port,
                "protocol": "http", "settings": {},
                "sniffing": sniff,
            }
        ],
        "outbounds": [
            proxy,
            { "tag": "direct", "protocol": "freedom" },
            { "tag": "block", "protocol": "blackhole" }
        ],
        "routing": {
            "domainStrategy": "AsIs",
            "rules": [
                { "ip": ips, "outboundTag": "direct" },
                { "domain": domains, "outboundTag": "direct" }
            ]
        }
    });
    if tun {
        if let Some(list) = cfg["inbounds"].as_array_mut() {
            list.push(tun_inbound(&sniff));
        }
        // Windows multicasts/broadcasts (LLMNR, mDNS, NetBIOS...) into every adapter,
        // including the tunnel; they mean nothing on the far side, so drop them.
        if let Some(rules) = cfg["routing"]["rules"].as_array_mut() {
            rules.insert(
                0,
                json!({
                    "ip": ["224.0.0.0/4", "255.255.255.255/32", "ff00::/8", "172.19.0.0/30"],
                    "outboundTag": "block"
                }),
            );
        }
        cfg["dns"] = json!({ "servers": ["localhost"], "queryStrategy": "UseIPv4" });
    }
    cfg
}

pub fn wintun_present(xray: &Path) -> bool {
    xray.with_file_name("wintun.dll").is_file()
}

// ---------------------------------------------------------------------------
// Process
// ---------------------------------------------------------------------------

pub struct Running {
    pub child: Child,
    pub metrics_port: u16,
    pub http_port: u16,
    pub server_index: usize,
    pub tun: bool,
}

impl Running {
    pub fn raw_handle(&self) -> windows_sys::Win32::Foundation::HANDLE {
        self.child.as_raw_handle() as _
    }

    /// Asks Xray to exit cleanly (so TUN routes, filters and the adapter are removed),
    /// and only force-kills it if it doesn't within a few seconds. Returns true if it
    /// exited on its own.
    pub fn stop(mut self) -> bool {
        if !matches!(self.child.try_wait(), Ok(None)) {
            return true;
        }
        if crate::sys::console_break(self.child.id()) {
            let deadline = Instant::now() + Duration::from_millis(if self.tun { 4000 } else { 1500 });
            while Instant::now() < deadline {
                if let Ok(Some(_)) = self.child.try_wait() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        false
    }
}

pub fn spawn(xray: &Path, config_path: &Path, log: &LogBuffer) -> std::io::Result<Child> {
    let mut child = Command::new(xray)
        .arg("run")
        .arg("-c")
        .arg(config_path)
        .current_dir(xray.parent().unwrap_or(Path::new(".")))
        // Own process group, so Ctrl+Break can be sent to Xray alone for a clean stop.
        .creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(out) = child.stdout.take() {
        pump_log(out, log.clone());
    }
    if let Some(err) = child.stderr.take() {
        pump_log(err, log.clone());
    }
    Ok(child)
}

fn pump_log(stream: impl Read + Send + 'static, log: LogBuffer) {
    std::thread::spawn(move || {
        let reader = BufReader::new(stream);
        for line in reader.split(b'\n').map_while(Result::ok) {
            let line = String::from_utf8_lossy(&line).trim_end().to_string();
            if line.is_empty() {
                continue;
            }
            let mut q = log.lock().unwrap();
            if q.len() >= 400 {
                q.pop_front();
            }
            q.push_back(line);
        }
    });
}

/// The most useful line to show the user when Xray fails.
pub fn last_error(log: &LogBuffer) -> Option<String> {
    let q = log.lock().unwrap();
    let pick = q
        .iter()
        .rev()
        .find(|l| {
            let l = l.to_ascii_lowercase();
            l.contains("failed") || l.contains("error") || l.contains("panic")
        })
        .or_else(|| q.back())?;
    // Drop the timestamp and Go package prefix to keep it short.
    let msg = pick.rsplit("> ").next().unwrap_or(pick);
    Some(msg.chars().take(160).collect())
}

// ---------------------------------------------------------------------------
// Stats & latency
// ---------------------------------------------------------------------------

fn http_get_local(port: u16, path: &str, timeout: Duration) -> Option<String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut s = TcpStream::connect_timeout(&addr, timeout).ok()?;
    s.set_read_timeout(Some(timeout)).ok()?;
    s.set_write_timeout(Some(timeout)).ok()?;
    write!(s, "GET {path} HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n").ok()?;
    let mut buf = Vec::with_capacity(16 * 1024);
    s.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    let (_, body) = text.split_once("\r\n\r\n")?;
    Some(body.to_string())
}

/// Total (uplink, downlink) bytes that went through the proxy outbound.
pub fn traffic(metrics_port: u16) -> Option<(u64, u64)> {
    let body = http_get_local(metrics_port, "/debug/vars", Duration::from_millis(400))?;
    let v: Value = serde_json::from_str(&body).ok()?;
    let p = v.get("stats")?.get("outbound")?.get("proxy")?;
    Some((p.get("uplink")?.as_u64()?, p.get("downlink")?.as_u64()?))
}

/// TCP connect time to the server itself (doesn't need Xray).
pub fn tcp_ping(address: &str, port: u16) -> Option<u32> {
    let addr = (address, port).to_socket_addrs().ok()?.next()?;
    let start = Instant::now();
    let s = TcpStream::connect_timeout(&addr, Duration::from_millis(2500)).ok()?;
    let ms = start.elapsed().as_millis() as u32;
    drop(s);
    Some(ms.max(1))
}

/// Full round trip through the tunnel: local HTTP proxy -> Xray -> server -> Google 204.
pub fn real_delay(http_port: u16) -> Option<u32> {
    let addr = SocketAddr::from(([127, 0, 0, 1], http_port));
    let start = Instant::now();
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(1000)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(6))).ok()?;
    s.write_all(
        b"GET http://www.gstatic.com/generate_204 HTTP/1.1\r\nHost: www.gstatic.com\r\nUser-Agent: Veil\r\nConnection: close\r\n\r\n",
    )
    .ok()?;
    let mut buf = [0u8; 64];
    let mut got = 0;
    while got < 12 {
        let n = s.read(&mut buf[got..]).ok()?;
        if n == 0 {
            break;
        }
        got += n;
    }
    let head = String::from_utf8_lossy(&buf[..got]);
    if head.starts_with("HTTP/1.1 204") || head.starts_with("HTTP/1.0 204") {
        Some((start.elapsed().as_millis() as u32).max(1))
    } else {
        None
    }
}

pub fn format_speed(bytes_per_sec: f64) -> String {
    format!("{}/s", format_bytes(bytes_per_sec))
}

pub fn format_bytes(b: f64) -> String {
    const K: f64 = 1024.0;
    if b < K {
        format!("{} B", b.round() as u64)
    } else if b < K * K {
        format!("{:.1} KB", b / K)
    } else if b < K * K * K {
        format!("{:.1} MB", b / K / K)
    } else {
        format!("{:.2} GB", b / K / K / K)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Let the real Xray parse both configs (no admin needed for -test).
    #[test]
    fn xray_accepts_generated_configs() {
        let xray = Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor").join("xray").join("xray.exe");
        if !xray.is_file() {
            return;
        }
        let s = crate::server::parse_vless(
            "vless://11111111-2222-3333-4444-555555555555@vpn.example.com:443?security=reality&pbk=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA&sid=ab&sni=x.com&flow=xtls-rprx-vision#n",
        )
        .unwrap();
        let mut st = Settings::default();
        st.bypass = "example.com\n1.2.3.0/24".into();
        for tun in [false, true] {
            let path = std::env::temp_dir().join(format!("veil-test-{}-{tun}.json", std::process::id()));
            std::fs::write(&path, serde_json::to_vec_pretty(&build_config(&s, &st, 12345, tun)).unwrap())
                .unwrap();
            let out = Command::new(&xray).args(["run", "-test", "-c"]).arg(&path).output().unwrap();
            let _ = std::fs::remove_file(&path);
            let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
            assert!(text.contains("Configuration OK"), "tun={tun}: {text}");
        }
    }

    #[test]
    fn config_shape() {
        let s = crate::server::parse_vless(
            "vless://u@h.com:443?security=reality&pbk=key&sid=ab&sni=x.com&flow=xtls-rprx-vision#n",
        )
        .unwrap();
        let mut st = Settings::default();
        st.bypass = "example.com\n1.2.3.0/24\nfull:a.b".into();
        let c = build_config(&s, &st, 1234, false);
        assert!(c["inbounds"].as_array().unwrap().iter().all(|i| i["protocol"] != "tun"));
        assert!(c.get("dns").is_none());
        let t = build_config(&s, &st, 1234, true);
        let tun = t["inbounds"].as_array().unwrap().iter().find(|i| i["protocol"] == "tun").unwrap();
        assert_eq!(tun["settings"]["autoOutboundsInterface"], "auto");
        assert_eq!(t["outbounds"][0]["streamSettings"]["sockopt"]["domainStrategy"], "UseIPv4");
        assert_eq!(t["routing"]["rules"][0]["outboundTag"], "block");
        assert_eq!(c["routing"]["rules"][0]["outboundTag"], "direct");
        assert_eq!(c["outbounds"][0]["streamSettings"]["network"], "raw");
        assert_eq!(c["outbounds"][0]["streamSettings"]["realitySettings"]["publicKey"], "key");
        let rules = &c["routing"]["rules"];
        assert!(rules[0]["ip"].as_array().unwrap().iter().any(|v| v == "1.2.3.0/24"));
        assert!(rules[1]["domain"].as_array().unwrap().iter().any(|v| v == "domain:example.com"));
        assert!(rules[1]["domain"].as_array().unwrap().iter().any(|v| v == "full:a.b"));
    }
}
