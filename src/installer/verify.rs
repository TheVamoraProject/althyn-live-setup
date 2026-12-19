//! Post-installation verification: runs while the new system is still
//! mounted and decides whether the completion screen may be shown.

use super::config::{InstallConfig, InstallType};
use super::layout::{BootTarget, Plan};
use super::sys::{Runner, Target};
use super::validate::Report;
use std::path::Path;

pub const BOOT_LABEL: &str = "Althyn";

/// (spec, mountpoint, fstype) of every real line in an fstab.
pub fn parse_fstab(text: &str) -> Vec<(String, String, String)> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            Some((it.next()?.to_string(), it.next()?.to_string(), it.next()?.to_string()))
        })
        .collect()
}

/// True if a generated grub.cfg requests `splash` on any kernel line.
pub fn grub_cfg_has_splash(text: &str) -> bool {
    text.lines().any(|l| {
        let t = l.trim();
        t.starts_with("linux") && t.split_whitespace().any(|a| a == "splash")
    })
}

/// grub.cfg must contain a bootable entry that names the root device.
pub fn grub_cfg_problem(text: &str, root_ids: &[String]) -> Option<String> {
    if !text.contains("menuentry") {
        return Some("grub.cfg has no menu entries".into());
    }
    if !text.lines().any(|l| l.trim_start().starts_with("linux")) {
        return Some("grub.cfg has no kernel line".into());
    }
    if !text.lines().any(|l| l.trim_start().starts_with("initrd")) {
        return Some("grub.cfg has no initramfs line".into());
    }
    if !root_ids.is_empty() && !root_ids.iter().any(|id| !id.is_empty() && text.contains(id.as_str())) {
        return Some(format!("grub.cfg does not mention the root device ({})", root_ids.join(" / ")));
    }
    None
}

#[derive(Debug, PartialEq, Eq)]
pub struct EfiEntry {
    pub num: String,
    pub label: String,
}

/// Parse `efibootmgr` output: (entries, BootOrder).
pub fn parse_efibootmgr(text: &str) -> (Vec<EfiEntry>, Vec<String>) {
    let mut entries = Vec::new();
    let mut order = Vec::new();
    for l in text.lines() {
        if let Some(rest) = l.strip_prefix("BootOrder:") {
            order = rest.trim().split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        } else if let Some(rest) = l.strip_prefix("Boot") {
            let (num, tail) = rest.split_at(rest.find(|c: char| !c.is_ascii_hexdigit()).unwrap_or(rest.len()));
            if num.len() == 4 && !num.is_empty() {
                let tail = tail.trim_start_matches('*').trim();
                // "Label<TAB>PATH(...)" or just "Label"
                let label = tail.split('\t').next().unwrap_or("").trim().to_string();
                entries.push(EfiEntry { num: num.to_string(), label });
            }
        }
    }
    (entries, order)
}

pub fn mbr_has_grub(sector0: &[u8]) -> bool {
    sector0.len() >= 440 && sector0[..440].windows(4).any(|w| w == b"GRUB")
}

fn efi_nvram_usable() -> bool {
    Path::new("/sys/firmware/efi/efivars").exists() && crate::installer::validate::which("efibootmgr")
}

/// Remove earlier entries with our label so the fresh `grub-install` entry is the only one.
pub fn remove_own_boot_entries(rn: &Runner) {
    if !efi_nvram_usable() {
        return;
    }
    if let Ok(out) = rn.query("efibootmgr", &[]) {
        for e in parse_efibootmgr(&out).0.into_iter().filter(|e| e.label == BOOT_LABEL) {
            rn.run_soft("efibootmgr", &["-B", "-b", &e.num]);
        }
    }
}

/// Make sure our entry exists and is first in BootOrder. Returns a warning when it cannot.
pub fn ensure_boot_order(rn: &Runner) -> Option<String> {
    if !efi_nvram_usable() {
        return Some("the firmware boot entry could not be checked (no access to EFI variables here)".into());
    }
    let out = rn.query("efibootmgr", &[]).ok()?;
    let (entries, order) = parse_efibootmgr(&out);
    let ours: Vec<&EfiEntry> = entries.iter().filter(|e| e.label == BOOT_LABEL).collect();
    let Some(mine) = ours.last() else {
        return Some("no 'Althyn' entry was found in the firmware boot menu (the fallback path is used)".into());
    };
    if order.first().map(|f| f != &mine.num).unwrap_or(true) {
        let mut new: Vec<String> = vec![mine.num.clone()];
        new.extend(order.into_iter().filter(|o| o != &mine.num));
        rn.run_soft("efibootmgr", &["-o", &new.join(",")]);
    }
    None
}

fn read_sector0(disk: &str) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut b = vec![0u8; 512];
    std::fs::File::open(disk).ok()?.read_exact(&mut b).ok()?;
    Some(b)
}

/// All checks. Critical problems go to `errors`, the rest to `warnings`.
pub fn verify_target(rn: &Runner, t: &Target, cfg: &InstallConfig, plan: &Plan, root_ids: &[String]) -> Report {
    let mut r = Report::default();
    let boot = t.path("/boot");

    // 1. kernel + initramfs
    let has = |prefix: &str| std::fs::read_dir(&boot).map(|rd| rd.flatten().any(|e| e.file_name().to_string_lossy().starts_with(prefix))).unwrap_or(false);
    if !has("vmlinuz-") {
        r.err("no kernel in /boot");
    }
    let initrd = std::fs::read_dir(&boot).ok().and_then(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("initrd.img-")).max());
    if initrd.is_none() {
        r.err("no initramfs in /boot");
    }

    // 2. fstab: every UUID resolves to a device, root present
    let fstab = parse_fstab(&t.read("/etc/fstab"));
    if !fstab.iter().any(|(_, mp, _)| mp == "/") {
        r.err("/etc/fstab has no root entry");
    }
    for (spec, mp, _) in &fstab {
        if let Some(u) = spec.strip_prefix("UUID=") {
            if rn.query("blkid", &["-U", u]).map(|s| s.trim().is_empty()).unwrap_or(true) {
                r.err(format!("fstab entry for {mp} points to UUID {u}, which does not exist"));
            }
        }
    }

    // 3. GRUB configuration
    let gc = t.read("/boot/grub/grub.cfg");
    if gc.is_empty() {
        r.err("/boot/grub/grub.cfg was not generated");
    } else if let Some(p) = grub_cfg_problem(&gc, root_ids) {
        r.err(p);
    } else if let Some(i) = &initrd {
        if !gc.contains(i.as_str()) {
            r.warn(format!("grub.cfg does not reference the newest initramfs ({i})"));
        }
    }

    if root_ids.len() >= 2 && !root_ids[0].is_empty() && !gc.contains(root_ids[0].as_str()) && !root_ids[1].starts_with("/dev/mapper/") {
        r.warn(format!("grub.cfg boots the root by device name ({}), not by UUID; it breaks if disks are reordered", root_ids[1]));
    }

    // Plymouth's boot animation is only shown when the kernel line asks for it.
    if (t.exists("/usr/bin/plymouth") || t.exists("/usr/share/plymouth/themes/vamora/vamora.plymouth"))
        && !grub_cfg_has_splash(&gc)
    {
        r.warn("grub.cfg has no `splash` kernel parameter: the boot animation will not show");
    }

    // 4. boot code
    match &plan.boot {
        BootTarget::Efi => {
            let efi_files = |dir: &str| std::fs::read_dir(t.path(dir)).map(|rd| rd.flatten().filter(|e| e.file_name().to_string_lossy().to_ascii_lowercase().ends_with(".efi")).count()).unwrap_or(0);
            let own = efi_files("/boot/efi/EFI/Althyn");
            let fallback = efi_files("/boot/efi/EFI/BOOT");
            if own == 0 && fallback == 0 {
                r.err("no EFI boot loader was written to the EFI partition");
            } else if own == 0 {
                r.warn("only the fallback EFI path (EFI/BOOT) was written, there is no dedicated 'Althyn' boot loader directory");
            }
            if let Some(w) = ensure_boot_order(rn) {
                if own > 0 || fallback > 0 {
                    r.warn(w);
                }
            }
        }
        BootTarget::Bios { disk } => match read_sector0(disk) {
            Some(b) if mbr_has_grub(&b) => {}
            Some(_) => r.err(format!("{disk} has no GRUB boot code in its first sector")),
            None => r.warn(format!("could not read the boot sector of {disk}")),
        },
    }

    // 5. encryption
    if plan.encrypted {
        let ct = t.read("/etc/crypttab");
        if !ct.lines().any(|l| l.starts_with("althyn-") || l.contains("luks")) {
            r.err("/etc/crypttab has no entries");
        }
        if let Some(i) = &initrd {
            let (_, out, _) = rn.query_any("chroot", &[&t.root.to_string_lossy(), "lsinitramfs", &format!("/boot/{i}")]).unwrap_or((false, String::new(), String::new()));
            if out.is_empty() {
                r.warn("could not list the initramfs to check for cryptsetup");
            } else if !out.contains("cryptsetup") && !out.contains("cryptroot") {
                r.err("the initramfs has no cryptsetup support: the encrypted system would not boot");
            }
        }
    }

    // 6. identity
    if cfg.install_type == InstallType::Normal {
        if let Some(u) = &cfg.user {
            if !t.read("/etc/passwd").lines().any(|l| l.starts_with(&format!("{}:", u.username))) {
                r.err(format!("the user '{}' does not exist in the installed system", u.username));
            }
        }
    } else if !t.exists(super::sys::OEM_MARKER) {
        r.err("the OEM first-boot marker is missing");
    }
    let hn = t.read("/etc/hostname");
    if hn.trim() != cfg.hostname {
        r.warn(format!("/etc/hostname is '{}', expected '{}'", hn.trim(), cfg.hostname));
    }
    if !t.exists("/etc/localtime") {
        r.warn("no timezone is set (/etc/localtime)");
    }

    // 7. package database consistency
    if t.has_program("dpkg") && !rn.dry_run {
        let (_, out, _) = rn.query_any("chroot", &[&t.root.to_string_lossy(), "dpkg", "--audit"]).unwrap_or((true, String::new(), String::new()));
        if !out.trim().is_empty() {
            let first = out.lines().next().unwrap_or("").trim().to_string();
            r.warn(format!("dpkg reports packages in an inconsistent state: {first}"));
        }
    }

    // 8. the Althyn / VamoraSys component list again, now on the installed system
    super::validate::check_components(&t.root, &mut r);
    r.warnings.retain(|w| !w.contains("components list")); // already warned about at pre-flight
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fstab_parse() {
        let t = "# c\nUUID=abc\t/\text4\tdefaults\t0\t1\n\nUUID=def none swap sw 0 0\n";
        let f = parse_fstab(t);
        assert_eq!(f.len(), 2);
        assert_eq!(f[0], ("UUID=abc".into(), "/".into(), "ext4".into()));
    }

    #[test]
    fn grub_cfg_checks() {
        let ok = "menuentry 'Althyn' {\n  linux /vmlinuz-6.1 root=UUID=abc ro\n  initrd /initrd.img-6.1\n}\n";
        assert_eq!(grub_cfg_problem(ok, &["abc".into()]), None);
        assert!(grub_cfg_problem(ok, &["zzz".into()]).unwrap().contains("root device"));
        assert!(grub_cfg_problem("", &[]).unwrap().contains("menu"));
        assert!(grub_cfg_problem("menuentry x {\n}\n", &[]).unwrap().contains("kernel"));
        assert!(grub_cfg_problem("menuentry x {\n linux /v\n}\n", &[]).unwrap().contains("initramfs"));
        // mapper path for encrypted root
        assert_eq!(grub_cfg_problem("menuentry x {\n linux /v root=/dev/mapper/althyn-root\n initrd /i\n}\n", &["/dev/mapper/althyn-root".into()]), None);
    }

    #[test]
    fn grub_splash_detection() {
        assert!(grub_cfg_has_splash("linux /v root=UUID=abc ro quiet splash\n"));
        assert!(grub_cfg_has_splash("linuxefi /v root=UUID=abc ro quiet splash\n"));
        assert!(!grub_cfg_has_splash("linux /v root=UUID=abc ro quiet\n"));
        assert!(!grub_cfg_has_splash("linux /v root=UUID=abc ro nosplash\n"));
    }

    #[test]
    fn efibootmgr_output() {
        let t = "BootCurrent: 0001\nTimeout: 1 seconds\nBootOrder: 0003,0001,0000\nBoot0000* Windows Boot Manager\tHD(1,GPT,abc,0x800,0x32000)/File(\\EFI\\Microsoft\\Boot\\bootmgfw.efi)\nBoot0001* UEFI: USB\tPciRoot(0x0)\nBoot0003* Althyn\tHD(1,GPT,def,0x800,0x100000)/File(\\EFI\\Althyn\\shimx64.efi)\n";
        let (e, o) = parse_efibootmgr(t);
        assert_eq!(o, vec!["0003", "0001", "0000"]);
        assert_eq!(e.len(), 3);
        assert_eq!(e[2], EfiEntry { num: "0003".into(), label: "Althyn".into() });
        assert_eq!(e[0].label, "Windows Boot Manager");
    }

    #[test]
    fn mbr_signature() {
        let mut s = vec![0u8; 512];
        assert!(!mbr_has_grub(&s));
        s[0x176..0x17a].copy_from_slice(b"GRUB");
        assert!(mbr_has_grub(&s));
        // not in the partition table area
        let mut s2 = vec![0u8; 512];
        s2[460..464].copy_from_slice(b"GRUB");
        assert!(!mbr_has_grub(&s2));
    }
}
