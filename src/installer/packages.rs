//! Extra packages and "advanced" options: package groups, installing into the
//! target (online through apt, or offline from a local repository), and the
//! GRUB / service tweaks that go with them.

use super::config::InstallConfig;
use super::events::{Emitter, Event};
use super::hardware::{self, Hardware};
use super::sys::{Runner, Target};
use super::Res;
use std::path::Path;

/// (id, label, packages)
pub const GROUPS: &[(&str, &str, &[&str])] = &[
    ("development", "Development tools", &["build-essential", "git", "python3-pip", "cmake"]),
    ("multimedia", "Multimedia codecs and player", &["vlc", "ffmpeg", "gstreamer1.0-plugins-good", "gstreamer1.0-libav"]),
    ("office", "Office suite", &["libreoffice"]),
    ("printing", "Printing support", &["cups", "system-config-printer"]),
    ("fonts", "Extra fonts", &["fonts-noto", "fonts-noto-cjk", "fonts-noto-color-emoji"]),
    ("gaming", "Gaming helpers", &["steam-installer", "gamemode"]),
];

pub fn groups_json() -> serde_json::Value {
    serde_json::Value::Array(GROUPS.iter().map(|(id, label, pk)| serde_json::json!({ "id": id, "label": label, "packages": pk })).collect())
}

/// Expand `group:<id>` entries; plain names pass through; duplicates dropped.
pub fn expand(specs: &[String]) -> Res<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for s in specs {
        if let Some(id) = s.strip_prefix("group:") {
            let g = GROUPS.iter().find(|g| g.0 == id).ok_or_else(|| format!("unknown package group '{id}'"))?;
            for p in g.2 {
                if !out.iter().any(|o| o == p) {
                    out.push((*p).to_string());
                }
            }
        } else if !out.contains(s) {
            out.push(s.clone());
        }
    }
    Ok(out)
}

/// Packages the installer adds on its own because of hardware / advanced choices.
pub fn automatic(cfg: &InstallConfig, hw: &Hardware) -> Vec<String> {
    let mut v = Vec::new();
    if cfg.advanced.microcode {
        v.extend(hardware::recommended_packages(hw));
    }
    if cfg.advanced.ssh {
        v.push("openssh-server".into());
    }
    if cfg.advanced.firewall {
        v.push("ufw".into());
    }
    if cfg.encryption.enabled {
        v.push("cryptsetup".into());
        v.push("cryptsetup-initramfs".into());
    }
    v
}

/// `GRUB_CMDLINE_LINUX_DEFAULT="quiet splash"` + `extra` -> `"quiet splash extra"`.
pub fn append_cmdline(grub_default: &str, extra: &str) -> String {
    let extra = extra.trim();
    if extra.is_empty() {
        return grub_default.to_string();
    }
    let mut found = false;
    let mut out: Vec<String> = grub_default
        .lines()
        .map(|l| {
            if let Some(rest) = l.strip_prefix("GRUB_CMDLINE_LINUX_DEFAULT=") {
                found = true;
                let cur = rest.trim().trim_matches('"').trim_matches('\'').trim();
                let mut parts: Vec<&str> = cur.split_whitespace().collect();
                for p in extra.split_whitespace() {
                    if !parts.contains(&p) {
                        parts.push(p);
                    }
                }
                format!("GRUB_CMDLINE_LINUX_DEFAULT=\"{}\"", parts.join(" "))
            } else {
                l.to_string()
            }
        })
        .collect();
    if !found {
        out.push(format!("GRUB_CMDLINE_LINUX_DEFAULT=\"{extra}\""));
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

pub const LOCAL_REPO_MOUNT: &str = "/mnt/althyn-repo";

/// Where an offline repository lives: explicit config, else the live medium's pool.
pub fn offline_repo(cfg: &InstallConfig) -> Option<String> {
    if let Some(r) = &cfg.network.repo {
        return Some(r.clone());
    }
    ["/run/live/medium/pool", "/usr/lib/live/mount/medium/pool", "/cdrom/pool"].iter().find(|p| Path::new(p).is_dir()).map(|s| s.to_string())
}

pub struct PkgOutcome {
    pub installed: Vec<String>,
    pub failed: Vec<String>,
}

fn apt_env_args() -> Vec<&'static str> {
    vec!["-y", "-o", "Dpkg::Options::=--force-confdef", "-o", "Dpkg::Options::=--force-confold", "--no-install-recommends"]
}

/// Install `wanted` (user choices) and `auto` (hardware/advanced) into the target.
/// Failures of `auto` packages are only logged; failures of `wanted` become warnings.
pub fn install_packages(rn: &Runner, em: &Emitter, t: &Target, cfg: &InstallConfig, wanted: &[String], auto: &[String]) -> Res<PkgOutcome> {
    let mut outcome = PkgOutcome { installed: vec![], failed: vec![] };
    let mut all: Vec<(String, bool)> = wanted.iter().map(|p| (p.clone(), true)).collect();
    for a in auto {
        if !all.iter().any(|(p, _)| p == a) {
            all.push((a.clone(), false));
        }
    }
    if all.is_empty() {
        return Ok(outcome);
    }
    if !t.has_program("apt-get") && !rn.dry_run {
        for (p, req) in &all {
            if *req {
                em.emit(&Event::Warn { message: format!("{p} was not installed: the system image has no apt") });
            }
        }
        outcome.failed = all.into_iter().map(|(p, _)| p).collect();
        return Ok(outcome);
    }

    // Source of packages
    let repo = if cfg.network.offline { offline_repo(cfg) } else { None };
    let mut apt_prefix: Vec<String> = vec![];
    let mut mounted_repo: Option<String> = None;
    let mut resolv_backup: Option<String> = None;
    if cfg.network.offline {
        match repo {
            Some(r) if Path::new(&r).is_dir() || rn.dry_run => {
                let dest = t.path(LOCAL_REPO_MOUNT);
                if !rn.dry_run {
                    std::fs::create_dir_all(&dest).map_err(|e| format!("mkdir {}: {e}", dest.display()))?;
                }
                rn.run("mount", &["--bind", "-o", "ro", &r, &dest.to_string_lossy()]).or_else(|_| rn.run("mount", &["--bind", &r, &dest.to_string_lossy()]))?;
                mounted_repo = Some(dest.to_string_lossy().into_owned());
                t.write(rn, "/etc/apt/althyn-offline.list", &format!("deb [trusted=yes] file:{LOCAL_REPO_MOUNT} ./\n"), 0o644)?;
                apt_prefix = vec!["-o".into(), "Dir::Etc::sourcelist=/etc/apt/althyn-offline.list".into(), "-o".into(), "Dir::Etc::sourceparts=-".into(), "-o".into(), "APT::Get::List-Cleanup=0".into()];
            }
            _ => {
                for (p, req) in &all {
                    if *req {
                        em.emit(&Event::Warn { message: format!("{p} was not installed: offline mode and no local package repository was found") });
                    }
                }
                outcome.failed = all.into_iter().map(|(p, _)| p).collect();
                return Ok(outcome);
            }
        }
    } else if !rn.dry_run {
        // DNS inside the chroot: /etc/resolv.conf is usually a dangling symlink there.
        let rc = t.path("/etc/resolv.conf");
        resolv_backup = Some(std::fs::read_link(&rc).map(|l| format!("link:{}", l.display())).unwrap_or_else(|_| format!("file:{}", std::fs::read_to_string(&rc).unwrap_or_default())));
        let _ = std::fs::remove_file(&rc);
        let host = std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
        let _ = std::fs::write(&rc, host);
    }

    let result = (|| -> Res<()> {
        let mut upd: Vec<&str> = vec![];
        let pre: Vec<&str> = apt_prefix.iter().map(|s| s.as_str()).collect();
        upd.extend(&pre);
        upd.push("update");
        if !t.exec_soft(rn, "apt-get", &upd) && !cfg.network.offline {
            rn.log("  apt update failed (no network?)");
        }
        let names: Vec<&str> = all.iter().map(|(p, _)| p.as_str()).collect();
        let mut a: Vec<&str> = pre.clone();
        a.push("install");
        a.extend(apt_env_args());
        a.extend(&names);
        if t.exec(rn, "apt-get", &a).is_ok() {
            outcome.installed = all.iter().map(|(p, _)| p.clone()).collect();
            return Ok(());
        }
        // One package at a time so a single missing name does not cost the others.
        for (p, req) in &all {
            let mut a: Vec<&str> = pre.clone();
            a.push("install");
            a.extend(apt_env_args());
            a.push(p.as_str());
            if t.exec(rn, "apt-get", &a).is_ok() {
                outcome.installed.push(p.clone());
            } else {
                outcome.failed.push(p.clone());
                if *req {
                    em.emit(&Event::Warn { message: format!("{p} could not be installed{}", if cfg.network.offline { " from the offline repository" } else { " (no network or unknown package)" }) });
                } else {
                    rn.log(format!("  optional package {p} skipped"));
                }
            }
        }
        Ok(())
    })();

    // Restore the target exactly as the image had it.
    t.exec_soft(rn, "apt-get", &["clean"]);
    if let Some(m) = mounted_repo {
        if !rn.run_soft("umount", &[&m]) {
            rn.run_soft("umount", &["-l", &m]);
        }
        if !rn.dry_run {
            let _ = std::fs::remove_dir(&m);
            let _ = std::fs::remove_file(t.path("/etc/apt/althyn-offline.list"));
        }
    }
    if let Some(b) = resolv_backup {
        let rc = t.path("/etc/resolv.conf");
        let _ = std::fs::remove_file(&rc);
        if let Some(l) = b.strip_prefix("link:") {
            let _ = std::os::unix::fs::symlink(l, &rc);
        } else if let Some(c) = b.strip_prefix("file:") {
            let _ = std::fs::write(&rc, c);
        }
    }
    result?;
    Ok(outcome)
}

/// Services / settings for the "advanced" choices (after packages are in).
pub fn apply_advanced(rn: &Runner, t: &Target, cfg: &InstallConfig) -> Res<()> {
    if cfg.advanced.ssh && (t.exists("/lib/systemd/system/ssh.service") || t.exists("/usr/lib/systemd/system/ssh.service")) {
        t.exec_soft(rn, "systemctl", &["enable", "ssh"]);
    }
    if cfg.advanced.firewall && t.exists("/etc/ufw/ufw.conf") {
        let c = super::jobs::set_shell_var(&t.read("/etc/ufw/ufw.conf"), "ENABLED", "yes");
        t.write(rn, "/etc/ufw/ufw.conf", &c, 0o644)?;
        t.exec_soft(rn, "systemctl", &["enable", "ufw"]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::installer::hardware::{Cpu, NetAdapter};

    #[test]
    fn groups_expand() {
        let v = expand(&["group:development".into(), "htop".into(), "git".into(), "htop".into()]).unwrap();
        assert!(v.contains(&"build-essential".to_string()));
        assert_eq!(v.iter().filter(|p| *p == "git").count(), 1);
        assert_eq!(v.iter().filter(|p| *p == "htop").count(), 1);
        assert!(expand(&["group:nope".into()]).is_err());
    }

    #[test]
    fn cmdline_append() {
        let c = "GRUB_TIMEOUT=5\nGRUB_CMDLINE_LINUX_DEFAULT=\"quiet splash\"\n";
        let r = append_cmdline(c, "mitigations=off quiet");
        assert!(r.contains("GRUB_CMDLINE_LINUX_DEFAULT=\"quiet splash mitigations=off\""));
        assert!(r.contains("GRUB_TIMEOUT=5"));
        assert!(append_cmdline("A=1\n", "nomodeset").ends_with("GRUB_CMDLINE_LINUX_DEFAULT=\"nomodeset\"\n"));
        assert_eq!(append_cmdline(c, "  "), c);
    }

    #[test]
    fn automatic_packages() {
        let cfg: InstallConfig = serde_json::from_str(r#"{"partitioning":{"mode":"erase","disk":"/dev/sda"},"encryption":{"enabled":true,"passphrase":"longenough"},"advanced":{"ssh":true}}"#).unwrap();
        let hw = Hardware { cpu: Cpu { vendor: "intel".into(), ..Default::default() }, network: vec![NetAdapter { kind: "wifi".into(), ..Default::default() }], ..Default::default() };
        let a = automatic(&cfg, &hw);
        for p in ["intel-microcode", "wpasupplicant", "openssh-server", "cryptsetup-initramfs"] {
            assert!(a.contains(&p.to_string()), "{p}");
        }
        assert!(!a.contains(&"ufw".to_string()));
    }
}
