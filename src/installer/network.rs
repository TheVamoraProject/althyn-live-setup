//! Network for the installer: Ethernet/Wi-Fi status, joining a Wi-Fi network
//! from the live session (via NetworkManager's `nmcli`), and copying the
//! live session's connections to the installed system.

use super::sys::{Runner, Target};
use super::Res;
use serde::Serialize;
use serde_json::json;
use std::process::{Command, Stdio};

#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct WifiNet {
    pub ssid: String,
    pub signal: u32,
    pub security: String,
    pub in_use: bool,
}

/// Split one `nmcli -t` line on unescaped colons (`\:` is a literal colon).
pub fn split_terse(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut esc = false;
    for c in line.chars() {
        if esc {
            out.last_mut().unwrap().push(c);
            esc = false;
        } else if c == '\\' {
            esc = true;
        } else if c == ':' {
            out.push(String::new());
        } else {
            out.last_mut().unwrap().push(c);
        }
    }
    out
}

/// `nmcli -t -f IN-USE,SSID,SIGNAL,SECURITY dev wifi list`
pub fn parse_wifi_list(text: &str) -> Vec<WifiNet> {
    let mut v: Vec<WifiNet> = Vec::new();
    for l in text.lines() {
        let f = split_terse(l);
        if f.len() < 4 || f[1].is_empty() {
            continue;
        }
        let n = WifiNet { in_use: f[0] == "*", ssid: f[1].clone(), signal: f[2].parse().unwrap_or(0), security: f[3].clone() };
        match v.iter_mut().find(|x| x.ssid == n.ssid) {
            Some(x) if x.signal >= n.signal => {}
            Some(x) => *x = n,
            None => v.push(n),
        }
    }
    v.sort_by(|a, b| b.in_use.cmp(&a.in_use).then(b.signal.cmp(&a.signal)));
    v
}

fn nmcli(args: &[&str]) -> Res<String> {
    let out = Command::new("nmcli").args(args).stdin(Stdio::null()).output().map_err(|e| format!("NetworkManager (nmcli) is not available: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let e = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if e.is_empty() { "nmcli failed".into() } else { e })
    }
}

/// Devices + connectivity, as JSON for the UI.
pub fn status_json() -> String {
    let devs = nmcli(&["-t", "-f", "DEVICE,TYPE,STATE,CONNECTION", "device"]).unwrap_or_default();
    let list: Vec<_> = devs
        .lines()
        .map(split_terse)
        .filter(|f| f.len() >= 3 && matches!(f[1].as_str(), "ethernet" | "wifi"))
        .map(|f| json!({ "device": f[0], "kind": f[1], "state": f[2], "connection": f.get(3).cloned().unwrap_or_default() }))
        .collect();
    let conn = nmcli(&["-t", "networking", "connectivity", "check"]).unwrap_or_else(|_| "unknown".into());
    let wired_up = list.iter().any(|d| d["kind"] == "ethernet" && d["state"].as_str().map(|s| s.starts_with("connected")).unwrap_or(false));
    json!({ "ok": true, "connectivity": conn.trim(), "ethernet_connected": wired_up, "devices": list }).to_string()
}

pub fn wifi_list_json() -> String {
    match nmcli(&["-t", "-f", "IN-USE,SSID,SIGNAL,SECURITY", "dev", "wifi", "list", "--rescan", "yes"]) {
        Ok(t) => json!({ "ok": true, "networks": parse_wifi_list(&t) }).to_string(),
        Err(e) => json!({ "ok": false, "error": e }).to_string(),
    }
}

/// Join a network. The passphrase is passed to nmcli directly and never logged.
pub fn wifi_connect_json(input: &str) -> String {
    #[derive(serde::Deserialize)]
    struct In {
        ssid: String,
        #[serde(default)]
        psk: String,
    }
    let r: Res<()> = (|| {
        let i: In = serde_json::from_str(input).map_err(|e| format!("bad request: {e}"))?;
        if i.ssid.is_empty() || i.ssid.len() > 32 {
            return Err("invalid network name".into());
        }
        if !i.psk.is_empty() && (i.psk.len() < 8 || i.psk.len() > 63) {
            return Err("a Wi-Fi password has 8 to 63 characters".into());
        }
        let mut a = vec!["dev", "wifi", "connect", i.ssid.as_str()];
        if !i.psk.is_empty() {
            a.push("password");
            a.push(i.psk.as_str());
        }
        nmcli(&a).map(|_| ())
    })();
    match r {
        Ok(()) => json!({ "ok": true }).to_string(),
        Err(e) => json!({ "ok": false, "error": e }).to_string(),
    }
}

/// Copy the live session's saved connections (Wi-Fi passwords, static Ethernet
/// settings) into the installed system. NetworkManager requires mode 0600.
pub fn persist_connections(rn: &Runner, t: &Target) -> Res<usize> {
    let src = std::path::Path::new("/etc/NetworkManager/system-connections");
    let mut n = 0;
    let Ok(rd) = std::fs::read_dir(src) else { return Ok(0) };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().map(|x| x == "nmconnection").unwrap_or(false) {
            let name = e.file_name().to_string_lossy().into_owned();
            let content = std::fs::read_to_string(&p).map_err(|e| format!("read {}: {e}", p.display()))?;
            t.write(rn, &format!("/etc/NetworkManager/system-connections/{name}"), &content, 0o600)?;
            n += 1;
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terse_split() {
        assert_eq!(split_terse(r"*:My\:Net:78:WPA2"), vec!["*", "My:Net", "78", "WPA2"]);
        assert_eq!(split_terse(":Open:40:"), vec!["", "Open", "40", ""]);
    }

    #[test]
    fn wifi_dedup_and_sort() {
        let t = ":Home:60:WPA2\n:Home:80:WPA2\n*:Office:50:WPA2 WPA3\n::30:WPA2\n:Cafe:90:\n";
        let l = parse_wifi_list(t);
        assert_eq!(l.iter().map(|n| n.ssid.as_str()).collect::<Vec<_>>(), vec!["Office", "Cafe", "Home"]);
        assert_eq!(l[2].signal, 80);
        assert!(l[1].security.is_empty());
    }

    #[test]
    fn rejects_bad_wifi_requests() {
        assert!(wifi_connect_json(r#"{"ssid":"x","psk":"short"}"#).contains("\"ok\":false"));
        assert!(wifi_connect_json(r#"{"ssid":""}"#).contains("\"ok\":false"));
        assert!(wifi_connect_json("nonsense").contains("bad request"));
    }
}
