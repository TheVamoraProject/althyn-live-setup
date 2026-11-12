//! Host facts and command execution (with dry-run), plus target-root helpers.

use super::events::Emitter;
use super::Res;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

/// What the booted system looks like. Overridable for tests.
#[derive(Debug, Clone)]
pub struct Facts {
    pub efi: bool,
    pub arch: String,
    pub ram_bytes: u64,
}

impl Facts {
    pub fn detect() -> Facts {
        let efi = match std::env::var("ALTHYN_FORCE_FIRMWARE").as_deref() {
            Ok("efi") | Ok("uefi") => true,
            Ok("bios") => false,
            _ => Path::new("/sys/firmware/efi").exists(),
        };
        Facts { efi, arch: std::env::consts::ARCH.to_string(), ram_bytes: mem_total_bytes() }
    }

    /// GRUB EFI target for this architecture.
    pub fn grub_efi_target(&self) -> Res<&'static str> {
        match self.arch.as_str() {
            "x86_64" => Ok("x86_64-efi"),
            "aarch64" => Ok("arm64-efi"),
            a => Err(format!("unsupported architecture for EFI boot: {a}")),
        }
    }
}

pub fn mem_total_bytes() -> u64 {
    let s = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    parse_mem_total(&s)
}

pub fn parse_mem_total(meminfo: &str) -> u64 {
    for l in meminfo.lines() {
        if let Some(rest) = l.strip_prefix("MemTotal:") {
            let kb: u64 = rest.trim().trim_end_matches("kB").trim().parse().unwrap_or(0);
            return kb * 1024;
        }
    }
    0
}

/// True when running from a live-boot / live-build medium.
pub fn is_live_session() -> bool {
    if let Ok(c) = std::fs::read_to_string("/proc/cmdline") {
        if c.split_whitespace().any(|w| w == "boot=live" || w == "boot=casper" || w.starts_with("live-media")) {
            return true;
        }
    }
    Path::new("/run/live/medium").exists() || Path::new("/usr/lib/live/mount/medium").exists()
}

pub const OEM_MARKER: &str = "/etc/althyn/oem-pending";

/// "live" | "oem" | "installed"
pub fn boot_mode() -> &'static str {
    if let Ok(m) = std::env::var("ALTHYN_SETUP_MODE") {
        match m.as_str() {
            "live" => return "live",
            "oem" => return "oem",
            "installed" => return "installed",
            _ => {}
        }
    }
    if is_live_session() {
        "live"
    } else if Path::new(OEM_MARKER).exists() {
        "oem"
    } else {
        "installed"
    }
}

/// Runs commands, logging each one; in dry-run mode mutating commands are only logged.
#[derive(Clone)]
pub struct Runner {
    pub dry_run: bool,
    pub em: Arc<Emitter>,
}

fn fmt_cmd(prog: &str, args: &[&str]) -> String {
    let mut s = prog.to_string();
    for a in args {
        s.push(' ');
        if a.contains(' ') || a.is_empty() {
            s.push_str(&format!("'{a}'"));
        } else {
            s.push_str(a);
        }
    }
    s
}

impl Runner {
    pub fn new(dry_run: bool, em: Arc<Emitter>) -> Self {
        Runner { dry_run, em }
    }

    pub fn log(&self, s: impl Into<String>) {
        self.em.log(s);
    }

    /// Mutating command. Output goes to the log; non-zero exit is an error.
    pub fn run(&self, prog: &str, args: &[&str]) -> Res<()> {
        self.run_in(prog, args, None, None)
    }

    /// Mutating command with stdin (the input is never logged).
    pub fn run_stdin(&self, prog: &str, args: &[&str], input: &str) -> Res<()> {
        self.run_in(prog, args, Some(input), None)
    }

    fn run_in(&self, prog: &str, args: &[&str], input: Option<&str>, env: Option<&[(&str, &str)]>) -> Res<()> {
        let shown = fmt_cmd(prog, args);
        if self.dry_run {
            self.log(format!("[dry-run] $ {shown}"));
            return Ok(());
        }
        self.log(format!("$ {shown}"));
        let mut cmd = Command::new(prog);
        cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
        cmd.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
        if let Some(env) = env {
            for (k, v) in env {
                cmd.env(k, v);
            }
        }
        let mut child = cmd.spawn().map_err(|e| format!("cannot run {prog}: {e}"))?;
        if let Some(inp) = input {
            if let Some(mut si) = child.stdin.take() {
                let _ = si.write_all(inp.as_bytes());
            }
        }
        let mut out_s = String::new();
        let mut err_s = String::new();
        let mut so = child.stdout.take().unwrap();
        let mut se = child.stderr.take().unwrap();
        let t = std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = se.read_to_end(&mut b);
            String::from_utf8_lossy(&b).into_owned()
        });
        let mut b = Vec::new();
        let _ = so.read_to_end(&mut b);
        out_s.push_str(&String::from_utf8_lossy(&b));
        err_s.push_str(&t.join().unwrap_or_default());
        let status = child.wait().map_err(|e| format!("waiting for {prog}: {e}"))?;
        for l in out_s.lines().chain(err_s.lines()) {
            if !l.trim().is_empty() {
                self.log(format!("  {l}"));
            }
        }
        if status.success() {
            Ok(())
        } else {
            let tail: Vec<&str> = err_s.lines().rev().take(3).collect();
            Err(format!(
                "`{shown}` failed ({}){}",
                status.code().map(|c| c.to_string()).unwrap_or_else(|| "signal".into()),
                if tail.is_empty() { String::new() } else { format!(": {}", tail.into_iter().rev().collect::<Vec<_>>().join(" / ")) }
            ))
        }
    }

    /// Mutating command whose failure is only logged.
    pub fn run_soft(&self, prog: &str, args: &[&str]) -> bool {
        match self.run(prog, args) {
            Ok(()) => true,
            Err(e) => {
                self.log(format!("  (ignored) {e}"));
                false
            }
        }
    }

    /// Read-only query: runs even in dry-run mode, returns stdout.
    pub fn query(&self, prog: &str, args: &[&str]) -> Res<String> {
        let out = Command::new(prog)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("cannot run {prog}: {e}"))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(format!("`{}` failed: {}", fmt_cmd(prog, args), String::from_utf8_lossy(&out.stderr).trim()))
        }
    }

    /// Query that also accepts non-zero exit and returns stdout+stderr (e.g. parted, ntfsresize).
    pub fn query_any(&self, prog: &str, args: &[&str]) -> Res<(bool, String, String)> {
        let out = Command::new(prog)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("cannot run {prog}: {e}"))?;
        Ok((
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ))
    }

    /// Mutating command whose stdout is streamed in `\r`/`\n` separated chunks
    /// to `on_line` (used for rsync progress).
    pub fn run_streaming(&self, prog: &str, args: &[&str], mut on_line: impl FnMut(&str)) -> Res<()> {
        let shown = fmt_cmd(prog, args);
        if self.dry_run {
            self.log(format!("[dry-run] $ {shown}"));
            return Ok(());
        }
        self.log(format!("$ {shown}"));
        let mut child = Command::new(prog)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot run {prog}: {e}"))?;
        let mut se = child.stderr.take().unwrap();
        let t = std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = se.read_to_end(&mut b);
            String::from_utf8_lossy(&b).into_owned()
        });
        let mut so = child.stdout.take().unwrap();
        let mut buf = [0u8; 8192];
        let mut cur: Vec<u8> = Vec::new();
        loop {
            let n = so.read(&mut buf).unwrap_or(0);
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                if b == b'\r' || b == b'\n' {
                    if !cur.is_empty() {
                        on_line(&String::from_utf8_lossy(&cur));
                        cur.clear();
                    }
                } else {
                    cur.push(b);
                }
            }
        }
        if !cur.is_empty() {
            on_line(&String::from_utf8_lossy(&cur));
        }
        let err = t.join().unwrap_or_default();
        let status = child.wait().map_err(|e| format!("waiting for {prog}: {e}"))?;
        for l in err.lines().take(40) {
            self.log(format!("  {l}"));
        }
        // rsync exit 23/24 = partial transfer / vanished files; treat 24 as fine.
        match status.code() {
            Some(0) => Ok(()),
            Some(c) if prog == "rsync" && c == 24 => Ok(()),
            c => Err(format!("`{shown}` failed ({})", c.map(|c| c.to_string()).unwrap_or_else(|| "signal".into()))),
        }
    }
}

/// The installed system's root, either a mount point (chroot) or "/" (OEM finish).
#[derive(Clone, Debug)]
pub struct Target {
    pub root: PathBuf,
}

const CHROOT_ENV: [&str; 4] = [
    "PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
    "HOME=/root",
    "LANG=C.UTF-8",
    "DEBIAN_FRONTEND=noninteractive",
];

impl Target {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Target { root: root.into() }
    }

    pub fn is_host(&self) -> bool {
        self.root == Path::new("/")
    }

    /// Absolute path inside the target (`/etc/fstab` -> `<root>/etc/fstab`).
    pub fn path(&self, abs: &str) -> PathBuf {
        self.root.join(abs.trim_start_matches('/'))
    }

    pub fn exists(&self, abs: &str) -> bool {
        self.path(abs).exists()
    }

    /// Run a command inside the target (chroot, or directly on the host).
    pub fn exec(&self, rn: &Runner, prog: &str, args: &[&str]) -> Res<()> {
        let (p, a) = self.wrap(prog, args);
        let a: Vec<&str> = a.iter().map(|s| s.as_str()).collect();
        rn.run(&p, &a)
    }

    pub fn exec_stdin(&self, rn: &Runner, prog: &str, args: &[&str], input: &str) -> Res<()> {
        let (p, a) = self.wrap(prog, args);
        let a: Vec<&str> = a.iter().map(|s| s.as_str()).collect();
        rn.run_stdin(&p, &a, input)
    }

    pub fn exec_soft(&self, rn: &Runner, prog: &str, args: &[&str]) -> bool {
        match self.exec(rn, prog, args) {
            Ok(()) => true,
            Err(e) => {
                rn.log(format!("  (ignored) {e}"));
                false
            }
        }
    }

    fn wrap(&self, prog: &str, args: &[&str]) -> (String, Vec<String>) {
        if self.is_host() {
            return (prog.to_string(), args.iter().map(|s| s.to_string()).collect());
        }
        let mut a: Vec<String> = vec![self.root.to_string_lossy().into_owned(), "/usr/bin/env".into(), "-i".into()];
        a.extend(CHROOT_ENV.iter().map(|s| s.to_string()));
        a.push(prog.to_string());
        a.extend(args.iter().map(|s| s.to_string()));
        ("chroot".to_string(), a)
    }

    /// Is `prog` available inside the target?
    pub fn has_program(&self, prog: &str) -> bool {
        ["/usr/sbin", "/usr/bin", "/sbin", "/bin", "/usr/local/bin", "/usr/local/sbin"]
            .iter()
            .any(|d| self.path(&format!("{d}/{prog}")).exists())
    }

    /// Write a file inside the target (creates parents). Logged only in dry-run.
    pub fn write(&self, rn: &Runner, abs: &str, content: &str, mode: u32) -> Res<()> {
        if rn.dry_run {
            rn.log(format!("[dry-run] write {abs} ({} bytes, mode {:o})", content.len(), mode));
            return Ok(());
        }
        let p = self.path(abs);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
        }
        // A symlink at the destination (e.g. /etc/localtime) must not be followed.
        let _ = std::fs::remove_file(&p);
        std::fs::write(&p, content).map_err(|e| format!("write {abs}: {e}"))?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).map_err(|e| format!("chmod {abs}: {e}"))?;
        rn.log(format!("  wrote {abs}"));
        Ok(())
    }

    pub fn read(&self, abs: &str) -> String {
        std::fs::read_to_string(self.path(abs)).unwrap_or_default()
    }
}

/// Set `key=value` in section `[section]` of an ini-style file, creating the
/// file/section if needed. Returns the new file content. Pure (testable).
pub fn ini_set(content: &str, section: &str, key: &str, value: &str) -> String {
    let header = format!("[{section}]");
    let mut out: Vec<String> = Vec::new();
    let mut in_sec = false;
    let mut found_sec = false;
    let mut done = false;
    for line in content.lines() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            if in_sec && !done {
                out.push(format!("{key}={value}"));
                done = true;
            }
            in_sec = t == header;
            if in_sec {
                found_sec = true;
            }
            out.push(line.to_string());
            continue;
        }
        if in_sec {
            let bare = t.trim_start_matches('#').trim_start_matches(';').trim();
            if bare.starts_with(&format!("{key}=")) || bare.starts_with(&format!("{key} =")) {
                if !done {
                    out.push(format!("{key}={value}"));
                    done = true;
                }
                continue;
            }
        }
        out.push(line.to_string());
    }
    if in_sec && !done {
        out.push(format!("{key}={value}"));
        done = true;
    }
    if !found_sec {
        if !out.is_empty() && !out.last().map(|l| l.is_empty()).unwrap_or(true) {
            out.push(String::new());
        }
        out.push(header);
        out.push(format!("{key}={value}"));
    }
    let _ = done;
    let mut s = out.join("\n");
    s.push('\n');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meminfo() {
        assert_eq!(parse_mem_total("MemTotal:       16384 kB\nMemFree: 1 kB\n"), 16384 * 1024);
        assert_eq!(parse_mem_total(""), 0);
    }

    #[test]
    fn ini_edit_existing_and_new() {
        let c = "[daemon]\n#AutomaticLoginEnable=true\nfoo=1\n\n[security]\nx=y\n";
        let r = ini_set(c, "daemon", "AutomaticLoginEnable", "true");
        assert!(r.contains("[daemon]\nAutomaticLoginEnable=true\nfoo=1"));
        let r = ini_set(&r, "daemon", "AutomaticLogin", "bob");
        assert!(r.contains("AutomaticLogin=bob"));
        assert!(r.contains("[security]\nx=y"));
        let r2 = ini_set("", "Seat:*", "autologin-user", "a");
        assert_eq!(r2, "[Seat:*]\nautologin-user=a\n");
    }

    #[test]
    fn target_paths_and_wrap() {
        let t = Target::new("/mnt/x");
        assert_eq!(t.path("/etc/fstab"), PathBuf::from("/mnt/x/etc/fstab"));
        let (p, a) = t.wrap("ls", &["-l"]);
        assert_eq!(p, "chroot");
        assert_eq!(a[0], "/mnt/x");
        assert_eq!(a.last().unwrap(), "-l");
        let h = Target::new("/");
        assert_eq!(h.wrap("ls", &["-l"]).0, "ls");
    }
}
