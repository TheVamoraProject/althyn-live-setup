//! Detects which operating systems live on a disk, so "install alongside" can
//! show them. Detection is layered: partition type GUID / filesystem first
//! (no I/O), then a short read-only mount to look for `Windows/System32`,
//! `/etc/os-release` or the boot entries on the EFI system partition.

use super::disks::{Disk, Partition};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct OsTag {
    /// "windows" | "macos" | "linux" | "data" | "system" | "swap"
    pub family: String,
    /// Human text: "Windows", "Ubuntu 24.04 LTS", "EFI boot files: Windows, Ubuntu".
    pub name: String,
    /// true when this partition holds an installed OS (not just data or boot files).
    pub is_os: bool,
}

fn tag(family: &str, name: &str, is_os: bool) -> OsTag {
    OsTag { family: family.into(), name: name.into(), is_os }
}

const GUID_WIN_DATA: &str = "ebd0a0a2-b9e5-4433-87c0-68b6b72699c7";
const GUID_WIN_RECOVERY: &str = "de94bba4-06d1-4d40-a16a-bfd50179d6ac";
const GUID_WIN_MSR: &str = "e3c9e316-0b5c-4db8-817d-f92df00215ae";
const GUID_APPLE: &[&str] = &[
    "7c3457ef-0000-11aa-aa11-00306543ecac", // APFS
    "48465300-0000-11aa-aa11-00306543ecac", // HFS+
    "426f6f74-0000-11aa-aa11-00306543ecac", // Apple boot / recovery
    "53746f72-6167-11aa-aa11-00306543ecac", // Core Storage
    "52414944-0000-11aa-aa11-00306543ecac", // Apple RAID
];

/// Classification from metadata alone. `None` means "needs a look inside".
pub fn classify_meta(p: &Partition) -> Option<OsTag> {
    let pt = p.parttype.to_ascii_lowercase();
    let fs = p.fstype.to_ascii_lowercase();
    if fs == "swap" {
        return Some(tag("swap", "Linux swap", false));
    }
    if pt == GUID_WIN_MSR {
        return Some(tag("system", "Windows reserved", false));
    }
    if pt == GUID_WIN_RECOVERY {
        return Some(tag("system", "Windows recovery", false));
    }
    if GUID_APPLE.contains(&pt.as_str()) || fs == "apfs" || fs == "hfsplus" || fs == "hfs" {
        return Some(if pt == "426f6f74-0000-11aa-aa11-00306543ecac" {
            tag("system", "macOS recovery", false)
        } else {
            tag("macos", "macOS", true)
        });
    }
    if fs == "bitlocker" {
        return Some(tag("windows", "Windows (BitLocker)", true));
    }
    if fs == "crypto_luks" {
        return Some(tag("linux", "Encrypted Linux (LUKS)", true));
    }
    if fs == "iso9660" || fs == "udf" {
        return Some(tag("data", "Installation medium", false));
    }
    if p.is_bios_grub() {
        return Some(tag("system", "BIOS boot", false));
    }
    None
}

/// `PRETTY_NAME` (or NAME + VERSION) from an os-release file.
pub fn parse_os_release(text: &str) -> Option<String> {
    let mut pretty = None;
    let mut name = None;
    let mut ver = None;
    for l in text.lines() {
        let Some((k, v)) = l.split_once('=') else { continue };
        let v = v.trim().trim_matches('"').trim_matches('\'').to_string();
        match k.trim() {
            "PRETTY_NAME" => pretty = Some(v),
            "NAME" => name = Some(v),
            "VERSION" => ver = Some(v),
            _ => {}
        }
    }
    pretty.filter(|s| !s.is_empty()).or_else(|| name.map(|n| match ver {
        Some(v) if !v.is_empty() => format!("{n} {v}"),
        _ => n,
    }))
}

/// Friendly names for the vendor directories found under `EFI/` on an ESP.
pub fn esp_oses(dirs: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for d in dirs {
        let l = d.to_ascii_lowercase();
        let n = match l.as_str() {
            "microsoft" => "Windows",
            "apple" => "macOS",
            "boot" | "tools" | "systemd" => continue,
            "ubuntu" => "Ubuntu",
            "debian" => "Debian",
            "fedora" => "Fedora",
            "arch" | "archlinux" | "arch_grub" => "Arch Linux",
            "opensuse" | "suse" => "openSUSE",
            "linuxmint" | "mint" => "Linux Mint",
            "pop_os" | "pop" => "Pop!_OS",
            "manjaro" => "Manjaro",
            "endeavouros" => "EndeavourOS",
            "zorin" => "Zorin OS",
            "elementary" => "elementary OS",
            "almalinux" | "rocky" | "centos" | "redhat" => "Red Hat family",
            "nixos" => "NixOS",
            "vamora" | "althyn" | "vamoraos" => "VamoraOS",
            "grub" | "refind" => continue,
            _ => d.as_str(),
        };
        if !out.iter().any(|x| x == n) {
            out.push(n.to_string());
        }
    }
    out
}

fn has_dir_ci(dir: &Path, name: &str) -> bool {
    std::fs::read_dir(dir)
        .map(|rd| rd.flatten().any(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name)))
        .unwrap_or(false)
}

fn child_ci(dir: &Path, name: &str) -> Option<std::path::PathBuf> {
    std::fs::read_dir(dir).ok()?.flatten().find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name)).map(|e| e.path())
}

/// Look inside a mounted filesystem.
pub fn inspect_tree(root: &Path, p: &Partition) -> Option<OsTag> {
    let fs = p.fstype.to_ascii_lowercase();
    if p.is_esp() || (fs == "vfat" && has_dir_ci(root, "EFI")) {
        let efi = child_ci(root, "EFI")?;
        let dirs: Vec<String> = std::fs::read_dir(efi).ok()?.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        let found = esp_oses(&dirs);
        let name = if found.is_empty() { "EFI system partition".to_string() } else { format!("EFI boot files: {}", found.join(", ")) };
        return Some(tag("system", &name, false));
    }
    if matches!(fs.as_str(), "ntfs" | "ntfs3") {
        if child_ci(root, "Windows").map(|w| has_dir_ci(&w, "System32")).unwrap_or(false) {
            return Some(tag("windows", "Windows", true));
        }
        return Some(tag("data", "NTFS data", false));
    }
    if matches!(fs.as_str(), "ext2" | "ext3" | "ext4" | "btrfs" | "xfs" | "f2fs" | "jfs" | "reiserfs") {
        for rel in ["etc/os-release", "usr/lib/os-release", "@/etc/os-release", "@root/etc/os-release", "root/etc/os-release"] {
            if let Ok(t) = std::fs::read_to_string(root.join(rel)) {
                if let Some(n) = parse_os_release(&t) {
                    return Some(tag("linux", &n, true));
                }
            }
        }
        if has_dir_ci(root, "boot") && has_dir_ci(root, "etc") {
            return Some(tag("linux", "Linux", true));
        }
        return Some(tag("data", &format!("{fs} data"), false));
    }
    None
}

fn mount_options(fs: &str) -> &'static str {
    match fs {
        "ext2" | "ext3" | "ext4" => "ro,noload,nosuid,nodev,noexec",
        "xfs" => "ro,norecovery,nosuid,nodev,noexec",
        _ => "ro,nosuid,nodev,noexec",
    }
}

/// Mount read-only somewhere private, run `f`, always unmount.
fn with_ro_mount<T>(p: &Partition, f: impl FnOnce(&Path) -> T) -> Option<T> {
    let fs = p.fstype.to_ascii_lowercase();
    let dir = std::env::temp_dir().join(format!("althyn-osprobe-{}-{}", std::process::id(), p.number));
    std::fs::create_dir_all(&dir).ok()?;
    let types: Vec<&str> = match fs.as_str() {
        "ntfs" | "ntfs3" => vec!["ntfs3", "ntfs-3g", "ntfs"],
        other => vec![other],
    };
    let mut mounted = false;
    for t in types {
        let ok = Command::new("timeout")
            .args(["15", "mount", "-o", mount_options(&fs), "-t", t, &p.path, &dir.to_string_lossy()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            mounted = true;
            break;
        }
    }
    if !mounted {
        let _ = std::fs::remove_dir(&dir);
        return None;
    }
    let r = f(&dir);
    for _ in 0..3 {
        if Command::new("umount").arg(&dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let _ = std::fs::remove_dir(&dir);
    Some(r)
}

/// Fill `Partition::os` for every partition of every disk.
pub fn annotate(disks: &mut [Disk]) {
    let mount_ok = std::env::var("ALTHYN_NO_OS_MOUNT").map(|v| v != "1").unwrap_or(true);
    for d in disks.iter_mut() {
        if d.is_live_medium {
            continue;
        }
        for p in d.partitions.iter_mut() {
            if p.kind == "extended" {
                continue;
            }
            let meta = classify_meta(p);
            if meta.is_some() {
                p.os = meta;
                continue;
            }
            let hint = if p.parttype.eq_ignore_ascii_case(GUID_WIN_DATA) && p.fstype.eq_ignore_ascii_case("ntfs") { Some("windows") } else { None };
            let looked = if mount_ok && !p.in_use() && !p.fstype.is_empty() { with_ro_mount(p, |root| inspect_tree(root, p)).flatten() } else { None };
            p.os = looked.or_else(|| match (p.fstype.to_ascii_lowercase().as_str(), hint) {
                ("ntfs", Some(_)) => Some(tag("windows", "Windows (or data)", false)),
                ("ntfs", _) => Some(tag("data", "NTFS data", false)),
                ("vfat" | "exfat", _) if p.is_esp() => Some(tag("system", "EFI system partition", false)),
                ("vfat" | "exfat", _) => Some(tag("data", "Data", false)),
                ("ext2" | "ext3" | "ext4" | "btrfs" | "xfs" | "f2fs", _) => Some(tag("linux", "Linux", true)),
                _ => None,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(parttype: &str, fs: &str) -> Partition {
        Partition {
            path: "/dev/sda2".into(), number: 2, start: 0, end: 1 << 30, size: 1 << 30, fstype: fs.into(), label: String::new(), uuid: String::new(),
            mountpoints: vec![], parttype: parttype.into(), flags: vec![], kind: "primary".into(), min_size: None, used: None, os: None,
        }
    }

    #[test]
    fn metadata_classification() {
        assert_eq!(classify_meta(&part(GUID_WIN_RECOVERY, "ntfs")).unwrap().name, "Windows recovery");
        assert_eq!(classify_meta(&part(GUID_WIN_MSR, "")).unwrap().family, "system");
        let a = classify_meta(&part("7c3457ef-0000-11aa-aa11-00306543ecac", "apfs")).unwrap();
        assert!(a.is_os && a.family == "macos");
        assert_eq!(classify_meta(&part("0657fd6d-a4ab-43c4-84e5-0933c84b4f4f", "swap")).unwrap().family, "swap");
        assert!(classify_meta(&part(GUID_WIN_DATA, "ntfs")).is_none());
        assert_eq!(classify_meta(&part("", "BitLocker")).unwrap().family, "windows");
    }

    #[test]
    fn os_release_parsing() {
        assert_eq!(parse_os_release("NAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\n").unwrap(), "Ubuntu 24.04.1 LTS");
        assert_eq!(parse_os_release("NAME=Arch Linux\n").unwrap(), "Arch Linux");
        assert_eq!(parse_os_release("NAME=Foo\nVERSION=\"3\"\n").unwrap(), "Foo 3");
        assert!(parse_os_release("junk").is_none());
    }

    #[test]
    fn esp_vendor_dirs() {
        let d: Vec<String> = ["BOOT", "Microsoft", "ubuntu", "Boot", "Apple", "weird"].iter().map(|s| s.to_string()).collect();
        assert_eq!(esp_oses(&d), vec!["Windows", "Ubuntu", "macOS", "weird"]);
    }

    #[test]
    fn tree_inspection() {
        let t = std::env::temp_dir().join(format!("osd-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        std::fs::create_dir_all(t.join("windows/System32")).unwrap();
        let w = inspect_tree(&t, &part(GUID_WIN_DATA, "ntfs")).unwrap();
        assert!(w.is_os && w.family == "windows");
        let _ = std::fs::remove_dir_all(&t);
        std::fs::create_dir_all(t.join("etc")).unwrap();
        std::fs::write(t.join("etc/os-release"), "PRETTY_NAME=\"Debian GNU/Linux 13\"\n").unwrap();
        let l = inspect_tree(&t, &part("", "ext4")).unwrap();
        assert_eq!(l.name, "Debian GNU/Linux 13");
        let _ = std::fs::remove_dir_all(&t);
        std::fs::create_dir_all(t.join("EFI/Microsoft")).unwrap();
        std::fs::create_dir_all(t.join("EFI/BOOT")).unwrap();
        let mut e = part("c12a7328-f81f-11d2-ba4b-00a0c93ec93b", "vfat");
        e.flags = vec!["esp".into()];
        assert_eq!(inspect_tree(&t, &e).unwrap().name, "EFI boot files: Windows");
        let _ = std::fs::remove_dir_all(&t);
    }
}
