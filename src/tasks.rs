//! UI-side background tasks: run the root helper (`althyn-setup --probe|--plan|
//! --run-install|--oem-finish`) and let QML poll its JSON-line output.

use althyn_live_setup::installer::config::{valid_xkb, xkb_layout_list};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Default)]
struct State {
    lines: Vec<String>,
    running: bool,
    exit: Option<i32>,
}

type Shared = Arc<Mutex<State>>;

fn registry() -> &'static Mutex<HashMap<String, Shared>> {
    static R: OnceLock<Mutex<HashMap<String, Shared>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

fn is_root() -> bool {
    althyn_live_setup::installer::jobs::is_root()
}

/// Command line that runs `exe args` with root rights: directly when already
/// root, `sudo -n` when passwordless sudo works (live session), else `pkexec`.
/// Read-only kinds fall back to running unprivileged (reduced detail).
fn elevated(exe: &str, args: &[&str], needs_root: bool) -> (String, Vec<String>) {
    let direct = || (exe.to_string(), args.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    if is_root() {
        return direct();
    }
    let sudo_ok = Command::new("sudo").args(["-n", "true"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false);
    if sudo_ok {
        let mut a = vec!["-n".to_string(), exe.to_string()];
        a.extend(args.iter().map(|s| s.to_string()));
        return ("sudo".into(), a);
    }
    if needs_root && std::path::Path::new("/usr/bin/pkexec").exists() {
        let mut a = vec![exe.to_string()];
        a.extend(args.iter().map(|s| s.to_string()));
        return ("pkexec".into(), a);
    }
    direct()
}

fn err_line(msg: &str) -> String {
    serde_json::json!({ "event": "error", "message": msg }).to_string()
}

/// Start (or restart) the task `kind` with `stdin` as input.
pub fn start(kind: &str, stdin: String) {
    let (flag, needs_root) = match kind {
        "probe" => ("--probe", false),
        "plan" => ("--plan", false),
        "install" => ("--run-install", true),
        "oem_finish" => ("--oem-finish", true),
        "net_status" => ("--net-status", false),
        "wifi_list" => ("--wifi-list", false),
        "wifi_connect" => ("--wifi-connect", false),
        "cleanup" => ("--cleanup", true),
        _ => return,
    };
    let st: Shared = Arc::new(Mutex::new(State { running: true, ..Default::default() }));
    registry().lock().unwrap().insert(kind.to_string(), st.clone());

    std::thread::spawn(move || {
        let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| "althyn-setup".into());
        let mut args: Vec<&str> = vec![flag];
        if std::env::var("ALTHYN_SETUP_DRY").map(|v| v == "1").unwrap_or(false) && needs_root {
            args.push("--dry-run");
        }
        let (prog, a) = elevated(&exe, &args, needs_root);
        let mut cmd = Command::new(&prog);
        cmd.args(&a).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let mut s = st.lock().unwrap();
                s.lines.push(err_line(&format!("cannot start helper: {e}")));
                s.running = false;
                s.exit = Some(127);
                return;
            }
        };
        if let Some(mut si) = child.stdin.take() {
            let _ = si.write_all(stdin.as_bytes());
        }
        let stderr = child.stderr.take().unwrap();
        let st2 = st.clone();
        let t = std::thread::spawn(move || {
            for l in BufReader::new(stderr).lines().map_while(Result::ok) {
                st2.lock().unwrap().lines.push(serde_json::json!({ "event": "log", "line": l }).to_string());
            }
        });
        let stdout = child.stdout.take().unwrap();
        for l in BufReader::new(stdout).lines().map_while(Result::ok) {
            st.lock().unwrap().lines.push(l);
        }
        let _ = t.join();
        let code = child.wait().ok().and_then(|s| s.code()).unwrap_or(-1);
        let mut s = st.lock().unwrap();
        if code != 0 && !s.lines.iter().any(|l| l.contains("\"event\":\"error\"") || l.contains("\"ok\":false")) {
            s.lines.push(err_line(&format!("helper exited with code {code} (needs administrator rights?)")));
        }
        s.exit = Some(code);
        s.running = false;
    });
}

/// `{"running":bool,"exit":int|null,"lines":[...]}`; lines are drained.
pub fn poll(kind: &str) -> String {
    let st = registry().lock().unwrap().get(kind).cloned();
    match st {
        None => serde_json::json!({ "running": false, "exit": null, "lines": [] }).to_string(),
        Some(st) => {
            let mut s = st.lock().unwrap();
            let lines: Vec<String> = s.lines.drain(..).collect();
            serde_json::json!({ "running": s.running, "exit": s.exit, "lines": lines }).to_string()
        }
    }
}

/// Timezone names from zone1970.tab, as a JSON array.
pub fn timezones_json() -> String {
    let t = std::fs::read_to_string("/usr/share/zoneinfo/zone1970.tab").or_else(|_| std::fs::read_to_string("/usr/share/zoneinfo/zone.tab")).unwrap_or_default();
    let mut v: Vec<String> = t.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split('\t').nth(2).map(|s| s.to_string())).collect();
    v.push("UTC".into());
    v.sort();
    v.dedup();
    serde_json::to_string(&v).unwrap()
}

/// XKB layouts with variants from rules/base.lst.
pub fn keyboards_json() -> String {
    let t = std::fs::read_to_string("/usr/share/X11/xkb/rules/base.lst").unwrap_or_default();
    let mut section = "";
    let mut layouts: Vec<(String, String, Vec<(String, String)>)> = Vec::new();
    for l in t.lines() {
        if let Some(s) = l.strip_prefix("! ") {
            section = match s.trim() {
                "layout" => "layout",
                "variant" => "variant",
                _ => "",
            };
            continue;
        }
        let l = l.trim();
        if l.is_empty() {
            continue;
        }
        let mut it = l.splitn(2, char::is_whitespace);
        let code = it.next().unwrap_or("").to_string();
        let rest = it.next().unwrap_or("").trim();
        match section {
            "layout" => layouts.push((code, rest.to_string(), vec![])),
            "variant" => {
                if let Some((lay, desc)) = rest.split_once(": ") {
                    if let Some(e) = layouts.iter_mut().find(|e| e.0 == lay.trim()) {
                        e.2.push((code, desc.to_string()));
                    }
                }
            }
            _ => {}
        }
    }
    if layouts.is_empty() {
        layouts.push(("us".into(), "English (US)".into(), vec![]));
    }
    layouts.sort_by(|a, b| a.1.cmp(&b.1));
    let v: Vec<serde_json::Value> = layouts
        .into_iter()
        .map(|(c, n, vs)| serde_json::json!({ "code": c, "name": n, "variants": vs.into_iter().map(|(c, n)| serde_json::json!({ "code": c, "name": n })).collect::<Vec<_>>() }))
        .collect();
    serde_json::to_string(&v).unwrap()
}

pub fn oem_info_json() -> String {
    std::fs::read_to_string(althyn_live_setup::installer::sys::OEM_MARKER).unwrap_or_else(|_| "{}".into())
}

pub fn reboot() {
    let _ = Command::new("systemctl").arg("reboot").status().or_else(|_| Command::new("reboot").status());
}

pub fn shutdown() {
    let _ = Command::new("systemctl").arg("poweroff").status().or_else(|_| Command::new("poweroff").status());
}

/// Countries from tzdata: [{"cc":"DZ","name":"Algeria","zones":["Africa/Algiers"]}], sorted by name.
pub fn countries_json() -> String {
    let names = std::fs::read_to_string("/usr/share/zoneinfo/iso3166.tab").unwrap_or_default();
    let zones = std::fs::read_to_string("/usr/share/zoneinfo/zone.tab").unwrap_or_default();
    let mut by_cc: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for l in zones.lines().filter(|l| !l.starts_with('#')) {
        let f: Vec<&str> = l.split('\t').collect();
        if f.len() >= 3 {
            by_cc.entry(f[0].to_string()).or_default().push(f[2].to_string());
        }
    }
    let mut out: Vec<serde_json::Value> = names
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let mut it = l.split('\t');
            let cc = it.next()?.trim();
            let name = it.next()?.trim();
            if cc.len() != 2 {
                return None;
            }
            let z = by_cc.get(cc).cloned().unwrap_or_default();
            Some(serde_json::json!({ "cc": cc, "name": name, "zones": z }))
        })
        .collect();
    out.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    serde_json::to_string(&out).unwrap()
}

fn cmd_out(prog: &str, args: &[&str]) -> Option<String> {
    let o = Command::new(prog).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    if o.status.success() { Some(String::from_utf8_lossy(&o.stdout).trim().to_string()) } else { None }
}

/// What kind of device this is, for the OEM pages that only make sense on phones/tablets:
/// {"form_factor":"phone","mobile":true,"cellular":true,"biometrics":"howdy"|"fingerprint"|""}.
/// `ALTHYN_FORM_FACTOR` overrides the VamoraSys answer (testing).
pub fn device_info_json() -> String {
    let ff = std::env::var("ALTHYN_FORM_FACTOR")
        .ok()
        .or_else(|| cmd_out("vamorasys", &["device", "get", "form_factor"]))
        .unwrap_or_else(|| "desktop".into());
    let phone = matches!(ff.as_str(), "phone" | "flip-phone" | "foldable-phone");
    let mobile = phone || matches!(ff.as_str(), "tablet" | "foldable-tablet");
    let bio = biometrics_kind();
    serde_json::json!({ "form_factor": ff, "mobile": mobile, "cellular": phone, "biometrics": bio }).to_string()
}

fn have(prog: &str) -> bool {
    ["/usr/bin", "/usr/sbin", "/bin", "/usr/local/bin"].iter().any(|d| std::path::Path::new(&format!("{d}/{prog}")).exists())
}

/// "howdy" when Howdy is installed and a camera exists, "fingerprint" when fprintd reports a reader, else "".
fn biometrics_kind() -> &'static str {
    if have("howdy") && std::path::Path::new("/dev/video0").exists() {
        return "howdy";
    }
    if have("fprintd-enroll") {
        let r = cmd_out(
            "busctl",
            &["--system", "call", "net.reactivated.Fprint", "/net/reactivated/Fprint/Manager", "net.reactivated.Fprint.Manager", "GetDevices"],
        );
        if let Some(r) = r {
            if r.starts_with("ao ") && !r.starts_with("ao 0") {
                return "fingerprint";
            }
        }
    }
    ""
}

/// `vamorasys settings set key value` for the current user (live previews: theme, scale).
/// Keys and values are checked here so nothing odd reaches the command line.
/// Switch the running setup session (live or OEM first boot) to this layout.
/// Althyn (Wayland) follows VamoraSys; the X11 session needs setxkbmap.
pub fn apply_keyboard(layout: &str, variant: &str) {
    if !valid_xkb(layout) || !valid_xkb(variant) || layout.is_empty() {
        return;
    }
    let layouts = xkb_layout_list(layout);
    for (k, v) in [("keyboard.variant", variant), ("keyboard.layouts", layouts.as_str()), ("keyboard.layout", layout)] {
        let _ = Command::new("vamorasys").args(["settings", "set", k, v]).stdin(Stdio::null()).status();
    }
    if std::env::var("XDG_SESSION_TYPE").is_ok_and(|s| s == "x11") {
        let _ = Command::new("setxkbmap").args(["-layout", &layouts, "-variant", variant]).status();
    }
}

pub fn set_setting(key: &str, value: &str) -> bool {
    let ok_key = !key.is_empty() && key.split('.').count() == 2 && key.bytes().all(|c| c.is_ascii_lowercase() || c == b'_' || c == b'.');
    let ok_val = !value.is_empty() && value.len() <= 32 && value.bytes().all(|c| c.is_ascii_alphanumeric() || b"#._-".contains(&c));
    if !(ok_key && ok_val) {
        return false;
    }
    Command::new("vamorasys").args(["settings", "set", key, value]).stdin(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}
