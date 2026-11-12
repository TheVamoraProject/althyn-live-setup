//! Partition planning (pure, no I/O): turns the user's choice + the probed
//! disks into a [`Plan`]. Mirrors Calamares' partition module defaults:
//! 1 MiB alignment, ESP on UEFI, bios_grub for BIOS+GPT, swap sized from RAM.

use super::config::{FsType, HomeOpt, ManualEntry, Partitioning, SwapPolicy};
use super::disks::{Disk, GIB, MIB, Partition};
use super::sys::Facts;
use super::Res;
use serde::Serialize;

pub const TIB: u64 = 1 << 40;
pub const ESP_SIZE: u64 = 512 * MIB;
pub const BIOS_GRUB_SIZE: u64 = 2 * MIB;
/// Smallest root we accept (Debian + desktop + room to breathe).
pub const MIN_ROOT: u64 = 10 * GIB;
/// Space kept free in a shrunk partition above its minimum filesystem size.
pub const SHRINK_MARGIN: u64 = 512 * MIB;
/// MBR cannot address more than 2 TiB.
pub const MBR_MAX: u64 = 2 * TIB;

pub fn align_up(x: u64, a: u64) -> u64 {
    x.div_ceil(a) * a
}
pub fn align_down(x: u64, a: u64) -> u64 {
    x / a * a
}

/// RAM that is installed, from the (lower) MemTotal the kernel reports:
/// round up to whole GiB, then to an even number above 2 GiB.
pub fn installed_ram(mem_total: u64) -> u64 {
    let g = mem_total.div_ceil(GIB).max(1);
    let g = if g > 2 && g % 2 == 1 { g + 1 } else { g };
    g * GIB
}

/// Calamares' swap suggestion: <=4 GiB RAM -> 2x RAM, <=8 GiB -> 8 GiB,
/// above -> RAM. Without hibernation it is capped to 8 GiB and to 10% of the
/// space; with hibernation it is never smaller than RAM.
pub fn swap_size(ram: u64, available: u64, hibernate: bool) -> u64 {
    let mut s = if ram <= 4 * GIB {
        ram * 2
    } else if ram <= 8 * GIB {
        8 * GIB
    } else {
        ram
    };
    if !hibernate {
        s = s.min(8 * GIB).min(available / 10);
    } else {
        s = s.max(ram);
    }
    align_up(s, MIB)
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Esp,
    BiosGrub,
    /// Unencrypted /boot (only when the root filesystem is encrypted).
    Boot,
    Root,
    Home,
    Swap,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct NewPart {
    pub role: Role,
    pub start: u64,
    pub size: u64,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub enum Src {
    /// Index into `Plan::create`.
    New(usize),
    Existing(String),
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub src: Src,
    /// "/", "/boot/efi", ..., "swap", or None (formatted/kept but not mounted).
    pub mountpoint: Option<String>,
    /// Filesystem to create (when `format`).
    pub fs: Option<FsType>,
    pub format: bool,
    /// Filesystem already on an existing, kept partition.
    pub existing_fstype: String,
    /// LUKS2 mapper name when this partition is encrypted (`/dev/mapper/<name>`).
    pub crypt: Option<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Shrink {
    pub partition: String,
    pub number: u32,
    pub fstype: String,
    pub start: u64,
    pub old_size: u64,
    pub new_size: u64,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub enum BootTarget {
    Efi,
    Bios { disk: String },
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Disk that gets modified (None for manual).
    pub disk: Option<String>,
    /// Write a fresh partition table of this kind (erase mode).
    pub new_table: Option<String>,
    pub shrink: Option<Shrink>,
    pub create: Vec<NewPart>,
    pub entries: Vec<Entry>,
    pub boot: BootTarget,
    pub swap_size: u64,
    /// Swap was requested but there was not enough room.
    pub swap_skipped: bool,
    /// Another OS may be present: enable os-prober in GRUB.
    pub other_os: bool,
    /// Human readable summary lines for the confirmation page.
    pub summary: Vec<String>,
    /// Non-fatal remarks (skipped swap, no separate /home, ...).
    pub warnings: Vec<String>,
    /// Some partition is inside a LUKS container.
    pub encrypted: bool,
}

/// Everything besides the user's disk choice that shapes an automatic layout.
#[derive(Clone, Debug, Default)]
pub struct PlanOpts {
    pub swap: SwapPolicy,
    pub root_fs: FsType,
    pub home: HomeOpt,
    pub encrypt: bool,
}

pub const BOOT_SIZE: u64 = GIB;
/// Smallest /home worth creating separately.
pub const MIN_HOME: u64 = 5 * GIB;

pub fn crypt_name(mountpoint: &str, n: usize) -> String {
    match mountpoint {
        "/" => "althyn-root".into(),
        "/home" => "althyn-home".into(),
        "swap" => "althyn-swap".into(),
        _ => format!("althyn-crypt{n}"),
    }
}

fn fmt_size(b: u64) -> String {
    if b >= GIB {
        format!("{:.1} GiB", b as f64 / GIB as f64)
    } else {
        format!("{} MiB", b / MIB)
    }
}

struct Filled {
    create: Vec<NewPart>,
    entries: Vec<Entry>,
    swap_size: u64,
    swap_skipped: bool,
    warnings: Vec<String>,
}

fn new_entry(create: &[NewPart], mp: &str, fs: FsType, crypt: bool) -> Entry {
    Entry {
        src: Src::New(create.len() - 1),
        mountpoint: Some(mp.into()),
        fs: Some(fs),
        format: true,
        existing_fstype: String::new(),
        crypt: if crypt { Some(crypt_name(mp, 0)) } else { None },
    }
}

/// Lay out ESP/bios_grub [+ /boot] + root [+ /home] [+ swap] in `[start, end)`.
/// `slots` = how many new partitions the table can still take (4 on MBR).
#[allow(clippy::too_many_arguments)]
fn fill_region(
    start: u64,
    end: u64,
    need_esp: bool,
    need_biosgrub: bool,
    opts: &PlanOpts,
    ram: u64,
    existing_esp: Option<&Partition>,
    slots: usize,
) -> Res<Filled> {
    let mut cur = align_up(start, MIB);
    let end = align_down(end, MIB);
    let mut create = Vec::new();
    let mut entries = Vec::new();
    let mut warnings = Vec::new();
    if need_esp {
        create.push(NewPart { role: Role::Esp, start: cur, size: ESP_SIZE });
        let mut e = new_entry(&create, "/boot/efi", FsType::Vfat, false);
        e.crypt = None;
        entries.push(e);
        cur += ESP_SIZE;
    } else if let Some(e) = existing_esp {
        entries.push(Entry {
            src: Src::Existing(e.path.clone()),
            mountpoint: Some("/boot/efi".into()),
            fs: None,
            format: false,
            existing_fstype: e.fstype.clone(),
            crypt: None,
        });
    }
    if need_biosgrub {
        create.push(NewPart { role: Role::BiosGrub, start: cur, size: BIOS_GRUB_SIZE });
        cur += BIOS_GRUB_SIZE;
    }
    if opts.encrypt {
        create.push(NewPart { role: Role::Boot, start: cur, size: BOOT_SIZE });
        let mut e = new_entry(&create, "/boot", FsType::Ext4, false);
        e.crypt = None;
        entries.push(e);
        cur += BOOT_SIZE;
    }
    if end <= cur || end - cur < MIN_ROOT {
        return Err(format!(
            "not enough space: the new system needs at least {} (found {})",
            fmt_size(MIN_ROOT),
            fmt_size(end.saturating_sub(cur))
        ));
    }
    let avail = end - cur;

    let mut want_swap = opts.swap.enabled;
    let mut want_home = opts.home.enabled;
    let mut swap_skipped = false;
    // MBR: only 4 primary partitions. Drop swap first, then /home.
    while create.len() + 1 + usize::from(want_home) + usize::from(want_swap) > slots {
        if want_swap {
            want_swap = false;
            swap_skipped = true;
        } else if want_home {
            want_home = false;
            warnings.push("No separate /home: the partition table has no free slot".into());
        } else {
            return Err("the partition table has no free slot for the new system".into());
        }
    }

    let hibernate = opts.swap.hibernate && !opts.encrypt;
    if opts.swap.hibernate && opts.encrypt {
        warnings.push("Hibernation is not available with an encrypted swap".into());
    }
    let mut swap_sz = 0;
    if want_swap {
        let s = swap_size(ram, avail, hibernate);
        // Same rule as Calamares: only when root + swap + a fudge factor fit.
        if avail > MIN_ROOT + s + 600 * MIB {
            swap_sz = s;
        } else {
            swap_skipped = true;
        }
    }
    let space = avail - swap_sz;
    let mut home_sz = 0;
    if want_home {
        let target = match opts.home.root_gib {
            Some(g) => g * GIB,
            None => (space * 4 / 10).clamp(20 * GIB, 40 * GIB),
        };
        let root_target = align_up(target.max(MIN_ROOT), MIB);
        if space > root_target && space - root_target >= MIN_HOME {
            home_sz = space - root_target;
        } else {
            warnings.push("No separate /home: not enough free space".into());
        }
    }
    let root_size = space - home_sz;
    create.push(NewPart { role: Role::Root, start: cur, size: root_size });
    entries.push(new_entry(&create, "/", opts.root_fs, opts.encrypt));
    if home_sz > 0 {
        create.push(NewPart { role: Role::Home, start: cur + root_size, size: home_sz });
        entries.push(new_entry(&create, "/home", opts.home.fs.unwrap_or(opts.root_fs), opts.encrypt));
    }
    if swap_sz > 0 {
        create.push(NewPart { role: Role::Swap, start: cur + space, size: swap_sz });
        entries.push(new_entry(&create, "swap", FsType::Swap, opts.encrypt));
    }
    Ok(Filled { create, entries, swap_size: swap_sz, swap_skipped, warnings })
}

fn summarize(plan: &mut Plan, root_fs: FsType, home_fs: FsType) {
    let mut s = Vec::new();
    if let Some(d) = &plan.disk {
        if plan.new_table.is_some() {
            s.push(format!("Erase {d} and create a new partition table"));
        }
    }
    if let Some(sh) = &plan.shrink {
        s.push(format!("Shrink {} ({}) from {} to {}", sh.partition, sh.fstype, fmt_size(sh.old_size), fmt_size(sh.new_size)));
    }
    for p in &plan.create {
        s.push(match p.role {
            Role::Esp => format!("Create EFI system partition ({})", fmt_size(p.size)),
            Role::BiosGrub => format!("Create BIOS boot partition ({})", fmt_size(p.size)),
            Role::Boot => format!("Create /boot partition ext4 ({})", fmt_size(p.size)),
            Role::Root => format!("Create root partition {}{} ({})", root_fs.name(), if plan.encrypted { ", encrypted" } else { "" }, fmt_size(p.size)),
            Role::Home => format!("Create /home partition {}{} ({})", home_fs.name(), if plan.encrypted { ", encrypted" } else { "" }, fmt_size(p.size)),
            Role::Swap => format!("Create {}swap partition ({})", if plan.encrypted { "encrypted " } else { "" }, fmt_size(p.size)),
        });
    }
    for e in &plan.entries {
        if let Src::Existing(d) = &e.src {
            s.push(format!(
                "{} {} {}",
                if e.format { "Format" } else { "Keep" },
                d,
                e.mountpoint.as_deref().map(|m| format!("-> {m}")).unwrap_or_default()
            ));
        }
    }
    if plan.swap_skipped {
        s.push("Swap skipped: not enough free space".into());
    }
    if plan.encrypted {
        s.push("Disk encryption: LUKS2 (you will type the passphrase at every boot)".into());
    }
    plan.summary = s;
}

fn plan_erase(disk: &Disk, facts: &Facts, opts: &PlanOpts) -> Res<Plan> {
    if disk.is_live_medium {
        return Err(format!("{} is the disk the live system booted from", disk.path));
    }
    if disk.in_use {
        return Err(format!("{} has mounted partitions or active swap; unmount them first", disk.path));
    }
    let table = if facts.efi || disk.size > MBR_MAX { "gpt" } else { "msdos" };
    let need_bios = !facts.efi && table == "gpt";
    let f = fill_region(
        MIB,
        disk.size.saturating_sub(MIB),
        facts.efi,
        need_bios,
        opts,
        installed_ram(facts.ram_bytes),
        None,
        if table == "msdos" { 4 } else { usize::MAX },
    )?;
    let mut p = Plan {
        disk: Some(disk.path.clone()),
        new_table: Some(table.into()),
        shrink: None,
        encrypted: f.entries.iter().any(|e| e.crypt.is_some()),
        create: f.create,
        entries: f.entries,
        boot: if facts.efi { BootTarget::Efi } else { BootTarget::Bios { disk: disk.path.clone() } },
        swap_size: f.swap_size,
        swap_skipped: f.swap_skipped,
        other_os: false,
        summary: vec![],
        warnings: f.warnings,
    };
    summarize(&mut p, opts.root_fs, opts.home.fs.unwrap_or(opts.root_fs));
    Ok(p)
}

#[allow(clippy::too_many_arguments)]
fn plan_alongside(
    disk: &Disk,
    facts: &Facts,
    partition: Option<&str>,
    free_start: Option<u64>,
    size_bytes: u64,
    opts: &PlanOpts,
) -> Res<Plan> {
    if disk.is_live_medium {
        return Err(format!("{} is the disk the live system booted from", disk.path));
    }
    let table = disk.table.clone().ok_or("this disk has no partition table; use 'erase disk' instead")?;
    let (region_start, region_end, shrink) = if let Some(pp) = partition {
        let p = disk.partition(pp).ok_or_else(|| format!("{pp} is not on {}", disk.path))?;
        if p.in_use() {
            return Err(format!("{pp} is mounted; unmount it first"));
        }
        if table == "msdos" && p.kind != "primary" {
            return Err("only primary partitions can be shrunk on MBR disks".into());
        }
        if !matches!(p.fstype.as_str(), "ext2" | "ext3" | "ext4" | "ntfs") {
            return Err(format!("cannot shrink a '{}' filesystem (supported: ext2/3/4, NTFS)", p.fstype));
        }
        let min = p.min_size.ok_or_else(|| format!("cannot tell how far {pp} can shrink (filesystem not clean, hibernated or encrypted?)"))?;
        let keep_min = align_up(min + (min / 10).max(SHRINK_MARGIN), MIB);
        let max_give = align_down(p.size.saturating_sub(keep_min), MIB);
        let give = align_down(size_bytes, MIB);
        if give > max_give {
            return Err(format!("{pp} can give at most {} (asked {})", fmt_size(max_give), fmt_size(give)));
        }
        let new_end = align_down(p.end - give, MIB);
        if new_end < p.start + keep_min {
            return Err(format!("{pp} cannot shrink that far"));
        }
        (
            new_end,
            align_down(p.end, MIB),
            Some(Shrink { partition: p.path.clone(), number: p.number, fstype: p.fstype.clone(), start: p.start, old_size: p.size, new_size: new_end - p.start }),
        )
    } else if let Some(fs) = free_start {
        let f = disk.free.iter().find(|f| f.start == fs).ok_or("that free region does not exist (anymore)")?;
        let s = align_up(f.start, MIB);
        let mut e = align_down(f.end, MIB);
        if size_bytes > 0 && align_down(size_bytes, MIB) < e.saturating_sub(s) {
            e = s + align_down(size_bytes, MIB);
        }
        if table == "msdos" {
            if let Some(ext) = disk.partitions.iter().find(|p| p.kind == "extended") {
                if s >= ext.start && s < ext.end {
                    return Err("this free space is inside an extended partition; pick other space".into());
                }
            }
        }
        (s, e, None)
    } else {
        return Err("choose a partition to shrink or a free region".into());
    };

    let (need_esp, need_bios, esp) = if facts.efi {
        match disk.partitions.iter().find(|p| p.is_esp()) {
            Some(e) => (false, false, Some(e)),
            None => (true, false, None),
        }
    } else if table == "gpt" {
        (false, !disk.partitions.iter().any(|p| p.is_bios_grub()), None)
    } else {
        (false, false, None)
    };

    let slots = if table == "msdos" {
        let used = disk.partitions.iter().filter(|p| p.kind != "logical").count();
        if used + 1 > 4 {
            return Err("this MBR disk already has 4 primary partitions".into());
        }
        4 - used
    } else {
        usize::MAX
    };
    let f = fill_region(region_start, region_end, need_esp, need_bios, opts, installed_ram(facts.ram_bytes), esp, slots)?;
    let mut p = Plan {
        disk: Some(disk.path.clone()),
        new_table: None,
        shrink,
        encrypted: f.entries.iter().any(|e| e.crypt.is_some()),
        create: f.create,
        entries: f.entries,
        boot: if facts.efi { BootTarget::Efi } else { BootTarget::Bios { disk: disk.path.clone() } },
        swap_size: f.swap_size,
        swap_skipped: f.swap_skipped,
        other_os: true,
        summary: vec![],
        warnings: f.warnings,
    };
    summarize(&mut p, opts.root_fs, opts.home.fs.unwrap_or(opts.root_fs));
    Ok(p)
}

fn find_partition<'a>(disks: &'a [Disk], dev: &str) -> Option<(&'a Disk, &'a Partition)> {
    disks.iter().find_map(|d| d.partition(dev).map(|p| (d, p)))
}

fn valid_mountpoint(m: &str) -> bool {
    m == "swap"
        || (m.starts_with('/')
            && (m == "/" || !m.ends_with('/'))
            && !m.contains("//")
            && !m.split('/').any(|c| c == ".." || c == ".")
            && m.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'/' | b'_' | b'-' | b'.')))
}

fn plan_manual(entries: &[ManualEntry], bootdisk: Option<&str>, disks: &[Disk], facts: &Facts) -> Res<Plan> {
    let mut out: Vec<Entry> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut root_disk: Option<&Disk> = None;
    let mut esp_ok = false;
    for e in entries.iter().filter(|e| !e.mountpoint.is_empty() || e.format) {
        let (disk, part) = find_partition(disks, &e.device).ok_or_else(|| format!("unknown partition {}", e.device))?;
        if disk.is_live_medium {
            return Err(format!("{} is on the live medium", e.device));
        }
        if part.in_use() {
            return Err(format!("{} is in use (mounted or swap); unmount it first", e.device));
        }
        if !e.mountpoint.is_empty() && !valid_mountpoint(&e.mountpoint) {
            return Err(format!("invalid mount point '{}'", e.mountpoint));
        }
        if !seen.insert(e.device.clone()) {
            return Err(format!("{} is listed twice", e.device));
        }
        let mp = e.mountpoint.clone();
        let fs = if e.format {
            Some(e.fs.unwrap_or(match mp.as_str() {
                "/boot/efi" => FsType::Vfat,
                "swap" => FsType::Swap,
                _ => FsType::Ext4,
            }))
        } else {
            None
        };
        if mp == "/" {
            if !e.format {
                return Err("the root partition must be formatted".into());
            }
            if matches!(fs, Some(FsType::Vfat) | Some(FsType::Swap)) {
                return Err("root filesystem must be ext4, xfs or btrfs".into());
            }
            if part.size < MIN_ROOT {
                return Err(format!("root partition is too small: {} (need {})", fmt_size(part.size), fmt_size(MIN_ROOT)));
            }
            root_disk = Some(disk);
        }
        if mp == "/boot/efi" {
            let fsname = fs.map(|f| f.name().to_string()).unwrap_or(part.fstype.clone());
            if fsname != "vfat" {
                return Err("/boot/efi must be FAT32 (vfat)".into());
            }
            esp_ok = true;
        }
        if e.encrypt {
            if !e.format {
                return Err(format!("{} must be formatted to be encrypted", e.device));
            }
            if mp == "/boot" || mp == "/boot/efi" {
                return Err("/boot and the EFI partition cannot be encrypted".into());
            }
        }
        if mp == "swap" && !e.format && part.fstype != "swap" {
            return Err(format!("{} is not a swap partition; tick 'format'", e.device));
        }
        if !mp.is_empty() && mp != "swap" {
            let dup = out.iter().any(|o| o.mountpoint.as_deref() == Some(mp.as_str()));
            if dup {
                return Err(format!("mount point {mp} is used twice"));
            }
        }
        out.push(Entry {
            src: Src::Existing(e.device.clone()),
            mountpoint: if mp.is_empty() { None } else { Some(mp) },
            fs,
            format: e.format,
            existing_fstype: part.fstype.clone(),
            crypt: if e.encrypt { Some(crypt_name(&e.mountpoint, out.len())) } else { None },
        });
    }
    let root_crypt = out.iter().any(|o| o.mountpoint.as_deref() == Some("/") && o.crypt.is_some());
    if root_crypt && !out.iter().any(|o| o.mountpoint.as_deref() == Some("/boot") && o.crypt.is_none()) {
        return Err("an encrypted root needs a separate unencrypted /boot partition".into());
    }
    let root_disk = root_disk.ok_or("no root partition ('/') selected")?;
    let boot = if facts.efi {
        if !esp_ok {
            return Err("UEFI system: select an EFI system partition mounted at /boot/efi".into());
        }
        BootTarget::Efi
    } else {
        let bd = match bootdisk {
            Some(b) => disks.iter().find(|d| d.path == b).ok_or_else(|| format!("unknown boot disk {b}"))?,
            None => root_disk,
        };
        if bd.table.as_deref() == Some("gpt") && !bd.partitions.iter().any(|p| p.is_bios_grub()) {
            return Err(format!("{} is GPT: BIOS boot needs a 'bios_grub' partition on it", bd.path));
        }
        BootTarget::Bios { disk: bd.path.clone() }
    };
    if facts.arch == "aarch64" && !facts.efi {
        return Err("ARM64 installs need UEFI firmware".into());
    }
    let mut p = Plan {
        disk: None,
        new_table: None,
        shrink: None,
        create: vec![],
        entries: out,
        boot,
        swap_size: 0,
        swap_skipped: false,
        other_os: true,
        summary: vec![],
        warnings: vec![],
        encrypted: false,
    };
    p.encrypted = p.entries.iter().any(|e| e.crypt.is_some());
    summarize(&mut p, FsType::Ext4, FsType::Ext4);
    Ok(p)
}

/// Plan the partitioning for `cfg`'s choice against the probed `disks`.
pub fn plan(part: &Partitioning, swap: &SwapPolicy, root_fs: FsType, disks: &[Disk], facts: &Facts) -> Res<Plan> {
    plan_with(part, &PlanOpts { swap: swap.clone(), root_fs, ..Default::default() }, disks, facts)
}

/// Like [`plan`], with /home and encryption options.
pub fn plan_with(part: &Partitioning, opts: &PlanOpts, disks: &[Disk], facts: &Facts) -> Res<Plan> {
    if facts.arch != "x86_64" && facts.arch != "aarch64" {
        return Err(format!("unsupported architecture {}", facts.arch));
    }
    if facts.arch == "aarch64" && !facts.efi {
        return Err("ARM64 installs need UEFI firmware".into());
    }
    match part {
        Partitioning::Erase { disk } => {
            let d = disks.iter().find(|d| &d.path == disk).ok_or_else(|| format!("unknown disk {disk}"))?;
            plan_erase(d, facts, opts)
        }
        Partitioning::Alongside { disk, partition, free_start, size_bytes } => {
            let d = disks.iter().find(|d| &d.path == disk).ok_or_else(|| format!("unknown disk {disk}"))?;
            plan_alongside(d, facts, partition.as_deref(), *free_start, *size_bytes, opts)
        }
        Partitioning::Manual { entries, bootloader_disk } => plan_manual(entries, bootloader_disk.as_deref(), disks, facts),
    }
}

/// sfdisk input for `parts`. With `new_label` a fresh table is declared,
/// otherwise the script is meant for `sfdisk --append`.
pub fn sfdisk_script(new_label: Option<&str>, table: &str, parts: &[NewPart], logical_sector: u64, efi: bool) -> String {
    let ls = logical_sector.max(512);
    let mut s = String::new();
    if let Some(l) = new_label {
        s.push_str(&format!("label: {l}\nunit: sectors\n\n"));
    }
    for p in parts {
        let gpt = table == "gpt";
        let (ty, name) = match (p.role, gpt) {
            (Role::Esp, true) => ("U", "EFI System"),
            (Role::Esp, false) => ("ef", ""),
            (Role::BiosGrub, _) => ("21686148-6449-6E6F-744E-656564454649", "BIOS boot"),
            (Role::Boot, true) => ("L", "Boot"),
            (Role::Boot, false) => ("83", ""),
            (Role::Root, true) => ("L", "Althyn"),
            (Role::Root, false) => ("83", ""),
            (Role::Home, true) => ("933AC7E1-2EB4-4F13-B844-0E14E2AEF915", "Home"),
            (Role::Home, false) => ("83", ""),
            (Role::Swap, true) => ("S", "swap"),
            (Role::Swap, false) => ("82", ""),
        };
        s.push_str(&format!("start={}, size={}, type={}", p.start / ls, p.size / ls, ty));
        if gpt && !name.is_empty() {
            s.push_str(&format!(", name=\"{name}\""));
        }
        if !gpt && p.role == Role::Root && !efi {
            s.push_str(", bootable");
        }
        s.push('\n');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::installer::disks::{FreeSpace, Partition};

    fn facts(efi: bool, ram: u64) -> Facts {
        Facts { efi, arch: "x86_64".into(), ram_bytes: ram }
    }

    fn disk(size: u64) -> Disk {
        Disk {
            path: "/dev/sda".into(),
            model: "T".into(),
            size,
            removable: false,
            transport: "sata".into(),
            table: None,
            logical_sector: 512,
            partitions: vec![],
            free: vec![],
            in_use: false,
            is_live_medium: false,
        }
    }

    fn part(n: u32, start: u64, size: u64, fs: &str, min: Option<u64>) -> Partition {
        Partition {
            path: format!("/dev/sda{n}"),
            number: n,
            start,
            end: start + size,
            size,
            fstype: fs.into(),
            label: String::new(),
            uuid: String::new(),
            mountpoints: vec![],
            parttype: String::new(),
            flags: vec![],
            kind: "primary".into(),
            min_size: min,
        }
    }

    #[test]
    fn ram_rounding() {
        assert_eq!(installed_ram((7.6 * GIB as f64) as u64), 8 * GIB);
        assert_eq!(installed_ram(3_900_000_000), 4 * GIB);
        assert_eq!(installed_ram(15_500_000_000 + 400_000_000), 16 * GIB);
    }

    #[test]
    fn swap_table() {
        let big = 500 * GIB;
        assert_eq!(swap_size(2 * GIB, big, false), 4 * GIB);
        assert_eq!(swap_size(4 * GIB, big, false), 8 * GIB);
        assert_eq!(swap_size(8 * GIB, big, false), 8 * GIB);
        assert_eq!(swap_size(16 * GIB, big, false), 8 * GIB); // capped w/o hibernation
        assert_eq!(swap_size(16 * GIB, big, true), 16 * GIB);
        assert_eq!(swap_size(32 * GIB, big, true), 32 * GIB);
        assert_eq!(swap_size(8 * GIB, 40 * GIB, false), 4 * GIB); // 10% of space
    }

    #[test]
    fn erase_uefi_layout() {
        let d = disk(256 * GIB);
        let p = plan(&Partitioning::Erase { disk: "/dev/sda".into() }, &SwapPolicy::default(), FsType::Ext4, &[d], &facts(true, 8 * GIB)).unwrap();
        assert_eq!(p.new_table.as_deref(), Some("gpt"));
        let roles: Vec<Role> = p.create.iter().map(|c| c.role).collect();
        assert_eq!(roles, vec![Role::Esp, Role::Root, Role::Swap]);
        assert_eq!(p.create[0].start, MIB);
        assert_eq!(p.create[0].size, ESP_SIZE);
        assert_eq!(p.create[2].size, 8 * GIB);
        // contiguous, aligned, inside the disk
        assert_eq!(p.create[1].start, p.create[0].start + p.create[0].size);
        assert_eq!(p.create[2].start, p.create[1].start + p.create[1].size);
        assert!(p.create[2].start + p.create[2].size <= 256 * GIB - MIB);
        assert!(p.create.iter().all(|c| c.start % MIB == 0 && c.size % MIB == 0));
        assert_eq!(p.boot, BootTarget::Efi);
        assert_eq!(p.entries.iter().filter_map(|e| e.mountpoint.clone()).collect::<Vec<_>>(), vec!["/boot/efi", "/", "swap"]);
    }

    #[test]
    fn erase_bios_msdos_and_gpt() {
        let d = disk(100 * GIB);
        let p = plan(&Partitioning::Erase { disk: "/dev/sda".into() }, &SwapPolicy::default(), FsType::Ext4, &[d], &facts(false, 4 * GIB)).unwrap();
        assert_eq!(p.new_table.as_deref(), Some("msdos"));
        assert_eq!(p.create.iter().map(|c| c.role).collect::<Vec<_>>(), vec![Role::Root, Role::Swap]);
        assert_eq!(p.boot, BootTarget::Bios { disk: "/dev/sda".into() });
        let d = disk(3 * TIB);
        let p = plan(&Partitioning::Erase { disk: "/dev/sda".into() }, &SwapPolicy::default(), FsType::Ext4, &[d], &facts(false, 4 * GIB)).unwrap();
        assert_eq!(p.new_table.as_deref(), Some("gpt"));
        assert_eq!(p.create[0].role, Role::BiosGrub);
    }

    #[test]
    fn erase_small_disk_skips_swap_or_fails() {
        let d = disk(11 * GIB);
        let p = plan(&Partitioning::Erase { disk: "/dev/sda".into() }, &SwapPolicy::default(), FsType::Ext4, &[d.clone()], &facts(false, 16 * GIB)).unwrap();
        assert!(p.swap_skipped);
        assert_eq!(p.create.len(), 1);
        let d = disk(8 * GIB);
        assert!(plan(&Partitioning::Erase { disk: "/dev/sda".into() }, &SwapPolicy::default(), FsType::Ext4, &[d], &facts(false, 4 * GIB)).is_err());
    }

    #[test]
    fn erase_refuses_live_or_busy_disks() {
        let mut d = disk(256 * GIB);
        d.in_use = true;
        assert!(plan(&Partitioning::Erase { disk: "/dev/sda".into() }, &SwapPolicy::default(), FsType::Ext4, &[d.clone()], &facts(true, 8 * GIB)).is_err());
        d.in_use = false;
        d.is_live_medium = true;
        assert!(plan(&Partitioning::Erase { disk: "/dev/sda".into() }, &SwapPolicy::default(), FsType::Ext4, &[d], &facts(true, 8 * GIB)).is_err());
    }

    fn win_disk() -> Disk {
        let mut d = disk(512 * GIB);
        d.table = Some("gpt".into());
        let mut esp = part(1, MIB, 512 * MIB, "vfat", None);
        esp.flags = vec!["boot".into(), "esp".into()];
        d.partitions = vec![esp, part(2, 513 * MIB, 400 * GIB, "ntfs", Some(100 * GIB))];
        d.free = vec![FreeSpace { start: 513 * MIB + 400 * GIB, end: 512 * GIB - MIB, size: 112 * GIB - 514 * MIB }];
        d
    }

    #[test]
    fn alongside_shrinks_and_reuses_esp() {
        let d = win_disk();
        let p = plan(
            &Partitioning::Alongside { disk: "/dev/sda".into(), partition: Some("/dev/sda2".into()), free_start: None, size_bytes: 100 * GIB },
            &SwapPolicy::default(),
            FsType::Ext4,
            &[d],
            &facts(true, 8 * GIB),
        )
        .unwrap();
        let sh = p.shrink.as_ref().unwrap();
        assert_eq!(sh.old_size, 400 * GIB);
        assert!(sh.new_size <= 300 * GIB + MIB && sh.new_size >= 299 * GIB);
        assert!(p.new_table.is_none());
        assert_eq!(p.create.iter().map(|c| c.role).collect::<Vec<_>>(), vec![Role::Root, Role::Swap]);
        assert_eq!(p.create[0].start, sh.start + sh.new_size);
        assert!(p.entries.iter().any(|e| e.src == Src::Existing("/dev/sda1".into()) && e.mountpoint.as_deref() == Some("/boot/efi") && !e.format));
        assert!(p.other_os);
    }

    #[test]
    fn alongside_limits() {
        let d = win_disk();
        let ask = |gib: u64, part: &str| {
            plan(
                &Partitioning::Alongside { disk: "/dev/sda".into(), partition: Some(part.into()), free_start: None, size_bytes: gib * GIB },
                &SwapPolicy::default(),
                FsType::Ext4,
                &[d.clone()],
                &facts(true, 8 * GIB),
            )
        };
        assert!(ask(350, "/dev/sda2").is_err()); // would cut into used data
        assert!(ask(5, "/dev/sda2").is_err()); // too little for the new system
        assert!(ask(50, "/dev/sda1").is_err()); // FAT cannot shrink
        assert!(ask(50, "/dev/sda9").is_err());
    }

    #[test]
    fn alongside_free_space_creates_esp_when_missing() {
        let mut d = disk(256 * GIB);
        d.table = Some("gpt".into());
        d.partitions = vec![part(1, MIB, 100 * GIB, "ext4", None)];
        d.free = vec![FreeSpace { start: 100 * GIB + MIB, end: 256 * GIB - MIB, size: 156 * GIB - 2 * MIB }];
        let p = plan(
            &Partitioning::Alongside { disk: "/dev/sda".into(), partition: None, free_start: Some(100 * GIB + MIB), size_bytes: 0 },
            &SwapPolicy::default(),
            FsType::Ext4,
            &[d],
            &facts(true, 8 * GIB),
        )
        .unwrap();
        assert!(p.shrink.is_none());
        assert_eq!(p.create[0].role, Role::Esp);
    }

    #[test]
    fn alongside_mbr_primary_limit() {
        let mut d = disk(256 * GIB);
        d.table = Some("msdos".into());
        d.partitions = (1..=4).map(|i| part(i, MIB + (i as u64) * 10 * GIB, 10 * GIB, "ntfs", None)).collect();
        d.free = vec![FreeSpace { start: 60 * GIB, end: 200 * GIB, size: 140 * GIB }];
        let r = plan(
            &Partitioning::Alongside { disk: "/dev/sda".into(), partition: None, free_start: Some(60 * GIB), size_bytes: 0 },
            &SwapPolicy::default(),
            FsType::Ext4,
            &[d],
            &facts(false, 8 * GIB),
        );
        assert!(r.is_err());
    }

    fn manual_disk() -> Disk {
        let mut d = disk(256 * GIB);
        d.table = Some("gpt".into());
        let mut esp = part(1, MIB, 512 * MIB, "vfat", None);
        esp.flags = vec!["esp".into()];
        d.partitions = vec![esp, part(2, GIB, 40 * GIB, "ext4", None), part(3, 41 * GIB, 8 * GIB, "swap", None), part(4, 50 * GIB, 100 * GIB, "ext4", None)];
        d
    }

    fn me(dev: &str, mp: &str, format: bool) -> ManualEntry {
        ManualEntry { device: dev.into(), mountpoint: mp.into(), format, fs: None, encrypt: false }
    }

    #[test]
    fn manual_ok_and_errors() {
        let d = manual_disk();
        let ok = vec![me("/dev/sda1", "/boot/efi", false), me("/dev/sda2", "/", true), me("/dev/sda3", "swap", false), me("/dev/sda4", "/home", false)];
        let p = plan(&Partitioning::Manual { entries: ok.clone(), bootloader_disk: None }, &SwapPolicy::default(), FsType::Ext4, &[d.clone()], &facts(true, 8 * GIB)).unwrap();
        assert_eq!(p.entries.len(), 4);
        // missing root
        let r = plan(&Partitioning::Manual { entries: vec![me("/dev/sda1", "/boot/efi", false)], bootloader_disk: None }, &SwapPolicy::default(), FsType::Ext4, &[d.clone()], &facts(true, 8 * GIB));
        assert!(r.unwrap_err().contains("root"));
        // root not formatted
        let r = plan(&Partitioning::Manual { entries: vec![me("/dev/sda1", "/boot/efi", false), me("/dev/sda2", "/", false)], bootloader_disk: None }, &SwapPolicy::default(), FsType::Ext4, &[d.clone()], &facts(true, 8 * GIB));
        assert!(r.is_err());
        // UEFI without ESP
        let r = plan(&Partitioning::Manual { entries: vec![me("/dev/sda2", "/", true)], bootloader_disk: None }, &SwapPolicy::default(), FsType::Ext4, &[d.clone()], &facts(true, 8 * GIB));
        assert!(r.unwrap_err().contains("EFI"));
        // BIOS on GPT without bios_grub
        let r = plan(&Partitioning::Manual { entries: vec![me("/dev/sda2", "/", true)], bootloader_disk: None }, &SwapPolicy::default(), FsType::Ext4, &[d.clone()], &facts(false, 8 * GIB));
        assert!(r.unwrap_err().contains("bios_grub"));
        // duplicate mount point
        let r = plan(&Partitioning::Manual { entries: vec![me("/dev/sda1", "/boot/efi", false), me("/dev/sda2", "/", true), me("/dev/sda4", "/", true)], bootloader_disk: None }, &SwapPolicy::default(), FsType::Ext4, &[d.clone()], &facts(true, 8 * GIB));
        assert!(r.is_err());
        // mounted partition refused
        let mut d2 = d;
        d2.partitions[1].mountpoints = vec!["/mnt".into()];
        let r = plan(&Partitioning::Manual { entries: ok, bootloader_disk: None }, &SwapPolicy::default(), FsType::Ext4, &[d2], &facts(true, 8 * GIB));
        assert!(r.is_err());
    }

    #[test]
    fn sfdisk_scripts() {
        let parts = vec![
            NewPart { role: Role::Esp, start: MIB, size: ESP_SIZE },
            NewPart { role: Role::Root, start: MIB + ESP_SIZE, size: 10 * GIB },
            NewPart { role: Role::Swap, start: MIB + ESP_SIZE + 10 * GIB, size: 4 * GIB },
        ];
        let s = sfdisk_script(Some("gpt"), "gpt", &parts, 512, true);
        assert!(s.starts_with("label: gpt\nunit: sectors\n"));
        assert!(s.contains("start=2048, size=1048576, type=U, name=\"EFI System\""));
        assert!(s.contains("type=S, name=\"swap\""));
        let s = sfdisk_script(Some("dos"), "msdos", &parts[1..], 512, false);
        assert!(s.contains("type=83, bootable"));
        assert!(s.contains("type=82"));
        let s4k = sfdisk_script(None, "gpt", &parts[..1], 4096, true);
        assert!(s4k.starts_with("start=256, size=131072"));
    }

    #[test]
    fn mountpoints() {
        assert!(valid_mountpoint("/"));
        assert!(valid_mountpoint("/home"));
        assert!(valid_mountpoint("swap"));
        assert!(!valid_mountpoint("home"));
        assert!(!valid_mountpoint("/a/"));
        assert!(!valid_mountpoint("/../x"));
        assert!(!valid_mountpoint("/a b"));
    }

    fn erase(d: Disk, opts: &PlanOpts, efi: bool, ram: u64) -> Res<Plan> {
        plan_with(&Partitioning::Erase { disk: "/dev/sda".into() }, opts, &[d], &facts(efi, ram))
    }

    #[test]
    fn separate_home() {
        let o = PlanOpts { home: HomeOpt { enabled: true, fs: Some(FsType::Btrfs), root_gib: None }, root_fs: FsType::Ext4, ..Default::default() };
        let p = erase(disk(200 * GIB), &o, true, 8 * GIB).unwrap();
        let roles: Vec<Role> = p.create.iter().map(|c| c.role).collect();
        assert_eq!(roles, vec![Role::Esp, Role::Root, Role::Home, Role::Swap]);
        let root = p.create.iter().find(|c| c.role == Role::Root).unwrap();
        assert_eq!(root.size, 40 * GIB); // 40% of ~190 GiB, capped
        let home = p.entries.iter().find(|e| e.mountpoint.as_deref() == Some("/home")).unwrap();
        assert_eq!(home.fs, Some(FsType::Btrfs));
        // partitions are contiguous and inside the disk
        for w in p.create.windows(2) {
            assert_eq!(w[0].start + w[0].size, w[1].start);
        }
        let last = p.create.last().unwrap();
        assert!(last.start + last.size <= 200 * GIB);
    }

    #[test]
    fn home_skipped_when_small() {
        let o = PlanOpts { home: HomeOpt { enabled: true, ..Default::default() }, swap: SwapPolicy { enabled: false, hibernate: false }, ..Default::default() };
        let p = erase(disk(16 * GIB), &o, true, 8 * GIB).unwrap();
        assert!(p.create.iter().all(|c| c.role != Role::Home));
        assert!(p.warnings.iter().any(|w| w.contains("/home")));
    }

    #[test]
    fn encrypted_layout() {
        let o = PlanOpts { encrypt: true, home: HomeOpt { enabled: true, ..Default::default() }, ..Default::default() };
        let p = erase(disk(100 * GIB), &o, false, 8 * GIB).unwrap();
        assert!(p.encrypted);
        let roles: Vec<Role> = p.create.iter().map(|c| c.role).collect();
        assert_eq!(roles, vec![Role::Boot, Role::Root, Role::Home, Role::Swap]); // BIOS + MBR: 4 primaries
    }

    #[test]
    fn encrypted_boot_is_plain_and_others_are_luks() {
        let o = PlanOpts { encrypt: true, ..Default::default() };
        let p = erase(disk(100 * GIB), &o, true, 8 * GIB).unwrap();
        let by = |mp: &str| p.entries.iter().find(|e| e.mountpoint.as_deref() == Some(mp)).unwrap();
        assert!(by("/boot").crypt.is_none());
        assert!(by("/boot/efi").crypt.is_none());
        assert_eq!(by("/").crypt.as_deref(), Some("althyn-root"));
        assert_eq!(by("swap").crypt.as_deref(), Some("althyn-swap"));
    }

    #[test]
    fn mbr_slot_limit_drops_swap_then_home() {
        // MBR disk with 3 existing primaries: only one new slot -> root only.
        let mut d = disk(400 * GIB);
        d.table = Some("msdos".into());
        d.partitions = vec![part(1, MIB, 5 * GIB, "ntfs", Some(GIB)), part(2, 6 * GIB, 5 * GIB, "ext4", None), part(3, 11 * GIB, 5 * GIB, "ext4", None)];
        d.free = vec![FreeSpace { start: 16 * GIB, end: 400 * GIB, size: 384 * GIB }];
        let o = PlanOpts { home: HomeOpt { enabled: true, ..Default::default() }, ..Default::default() };
        let p = plan_with(&Partitioning::Alongside { disk: "/dev/sda".into(), partition: None, free_start: Some(16 * GIB), size_bytes: 100 * GIB }, &o, &[d], &facts(false, 8 * GIB)).unwrap();
        assert_eq!(p.create.len(), 1);
        assert!(p.swap_skipped);
        assert!(p.warnings.iter().any(|w| w.contains("slot")));
    }

    #[test]
    fn manual_encrypted_root_needs_plain_boot() {
        let d = {
            let mut d = disk(100 * GIB);
            d.table = Some("gpt".into());
            let mut esp = part(1, MIB, 512 * MIB, "vfat", None);
            esp.parttype = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b".into();
            d.partitions = vec![esp, part(2, GIB, 20 * GIB, "", None), part(3, 21 * GIB, GIB, "", None)];
            d
        };
        let mut root = me("/dev/sda2", "/", true);
        root.encrypt = true;
        let mut esp = me("/dev/sda1", "/boot/efi", false);
        esp.encrypt = false;
        let r = plan_with(&Partitioning::Manual { entries: vec![esp.clone(), root.clone()], bootloader_disk: None }, &PlanOpts::default(), &[d.clone()], &facts(true, 8 * GIB));
        assert!(r.unwrap_err().contains("/boot"));
        let boot = me("/dev/sda3", "/boot", true);
        let p = plan_with(&Partitioning::Manual { entries: vec![esp, root, boot], bootloader_disk: None }, &PlanOpts::default(), &[d.clone()], &facts(true, 8 * GIB)).unwrap();
        assert!(p.encrypted);
        let mut bad = me("/dev/sda3", "/boot", true);
        bad.encrypt = true;
        assert!(plan_with(&Partitioning::Manual { entries: vec![bad], bootloader_disk: None }, &PlanOpts::default(), &[d], &facts(true, 8 * GIB)).is_err());
    }
}
