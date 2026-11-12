//! Pre-flight validation: everything we can know before touching a disk.
//! Errors block the installation; warnings are shown on the summary page.

use super::config::{FsType, InstallConfig};
use super::disks::{Disk, GIB, MIB};
use super::hardware::Hardware;
use super::layout::{BootTarget, Plan, Src};
use super::sys::Facts;
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Serialize, Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

impl Report {
    pub fn err(&mut self, s: impl Into<String>) {
        self.errors.push(s.into());
    }
    pub fn warn(&mut self, s: impl Into<String>) {
        self.warnings.push(s.into());
    }
    pub fn merge(&mut self, o: Report) {
        self.errors.extend(o.errors);
        self.warnings.extend(o.warnings);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A directory tree (already-mounted live image, test image).
    Dir(PathBuf),
    /// A squashfs file that has to be mounted first.
    Squash(PathBuf),
    Unknown,
}

/// Where the system image lives, without mounting anything.
pub fn locate_source(cfg: &InstallConfig) -> Source {
    if let Some(s) = cfg.source.clone().or_else(|| std::env::var("ALTHYN_SOURCE").ok()) {
        let p = PathBuf::from(s);
        return if p.is_dir() { Source::Dir(p) } else if p.is_file() { Source::Squash(p) } else { Source::Unknown };
    }
    for d in ["/run/live/rootfs", "/usr/lib/live/mount/rootfs", "/lib/live/mount/rootfs"] {
        if let Ok(rd) = std::fs::read_dir(d) {
            let mut names: Vec<_> = rd.flatten().map(|e| e.path()).collect();
            names.sort();
            if let Some(p) = names.iter().find(|p| p.file_name().map(|n| n == "filesystem.squashfs").unwrap_or(false)).or(names.first()) {
                return Source::Dir(p.clone());
            }
        }
    }
    for f in ["/run/live/medium/live/filesystem.squashfs", "/usr/lib/live/mount/medium/live/filesystem.squashfs", "/lib/live/mount/medium/live/filesystem.squashfs", "/cdrom/live/filesystem.squashfs"] {
        if Path::new(f).is_file() {
            return Source::Squash(PathBuf::from(f));
        }
    }
    Source::Unknown
}

/// Sum of file sizes under `p` (not crossing into /proc, /sys, /dev, /run, /tmp).
pub fn dir_size(p: &Path) -> u64 {
    fn walk(p: &Path, top: bool) -> u64 {
        let Ok(rd) = std::fs::read_dir(p) else { return 0 };
        let mut n = 0;
        for e in rd.flatten() {
            let name = e.file_name();
            if top && ["proc", "sys", "dev", "run", "tmp"].iter().any(|x| name == *x) {
                continue;
            }
            let Ok(md) = std::fs::symlink_metadata(e.path()) else { continue };
            if md.is_dir() {
                n += walk(&e.path(), false);
            } else {
                n += md.len();
            }
        }
        n
    }
    walk(p, true)
}

pub fn estimated_image_bytes(src: &Source) -> Option<u64> {
    match src {
        Source::Dir(p) => Some(dir_size(p)),
        // squashfs (xz) typically expands 2.5-3x
        Source::Squash(f) => std::fs::metadata(f).ok().map(|m| m.len() * 3),
        Source::Unknown => None,
    }
}

/// Space the new root needs: the image, 10% filesystem overhead, and room for
/// initramfs, packages and logs.
pub fn required_root_bytes(image: u64) -> u64 {
    image + image / 10 + 2 * GIB
}

pub fn which(prog: &str) -> bool {
    let mut dirs: Vec<PathBuf> = std::env::var("PATH").unwrap_or_default().split(':').map(PathBuf::from).collect();
    dirs.extend(["/usr/sbin", "/sbin", "/usr/bin", "/bin"].iter().map(PathBuf::from));
    dirs.iter().any(|d| d.join(prog).is_file())
}

/// Size of the partition that will hold `/`.
pub fn root_capacity(plan: &Plan, disks: &[Disk]) -> Option<u64> {
    let e = plan.entries.iter().find(|e| e.mountpoint.as_deref() == Some("/"))?;
    let raw = match &e.src {
        Src::New(i) => plan.create.get(*i)?.size,
        Src::Existing(d) => disks.iter().find_map(|k| k.partition(d)).map(|p| p.size)?,
    };
    // LUKS2 header
    Some(if e.crypt.is_some() { raw.saturating_sub(16 * MIB) } else { raw })
}

pub fn check_tools(cfg: &InstallConfig, plan: &Plan, facts: &Facts) -> Report {
    let mut r = Report::default();
    let mut need: Vec<(&str, &str)> = vec![("sfdisk", "fdisk"), ("wipefs", "util-linux"), ("rsync", "rsync"), ("blkid", "util-linux"), ("chroot", "coreutils")];
    for e in plan.entries.iter().filter(|e| e.format) {
        match e.fs.unwrap_or(FsType::Ext4) {
            FsType::Ext4 => need.push(("mkfs.ext4", "e2fsprogs")),
            FsType::Btrfs => need.push(("mkfs.btrfs", "btrfs-progs")),
            FsType::Xfs => need.push(("mkfs.xfs", "xfsprogs")),
            FsType::Vfat => need.push(("mkfs.fat", "dosfstools")),
            FsType::Swap => need.push(("mkswap", "util-linux")),
        }
    }
    if plan.entries.iter().any(|e| e.crypt.is_some()) {
        need.push(("cryptsetup", "cryptsetup"));
    }
    if let Some(sh) = &plan.shrink {
        match sh.fstype.as_str() {
            "ntfs" => need.push(("ntfsresize", "ntfs-3g")),
            _ => {
                need.push(("resize2fs", "e2fsprogs"));
                need.push(("e2fsck", "e2fsprogs"));
            }
        }
    }
    need.sort();
    need.dedup();
    for (bin, pkg) in need {
        if !which(bin) {
            r.err(format!("the live system lacks '{bin}' (package {pkg}) which this installation needs"));
        }
    }
    if facts.efi && !cfg.network.offline && !which("efibootmgr") {
        r.warn("efibootmgr is missing in the live system: the boot entry cannot be checked");
    }
    r
}

fn globs(dir: &Path, prefix: &str) -> bool {
    std::fs::read_dir(dir).map(|rd| rd.flatten().any(|e| e.file_name().to_string_lossy().starts_with(prefix))).unwrap_or(false)
}

fn has_any(root: &Path, rels: &[&str]) -> bool {
    rels.iter().any(|r| root.join(r.trim_start_matches('/')).exists())
}

pub fn pkg_installed(root: &Path, name: &str) -> bool {
    let st = std::fs::read_to_string(root.join("var/lib/dpkg/status")).unwrap_or_default();
    st.split("\n\n").any(|blk| blk.lines().any(|l| l == format!("Package: {name}")) && blk.contains("Status: install ok installed"))
}

/// Entries of `/etc/althyn/components` in the image: `path <abs>` or `pkg <name>`.
pub fn check_components(root: &Path, r: &mut Report) {
    let f = root.join("etc/althyn/components");
    let Ok(text) = std::fs::read_to_string(&f) else {
        r.warn("the image has no /etc/althyn/components list, so Althyn and VamoraSys cannot be verified");
        return;
    };
    for l in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        match l.split_once(char::is_whitespace) {
            Some(("path", p)) if !root.join(p.trim().trim_start_matches('/')).exists() => r.err(format!("required component missing from the image: {}", p.trim())),
            Some(("pkg", n)) if !pkg_installed(root, n.trim()) => r.err(format!("required package missing from the image: {}", n.trim())),
            Some(("path", _)) | Some(("pkg", _)) => {}
            _ => r.warn(format!("unknown line in the components list: {l}")),
        }
    }
}

/// Checks on the (unpacked or mounted) system image at `root`.
pub fn check_image(root: &Path, cfg: &InstallConfig, plan: &Plan, facts: &Facts) -> Report {
    let mut r = Report::default();
    if !globs(&root.join("boot"), "vmlinuz-") && !has_any(root, &["vmlinuz"]) {
        r.err("the image contains no kernel (/boot/vmlinuz-*)");
    }
    if !globs(&root.join("boot"), "initrd.img-") && !has_any(root, &["initrd.img"]) {
        r.err("the image contains no initramfs (/boot/initrd.img-*)");
    }
    for b in ["update-initramfs", "grub-install", "update-grub"] {
        if !["usr/sbin", "usr/bin", "sbin", "bin"].iter().any(|d| root.join(d).join(b).exists()) {
            r.err(format!("the image lacks '{b}'"));
        }
    }
    match &plan.boot {
        BootTarget::Efi => match facts.grub_efi_target() {
            Ok(t) if !root.join("usr/lib/grub").join(t).is_dir() => r.err(format!("the image lacks GRUB's {t} modules (package grub-efi-*-bin)")),
            Err(e) => r.err(e),
            _ => {}
        },
        BootTarget::Bios { .. } if !root.join("usr/lib/grub/i386-pc").is_dir() => r.err("the image lacks GRUB's i386-pc modules (package grub-pc-bin)"),
        _ => {}
    }
    if plan.encrypted {
        let have = root.join("usr/share/initramfs-tools/hooks/cryptroot").exists();
        if !have {
            let msg = "the image lacks cryptsetup-initramfs, which an encrypted installation needs";
            if cfg.network.offline && super::packages::offline_repo(cfg).is_none() {
                r.err(msg);
            } else {
                r.warn(format!("{msg}; it will be installed from the package source"));
            }
        }
    }
    if plan.other_os && !["usr/bin/os-prober", "usr/sbin/os-prober"].iter().any(|p| root.join(p).exists()) {
        r.warn("os-prober is missing in the image: other operating systems will not appear in the boot menu");
    }
    if plan.entries.iter().any(|e| e.fs == Some(FsType::Btrfs) || e.existing_fstype == "btrfs") && !has_any(root, &["usr/bin/btrfs", "bin/btrfs", "sbin/btrfs", "usr/sbin/btrfs"]) {
        r.warn("btrfs-progs is missing in the image (the system boots, but has no btrfs tools)");
    }
    let sess = &cfg.session;
    let sess_ok = ["usr/share/wayland-sessions", "usr/share/xsessions"].iter().any(|d| root.join(d).join(format!("{sess}.desktop")).exists());
    if !sess_ok {
        let msg = format!("the session '{sess}' is not installed (no {sess}.desktop)");
        if cfg.install_type == super::config::InstallType::Oem || cfg.user.as_ref().map(|u| u.autologin).unwrap_or(false) {
            r.err(msg);
        } else {
            r.warn(msg);
        }
    }
    check_components(root, &mut r);
    r
}

/// Everything checkable before the first byte is written.
pub fn preflight(cfg: &InstallConfig, facts: &Facts, plan: &Plan, disks: &[Disk], hw: &Hardware) -> Report {
    let mut r = Report::default();
    r.warnings.extend(plan.warnings.iter().cloned());
    r.merge(check_tools(cfg, plan, facts));

    // Firmware / bootloader compatibility
    if facts.efi {
        if hw.firmware.efi_bits == Some(32) && facts.arch == "x86_64" {
            r.err("this computer has 32-bit UEFI firmware, which this image cannot boot (GRUB i386-efi is not included)");
        }
        if !plan.entries.iter().any(|e| e.mountpoint.as_deref() == Some("/boot/efi")) {
            r.err("UEFI boot needs an EFI system partition mounted at /boot/efi");
        }
        for e in &plan.entries {
            if e.mountpoint.as_deref() == Some("/boot/efi") && !e.format {
                if let Src::Existing(d) = &e.src {
                    if let Some(p) = disks.iter().find_map(|k| k.partition(d)) {
                        if p.size < 100 * MIB {
                            r.warn(format!("the EFI partition {d} is small ({} MiB); updates may not fit", p.size / MIB));
                        }
                    }
                }
            }
        }
        if hw.firmware.secure_boot == Some(true) {
            r.warn("Secure Boot is enabled: the new system boots only if the image ships signed GRUB/shim; otherwise disable Secure Boot");
        }
    } else if matches!(plan.boot, BootTarget::Efi) {
        r.err("the layout expects UEFI but this computer booted in legacy BIOS mode");
    }

    // Space
    let src = locate_source(cfg);
    match estimated_image_bytes(&src) {
        None => r.err("cannot find the system image (filesystem.squashfs); is this a live session?"),
        Some(img) => {
            let need = required_root_bytes(img);
            match root_capacity(plan, disks) {
                Some(have) if have < need => r.err(format!(
                    "the root partition is too small: it needs {:.1} GiB for this system, the layout gives {:.1} GiB",
                    need as f64 / GIB as f64,
                    have as f64 / GIB as f64
                )),
                None => r.err("the layout has no root partition"),
                _ => {}
            }
        }
    }
    if let Source::Dir(p) = &src {
        r.merge(check_image(p, cfg, plan, facts));
    } else if matches!(src, Source::Squash(_)) {
        r.warn("the system image is checked once it is unpacked");
    }

    // Packages / network
    let wants = !cfg.packages.is_empty();
    if cfg.network.offline && wants && super::packages::offline_repo(cfg).is_none() {
        r.warn("offline mode without a package repository: the extra packages you chose cannot be installed");
    }
    if cfg.encryption.enabled && cfg.swap.hibernate {
        r.warn("hibernation does not work with an encrypted swap");
    }
    if hw.ram > 0 && hw.ram < GIB && !plan.entries.iter().any(|e| e.mountpoint.as_deref() == Some("swap")) {
        r.warn("this computer has less than 1 GiB of RAM and the layout has no swap");
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::installer::layout::{Entry, NewPart, Role};

    fn facts(efi: bool) -> Facts {
        Facts { efi, arch: "x86_64".into(), ram_bytes: 8 * GIB }
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("althyn-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn cfg() -> InstallConfig {
        serde_json::from_str(r#"{"partitioning":{"mode":"erase","disk":"/dev/sda"},"user":{"username":"a","password":"b"}}"#).unwrap()
    }

    fn plan(boot: BootTarget, encrypted: bool) -> Plan {
        Plan {
            disk: Some("/dev/sda".into()),
            new_table: None,
            shrink: None,
            create: vec![NewPart { role: Role::Root, start: MIB, size: 30 * GIB }],
            entries: vec![Entry { src: Src::New(0), mountpoint: Some("/".into()), fs: Some(FsType::Ext4), format: true, existing_fstype: String::new(), crypt: None }],
            boot,
            swap_size: 0,
            swap_skipped: false,
            other_os: false,
            summary: vec![],
            warnings: vec![],
            encrypted,
        }
    }

    fn mkfile(root: &Path, rel: &str, c: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, c).unwrap();
    }

    fn good_image(root: &Path) {
        for f in ["boot/vmlinuz-6.1", "boot/initrd.img-6.1", "usr/sbin/update-initramfs", "usr/sbin/grub-install", "usr/sbin/update-grub", "usr/share/xsessions/vamora.desktop"] {
            mkfile(root, f, "x");
        }
        std::fs::create_dir_all(root.join("usr/lib/grub/i386-pc")).unwrap();
    }

    #[test]
    fn image_checks() {
        let d = tmp("img");
        let r = check_image(&d, &cfg(), &plan(BootTarget::Bios { disk: "/dev/sda".into() }, false), &facts(false));
        assert!(r.errors.iter().any(|e| e.contains("kernel")));
        assert!(r.errors.iter().any(|e| e.contains("i386-pc")));
        good_image(&d);
        let r = check_image(&d, &cfg(), &plan(BootTarget::Bios { disk: "/dev/sda".into() }, false), &facts(false));
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        // no component list -> only a warning
        assert!(r.warnings.iter().any(|w| w.contains("components")));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn efi_needs_grub_efi_modules() {
        let d = tmp("efi");
        good_image(&d);
        let r = check_image(&d, &cfg(), &plan(BootTarget::Efi, false), &facts(true));
        assert!(r.errors.iter().any(|e| e.contains("x86_64-efi")));
        std::fs::create_dir_all(d.join("usr/lib/grub/x86_64-efi")).unwrap();
        assert!(check_image(&d, &cfg(), &plan(BootTarget::Efi, false), &facts(true)).errors.is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn component_manifest() {
        let d = tmp("comp");
        good_image(&d);
        mkfile(&d, "usr/bin/althyn-shell", "x");
        mkfile(&d, "var/lib/dpkg/status", "Package: vamorasys\nStatus: install ok installed\n\nPackage: half\nStatus: install ok half-configured\n");
        mkfile(&d, "etc/althyn/components", "# Althyn\npath /usr/bin/althyn-shell\npkg vamorasys\n");
        let mut r = Report::default();
        check_components(&d, &mut r);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        mkfile(&d, "etc/althyn/components", "path /usr/bin/missing\npkg half\npkg nothere\nbogus\n");
        let mut r = Report::default();
        check_components(&d, &mut r);
        assert_eq!(r.errors.len(), 3);
        assert_eq!(r.warnings.len(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn encrypted_image_needs_cryptsetup_initramfs() {
        let d = tmp("luks");
        good_image(&d);
        let p = plan(BootTarget::Bios { disk: "/dev/sda".into() }, true);
        let r = check_image(&d, &cfg(), &p, &facts(false));
        assert!(r.warnings.iter().any(|w| w.contains("cryptsetup-initramfs")));
        let mut off = cfg();
        off.network.offline = true;
        off.network.repo = None;
        let r = check_image(&d, &off, &p, &facts(false));
        // offline without repo: hard error (unless the live medium has a pool)
        if super::super::packages::offline_repo(&off).is_none() {
            assert!(r.errors.iter().any(|w| w.contains("cryptsetup-initramfs")));
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn space_estimates() {
        let d = tmp("size");
        mkfile(&d, "a", &"x".repeat(1000));
        mkfile(&d, "proc/skip", &"x".repeat(5000));
        assert_eq!(dir_size(&d), 1000);
        assert_eq!(required_root_bytes(10 * GIB), 10 * GIB + GIB + 2 * GIB);
        assert_eq!(estimated_image_bytes(&Source::Unknown), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn root_capacity_accounts_for_luks() {
        let mut p = plan(BootTarget::Efi, false);
        assert_eq!(root_capacity(&p, &[]), Some(30 * GIB));
        p.entries[0].crypt = Some("althyn-root".into());
        assert_eq!(root_capacity(&p, &[]), Some(30 * GIB - 16 * MIB));
    }

    #[test]
    fn preflight_rejects_small_root_and_32bit_efi() {
        let d = tmp("pre");
        good_image(&d);
        std::fs::create_dir_all(d.join("usr/lib/grub/x86_64-efi")).unwrap();
        mkfile(&d, "bigfile", &"x".repeat(1 << 20));
        let mut c = cfg();
        c.source = Some(d.to_string_lossy().into_owned());
        let mut p = plan(BootTarget::Efi, false);
        p.create[0].size = GIB; // far below image + 2 GiB
        let hw = Hardware { firmware: crate::installer::hardware::Firmware { efi_bits: Some(32), ..Default::default() }, ..Default::default() };
        let r = preflight(&c, &facts(true), &p, &[], &hw);
        assert!(r.errors.iter().any(|e| e.contains("too small")), "{:?}", r.errors);
        assert!(r.errors.iter().any(|e| e.contains("32-bit")));
        assert!(r.errors.iter().any(|e| e.contains("/boot/efi")));
        let _ = std::fs::remove_dir_all(&d);
    }
}
