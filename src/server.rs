//! Server model plus importers: vless:// links, base64 subscription blobs, and
//! Clash / mihomo YAML (which is what Clash Verge Rev stores).

use base64::Engine;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Server {
    pub name: String,
    pub address: String,
    pub port: u16,
    pub uuid: String,
    pub flow: String,
    pub encryption: String,
    /// raw (tcp), xhttp, grpc, ws, httpupgrade
    pub network: String,
    /// reality, tls, none
    pub security: String,
    pub sni: String,
    pub fingerprint: String,
    pub public_key: String,
    pub short_id: String,
    pub spider_x: String,
    pub mldsa65_verify: String,
    pub alpn: String,
    pub path: String,
    pub host: String,
    pub service_name: String,
    pub mode: String,
    pub allow_insecure: bool,
}

impl Server {
    pub fn same_endpoint(&self, other: &Server) -> bool {
        self.address.eq_ignore_ascii_case(&other.address)
            && self.port == other.port
            && self.uuid.eq_ignore_ascii_case(&other.uuid)
    }

    pub fn network_label(&self) -> &str {
        match self.network.as_str() {
            "" | "tcp" | "raw" => "TCP",
            "xhttp" => "XHTTP",
            "grpc" => "gRPC",
            "ws" => "WebSocket",
            "httpupgrade" => "HTTPUpgrade",
            other => other,
        }
    }

    pub fn security_label(&self) -> &str {
        match self.security.as_str() {
            "reality" => "REALITY",
            "tls" => "TLS",
            "" | "none" => "None",
            other => other,
        }
    }

    pub fn subtitle(&self) -> String {
        format!("{} · {}", host_port(&self.address, self.port), self.security_label())
    }

    pub fn to_link(&self) -> String {
        let mut q: Vec<(&str, String)> = vec![(
            "encryption",
            if self.encryption.is_empty() { "none".into() } else { self.encryption.clone() },
        )];
        let mut push = |k: &'static str, v: &str| {
            if !v.is_empty() {
                q.push((k, v.to_string()));
            }
        };
        push("flow", &self.flow);
        push("security", &self.security);
        push("sni", &self.sni);
        push("fp", &self.fingerprint);
        push("pbk", &self.public_key);
        push("sid", &self.short_id);
        push("spx", &self.spider_x);
        push("pqv", &self.mldsa65_verify);
        push("alpn", &self.alpn);
        let net = if self.network.is_empty() { "tcp" } else { &self.network };
        push("type", net);
        push("path", &self.path);
        push("host", &self.host);
        push("serviceName", &self.service_name);
        push("mode", &self.mode);
        if self.allow_insecure {
            q.push(("allowInsecure", "1".into()));
        }
        let query: Vec<String> =
            q.iter().map(|(k, v)| format!("{}={}", k, pct_encode(v))).collect();
        format!(
            "vless://{}@{}?{}#{}",
            self.uuid,
            host_port(&self.address, self.port),
            query.join("&"),
            pct_encode(&self.name)
        )
    }
}

pub fn host_port(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

// ---------------------------------------------------------------------------
// Import entry point
// ---------------------------------------------------------------------------

pub fn parse_import(text: &str) -> Result<Vec<Server>, String> {
    let text = text.trim().trim_start_matches('\u{feff}');
    if text.is_empty() {
        return Err("Paste a vless:// link first.".into());
    }
    if text.starts_with("http://") || text.starts_with("https://") {
        return Err("That's a web address. Open it in a browser and paste what it shows instead.".into());
    }
    if text.contains("proxies:") {
        let servers = parse_clash_yaml(text)?;
        if servers.is_empty() {
            return Err("That Clash config has no VLESS servers.".into());
        }
        return Ok(servers);
    }
    let mut servers = Vec::new();
    let mut errors = Vec::new();
    for token in text.split_whitespace() {
        if token.len() >= 8 && token[..8].eq_ignore_ascii_case("vless://") {
            match parse_vless(token) {
                Ok(s) => servers.push(s),
                Err(e) => errors.push(e),
            }
        }
    }
    if !servers.is_empty() {
        return Ok(servers);
    }
    if let Some(e) = errors.into_iter().next() {
        return Err(e);
    }
    // Maybe a base64 subscription blob.
    if let Some(decoded) = decode_base64(text) {
        if decoded.contains("vless://") || decoded.contains("proxies:") {
            return parse_import(&decoded);
        }
    }
    if text.contains("://") {
        return Err("Only VLESS servers are supported (vless:// links).".into());
    }
    Err("Couldn't find a vless:// link in that text.".into())
}

fn decode_base64(text: &str) -> Option<String> {
    let clean: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let engines = [
        &base64::engine::general_purpose::STANDARD,
        &base64::engine::general_purpose::STANDARD_NO_PAD,
        &base64::engine::general_purpose::URL_SAFE,
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
    ];
    for e in engines {
        if let Ok(bytes) = e.decode(clean.trim_end_matches('=')).or_else(|_| e.decode(&clean)) {
            if let Ok(s) = String::from_utf8(bytes) {
                return Some(s);
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// vless:// links
// ---------------------------------------------------------------------------

pub fn parse_vless(link: &str) -> Result<Server, String> {
    let bad = |why: &str| format!("That vless:// link looks incomplete ({why}).");
    let rest = &link[8..];
    let (rest, fragment) = match rest.split_once('#') {
        Some((a, b)) => (a, pct_decode(b)),
        None => (rest, String::new()),
    };
    let (authority, query) = match rest.split_once('?') {
        Some((a, b)) => (a, b),
        None => (rest, ""),
    };
    let authority = authority.trim_end_matches('/');
    let (uuid, hostport) = authority.rsplit_once('@').ok_or_else(|| bad("no user ID"))?;
    let (host, port) = if let Some(h) = hostport.strip_prefix('[') {
        let (h, p) = h.split_once(']').ok_or_else(|| bad("bad IPv6 address"))?;
        (h.to_string(), p.trim_start_matches(':'))
    } else {
        let (h, p) = hostport.rsplit_once(':').ok_or_else(|| bad("no port"))?;
        (h.to_string(), p)
    };
    let port: u16 = port.parse().map_err(|_| bad("bad port"))?;
    if host.is_empty() {
        return Err(bad("no address"));
    }

    let mut s = Server {
        name: fragment,
        address: host,
        port,
        uuid: pct_decode(uuid),
        encryption: "none".into(),
        network: "tcp".into(),
        ..Default::default()
    };
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let v = pct_decode(v);
        match k {
            "encryption" => s.encryption = v,
            "flow" => s.flow = v,
            "security" => s.security = v,
            "sni" | "serverName" => s.sni = v,
            "fp" | "fingerprint" => s.fingerprint = v,
            "pbk" | "publicKey" => s.public_key = v,
            "sid" | "shortId" => s.short_id = v,
            "spx" | "spiderX" => s.spider_x = v,
            "pqv" => s.mldsa65_verify = v,
            "alpn" => s.alpn = v,
            "type" => s.network = v,
            "path" => s.path = v,
            "host" => s.host = v,
            "serviceName" => s.service_name = v,
            "mode" => s.mode = v,
            "allowInsecure" | "insecure" => s.allow_insecure = v == "1" || v == "true",
            _ => {}
        }
    }
    if s.security == "reality" && s.public_key.is_empty() {
        return Err(bad("REALITY public key 'pbk' is missing"));
    }
    if s.name.trim().is_empty() {
        s.name = s.address.clone();
    }
    Ok(s)
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn pct_encode(s: &str) -> String {
    let mut out = String::new();
    for &c in s.as_bytes() {
        if c.is_ascii_alphanumeric() || b"-._~".contains(&c) {
            out.push(c as char);
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Clash / mihomo YAML
// ---------------------------------------------------------------------------

pub fn parse_clash_yaml(text: &str) -> Result<Vec<Server>, String> {
    let doc: serde_yaml::Value =
        serde_yaml::from_str(text).map_err(|e| format!("Couldn't read that YAML: {e}"))?;
    let mut out = Vec::new();
    let Some(list) = doc.get("proxies").and_then(|p| p.as_sequence()) else {
        return Ok(out);
    };
    for p in list {
        let str_of = |k: &str| p.get(k).and_then(yaml_str).unwrap_or_default();
        if !str_of("type").eq_ignore_ascii_case("vless") {
            continue;
        }
        let port = p
            .get("port")
            .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
            .unwrap_or(0) as u16;
        let mut s = Server {
            name: str_of("name"),
            address: str_of("server"),
            port,
            uuid: str_of("uuid"),
            flow: str_of("flow"),
            encryption: {
                let e = str_of("encryption");
                if e.is_empty() { "none".into() } else { e }
            },
            network: {
                let n = str_of("network");
                if n.is_empty() { "tcp".into() } else { n }
            },
            sni: {
                let n = str_of("servername");
                if n.is_empty() { str_of("sni") } else { n }
            },
            fingerprint: str_of("client-fingerprint"),
            allow_insecure: p.get("skip-cert-verify").and_then(|v| v.as_bool()).unwrap_or(false),
            ..Default::default()
        };
        if let Some(alpn) = p.get("alpn").and_then(|v| v.as_sequence()) {
            s.alpn = alpn.iter().filter_map(yaml_str).collect::<Vec<_>>().join(",");
        }
        let tls = p.get("tls").and_then(|v| v.as_bool()).unwrap_or(false);
        if let Some(r) = p.get("reality-opts") {
            s.security = "reality".into();
            s.public_key = r.get("public-key").and_then(yaml_str).unwrap_or_default();
            s.short_id = r.get("short-id").and_then(yaml_str).unwrap_or_default();
        } else if tls {
            s.security = "tls".into();
        } else {
            s.security = "none".into();
        }
        if let Some(ws) = p.get("ws-opts") {
            s.path = ws.get("path").and_then(yaml_str).unwrap_or_default();
            s.host = ws
                .get("headers")
                .and_then(|h| h.get("Host").or_else(|| h.get("host")))
                .and_then(yaml_str)
                .unwrap_or_default();
        }
        if let Some(g) = p.get("grpc-opts") {
            s.service_name = g.get("grpc-service-name").and_then(yaml_str).unwrap_or_default();
        }
        if let Some(x) = p.get("xhttp-opts") {
            s.path = x.get("path").and_then(yaml_str).unwrap_or_default();
            s.host = x.get("host").and_then(yaml_str).unwrap_or_default();
            s.mode = x.get("mode").and_then(yaml_str).unwrap_or_default();
        }
        if s.address.is_empty() || s.uuid.is_empty() || s.port == 0 {
            continue;
        }
        if s.name.trim().is_empty() {
            s.name = s.address.clone();
        }
        out.push(s);
    }
    Ok(out)
}

fn yaml_str(v: &serde_yaml::Value) -> Option<String> {
    match v {
        serde_yaml::Value::String(s) => Some(s.clone()),
        serde_yaml::Value::Number(n) => Some(n.to_string()),
        serde_yaml::Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// Looks through Clash Verge Rev's (and a couple of similar clients') profile folders
/// on this PC and returns every VLESS server found, de-duplicated.
pub fn import_from_clash_verge() -> Result<Vec<Server>, String> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for var in ["APPDATA", "LOCALAPPDATA"] {
        if let Ok(base) = std::env::var(var) {
            let base = PathBuf::from(base);
            for name in [
                "io.github.clash-verge-rev.clash-verge-rev",
                "io.github.clash-verge-rev.clash-verge-rev.dev",
                "clash-verge",
                "mihomo-party",
            ] {
                dirs.push(base.join(name));
                dirs.push(base.join(name).join("profiles"));
                dirs.push(base.join(name).join("work"));
            }
        }
    }
    let mut found_any_dir = false;
    let mut servers: Vec<Server> = Vec::new();
    for dir in dirs {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        found_any_dir = true;
        for entry in rd.flatten() {
            let path = entry.path();
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
            if ext != "yaml" && ext != "yml" {
                continue;
            }
            if entry.metadata().map(|m| m.len() > 32 * 1024 * 1024).unwrap_or(true) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            if !text.contains("vless") {
                continue;
            }
            if let Ok(list) = parse_clash_yaml(&text) {
                for s in list {
                    if !servers.iter().any(|x| x.same_endpoint(&s)) {
                        servers.push(s);
                    }
                }
            }
        }
    }
    if !found_any_dir {
        return Err("Clash Verge Rev doesn't seem to be installed on this PC.".into());
    }
    if servers.is_empty() {
        return Err("No VLESS servers were found in your Clash Verge Rev profiles.".into());
    }
    Ok(servers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vless_roundtrip() {
        let link = "vless://11111111-2222-3333-4444-555555555555@example.com:443?encryption=none&flow=xtls-rprx-vision&security=reality&sni=www.example.com&fp=chrome&pbk=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA&sid=0123456789abcdef&type=tcp#My%20Server";
        let s = parse_vless(link).unwrap();
        assert_eq!(s.name, "My Server");
        assert_eq!(s.address, "example.com");
        assert_eq!(s.port, 443);
        assert_eq!(s.flow, "xtls-rprx-vision");
        assert_eq!(s.security, "reality");
        assert_eq!(s.short_id, "0123456789abcdef");
        let again = parse_vless(&s.to_link()).unwrap();
        assert_eq!(s, again);
    }

    #[test]
    fn vless_ipv6() {
        let s = parse_vless("vless://id@[2001:db8::1]:8443?security=tls&type=ws&path=%2Fws#x").unwrap();
        assert_eq!(s.address, "2001:db8::1");
        assert_eq!(s.port, 8443);
        assert_eq!(s.path, "/ws");
    }

    #[test]
    fn clash_yaml() {
        let y = r#"
proxies:
  - name: "Home"
    type: vless
    server: 1.2.3.4
    port: 443
    uuid: 11111111-2222-3333-4444-555555555555
    network: tcp
    tls: true
    udp: true
    flow: xtls-rprx-vision
    servername: www.example.com
    reality-opts:
      public-key: AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA
      short-id: 0123456789abcdef
    client-fingerprint: chrome
  - name: other
    type: ss
    server: 5.6.7.8
    port: 8388
"#;
        let v = parse_import(y).unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].security, "reality");
        assert_eq!(v[0].short_id, "0123456789abcdef");
        assert_eq!(v[0].fingerprint, "chrome");
    }

    #[test]
    fn base64_blob() {
        let link = "vless://id@h.com:443?security=reality&pbk=k#a";
        let blob = base64::engine::general_purpose::STANDARD.encode(link);
        let v = parse_import(&blob).unwrap();
        assert_eq!(v[0].address, "h.com");
    }
}
