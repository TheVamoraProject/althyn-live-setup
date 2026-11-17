//! UI-side background tasks: run the root helper (`althyn-setup --probe|--plan|
//! --run-install|--oem-finish`) and let QML poll its JSON-line output.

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
