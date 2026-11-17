//! Partition planning (pure, no I/O): turns the user's choice + the probed
//! disks into a [`Plan`]. Mirrors Calamares' partition module defaults:
//! 1 MiB alignment, ESP on UEFI, bios_grub for BIOS+GPT, swap sized from RAM.

use super::config::{FsType, HomeOpt, ManualEdit, ManualEntry, Partitioning, SwapPolicy};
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
    /// Any other partition made in the manual editor.
    Data,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct NewPart {
    pub role: Role,
    pub start: u64,
    pub size: u64,
    /// MBR only: Extended container or Logical partition inside one.
    pub kind: PKind,
    pub label: Option<String>,
    /// Existing partition whose contents are copied into this one.
    pub copy_of: Option<PartRef>,
    pub flags: Vec<String>,
}

impl NewPart {
    pub fn new(role: Role, start: u64, size: u64) -> NewPart {
        NewPart { role, start, size, kind: PKind::Primary, label: None, copy_of: None, flags: vec![] }
    }
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PKind {
    #[default]
    Primary,
    Extended,
    Logical,
}

/// An existing partition, addressed by path and by start (paths of MBR logical
/// partitions renumber when others are deleted; the start never changes).
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct PartRef {
    pub path: String,
    pub start: u64,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct ResizeOp {
    pub partition: PartRef,
    pub fstype: String,
    pub old_size: u64,
    pub new_start: u64,
    pub new_size: u64,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct LabelOp {
    pub target: Src,
    pub fstype: String,
    pub label: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct FlagOp {
    pub target: Src,
    pub flag: String,
    pub on: bool,
}

/// Extra partition-editor work (resize/move, labels, flags, checks).
#[derive(Serialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct EditExtras {
    pub resize: Vec<ResizeOp>,
    pub labels: Vec<LabelOp>,
    pub flags: Vec<FlagOp>,
    pub checks: Vec<PartRef>,
    /// Every existing partition that stays on the edited disk, with its FINAL start.
    pub kept: Vec<PartRef>,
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
    /// Filesystem label chosen in the editor.
    pub label: Option<String>,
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
    /// Existing partitions removed before `create` (manual editor).
    pub delete: Vec<PartRef>,
    pub create: Vec<NewPart>,
    pub extra: EditExtras,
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
        label: None,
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
        create.push(NewPart::new(Role::Esp, cur, ESP_SIZE));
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
            label: None,
        });
    }
    if need_biosgrub {
        create.push(NewPart::new(Role::BiosGrub, cur, BIOS_GRUB_SIZE));
        cur += BIOS_GRUB_SIZE;
    }
    if opts.encrypt {
        create.push(NewPart::new(Role::Boot, cur, BOOT_SIZE));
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
    create.push(NewPart::new(Role::Root, cur, root_size));
    entries.push(new_entry(&create, "/", opts.root_fs, opts.encrypt));
    if home_sz > 0 {
        create.push(NewPart::new(Role::Home, cur + root_size, home_sz));
        entries.push(new_entry(&create, "/home", opts.home.fs.unwrap_or(opts.root_fs), opts.encrypt));
    }
    if swap_sz > 0 {
        create.push(NewPart::new(Role::Swap, cur + space, swap_sz));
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
            Role::Data => format!("Create partition ({})", fmt_size(p.size)),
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

fn summarize_manual(plan: &mut Plan, edit: Option<&ManualEdit>) {
    let mut s = Vec::new();
    if let Some(e) = edit {
        match e.new_table.as_deref() {
            Some(t) => s.push(format!("Erase {} and create a new {} partition table", e.disk, if t == "msdos" { "MBR" } else { "GPT" })),
            None => {
                for d in &plan.delete {
                    s.push(format!("Delete {} (its data is lost)", d.path));
                }
            }
        }
    }
    for r in &plan.extra.resize {
        let what = if r.new_start != r.partition.start && r.new_size != r.old_size {
            "Move and resize"
        } else if r.new_start != r.partition.start {
            "Move"
        } else if r.new_size < r.old_size {
            "Shrink"
        } else {
            "Grow"
        };
        s.push(format!("{what} {} ({} -> {}){}", r.partition.path, fmt_size(r.old_size), fmt_size(r.new_size), if r.new_start != r.partition.start { ": copies all its data, do not interrupt" } else { "" }));
    }
    for (i, np) in plan.create.iter().enumerate() {
        let ent = plan.entries.iter().find(|x| x.src == Src::New(i));
        let kind = match np.kind {
            PKind::Primary => "",
            PKind::Extended => " extended",
            PKind::Logical => " logical",
        };
        let what = match ent {
            Some(x) => format!(
                "{}{}{}",
                x.mountpoint.as_deref().map(|m| format!("{m} ")).unwrap_or_default(),
                if x.mountpoint.as_deref() == Some("swap") { String::new() } else { x.fs.map(|f| f.name().to_string()).unwrap_or_default() },
                if x.crypt.is_some() { ", encrypted" } else { "" }
            ),
            None => match (&np.copy_of, np.role, np.kind) {
                (Some(c), ..) => format!("copy of {}", c.path),
                (_, _, PKind::Extended) => "container for logical partitions".to_string(),
                (_, Role::BiosGrub, _) => "BIOS boot".to_string(),
                _ => "unformatted".to_string(),
            },
        };
        s.push(format!("Create {} partition{kind}: {}", fmt_size(np.size), what.trim()));
    }
    for l in &plan.extra.labels {
        if let Src::Existing(p) = &l.target {
            s.push(format!("Label {p} \"{}\"", l.label));
        }
    }
    for f in &plan.extra.flags {
        if let Src::Existing(p) = &f.target {
            s.push(format!("{} flag '{}' on {p}", if f.on { "Set" } else { "Clear" }, f.flag));
        }
    }
    for c in &plan.extra.checks {
        s.push(format!("Check and repair the filesystem on {}", c.path));
    }
    for en in &plan.entries {
        if let Src::Existing(d) = &en.src {
            s.push(format!(
                "{} {} {}",
                if en.format { "Format" } else { "Keep" },
                d,
                en.mountpoint.as_deref().map(|m| format!("-> {m}")).unwrap_or_default()
            ));
        }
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
        delete: vec![], extra: Default::default(),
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
    // Shrink `pp` so that `give` bytes are freed at its end.
    let shrink_part = |pp: &str, give: u64| -> Res<(u64, u64, Shrink)> {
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
        let mut give = align_down(give, MIB);
        if give > max_give && give <= max_give + 2 * MIB {
            give = max_give; // rounding slack from the UI's "take everything" position
        }
        if give > max_give {
            return Err(format!("{pp} can give at most {} (asked {})", fmt_size(max_give), fmt_size(give)));
        }
        let new_end = align_down(p.end - give, MIB);
        if new_end < p.start + keep_min {
            return Err(format!("{pp} cannot shrink that far"));
        }
        Ok((new_end, align_down(p.end, MIB), Shrink { partition: p.path.clone(), number: p.number, fstype: p.fstype.clone(), start: p.start, old_size: p.size, new_size: new_end - p.start }))
    };
    let ext_check = |s: u64| -> Res<()> {
        if table == "msdos" {
            if let Some(ext) = disk.partitions.iter().find(|p| p.kind == "extended") {
                if s >= ext.start && s < ext.end {
                    return Err("this free space is inside an extended partition; pick other space".into());
                }
            }
        }
        Ok(())
    };
    let (region_start, region_end, shrink) = if let Some(fs) = free_start {
        // The new system sits at the END of the chosen free region. If it is bigger than
        // that region, the rest comes from the partition right before it (drag from free space).
        let f = disk.free.iter().find(|f| f.start == fs).ok_or("that free region does not exist (anymore)")?;
        let fs_a = align_up(f.start, MIB);
        let fe = align_down(f.end, MIB);
        let avail = fe.saturating_sub(fs_a);
        let mut total = if size_bytes == 0 { avail } else { align_down(size_bytes, MIB) };
        if total > avail && total <= avail + 2 * MIB {
            total = avail; // alignment slack: "take exactly the free space"
        }
        if total <= avail {
            ext_check(fe - total)?;
            (fe - total, fe, None)
        } else {
            let pp = partition.ok_or("this much space needs a partition to shrink next to the free space")?;
            let p = disk.partition(pp).ok_or_else(|| format!("{pp} is not on {}", disk.path))?;
            if f.start < p.end || f.start - p.end > 16 * MIB {
                return Err(format!("{pp} is not next to that free space"));
            }
            let (new_end, _, sh) = shrink_part(pp, total - (fe - align_down(p.end, MIB)))?;
            (new_end, fe, Some(sh))
        }
    } else if let Some(pp) = partition {
        let (new_end, pend, sh) = shrink_part(pp, size_bytes)?;
        (new_end, pend, Some(sh))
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
        delete: vec![], extra: Default::default(),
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

const MIN_ESP: u64 = 100 * MIB;
const MIN_BOOT: u64 = 256 * MIB;

fn role_for(mp: &str) -> Role {
    match mp {
        "/boot/efi" => Role::Esp,
        "bios_grub" => Role::BiosGrub,
        "/boot" => Role::Boot,
        "/home" => Role::Home,
        "swap" => Role::Swap,
        "/" => Role::Root,
        _ => Role::Data,
    }
}

struct EditOut {
    disks: Vec<Disk>,
    parts: Vec<NewPart>,
    entries: Vec<ManualEntry>,
    extra: EditExtras,
    delete: Vec<PartRef>,
}

#[derive(Clone, Debug)]
struct Item {
    id: String,
    start: u64,
    end: u64,
    kind: PKind,
    touched: bool,
}

fn kind_of(p: &Partition) -> PKind {
    match p.kind.as_str() {
        "extended" => PKind::Extended,
        "logical" => PKind::Logical,
        _ => PKind::Primary,
    }
}

/// Smallest size an existing filesystem can be shrunk to (with the safety margin), if known.
fn shrink_floor(p: &Partition) -> Option<u64> {
    p.min_size.map(|m| align_up(m + (m / 10).max(SHRINK_MARGIN), MIB))
}

/// Replay the editor's changes on a copy of the disks (new partitions are called
/// `new:<i>`), validate the final layout, and return what the job queue has to do.
fn apply_edit(ed: &ManualEdit, disks: &[Disk]) -> Res<EditOut> {
    let d = disks.iter().find(|d| d.path == ed.disk).ok_or_else(|| format!("unknown disk {}", ed.disk))?;
    if d.is_live_medium {
        return Err(format!("{} is the disk the live system booted from", d.path));
    }
    if d.in_use {
        return Err(format!("{} has mounted partitions or active swap; unmount them first", d.path));
    }
    let table = match ed.new_table.as_deref() {
        Some("gpt") => "gpt".to_string(),
        Some("msdos") => "msdos".to_string(),
        Some(t) => return Err(format!("unknown partition table type '{t}'")),
        None => d.table.clone().ok_or_else(|| format!("{} has no partition table: create one first", d.path))?,
    };
    let whole = ed.new_table.is_some();
    let top = if d.size > MIB { align_down(d.size - MIB, MIB) } else { 0 };

    // ── existing partitions: deletes ────────────────────────────────────────
    let mut deleted: Vec<&Partition> = Vec::new();
    if whole {
        deleted.extend(d.partitions.iter());
    } else {
        for path in &ed.delete {
            let p = d.partition(path).ok_or_else(|| format!("cannot delete {path}: not on {}", d.path))?;
            if p.in_use() {
                return Err(format!("{path} is in use"));
            }
            if deleted.iter().any(|x| x.path == p.path) {
                return Err(format!("{path} is deleted twice"));
            }
            deleted.push(p);
        }
        for e in deleted.iter().filter(|p| p.kind == "extended") {
            if d.partitions.iter().any(|l| l.kind == "logical" && l.start >= e.start && l.end <= e.end && !deleted.iter().any(|x| x.path == l.path)) {
                return Err(format!("{} still contains logical partitions; delete them first", e.path));
            }
        }
    }
    let was_deleted = |path: &str| deleted.iter().any(|x| x.path == path);

    let mut items: Vec<Item> = Vec::new();
    let mut vparts: Vec<Partition> = Vec::new();
    for p in d.partitions.iter().filter(|p| !was_deleted(&p.path)) {
        items.push(Item { id: p.path.clone(), start: p.start, end: p.end, kind: kind_of(p), touched: false });
        vparts.push(p.clone());
    }

    // ── resize / move ───────────────────────────────────────────────────────
    let mut extra = EditExtras::default();
    for r in &ed.resize {
        if whole {
            return Err("a new partition table has no existing partitions to resize".into());
        }
        let p = d.partition(&r.partition).ok_or_else(|| format!("cannot resize {}: not on {}", r.partition, d.path))?;
        if was_deleted(&p.path) {
            return Err(format!("{} is deleted; it cannot also be resized", p.path));
        }
        if extra.resize.iter().any(|x| x.partition.path == p.path) {
            return Err(format!("{} is resized twice", p.path));
        }
        if p.in_use() {
            return Err(format!("{} is in use (mounted or swap); unmount it first", p.path));
        }
        if r.start % MIB != 0 || r.size % MIB != 0 || r.size == 0 {
            return Err("resized partitions must start and end on a 1 MiB boundary".into());
        }
        let moved = r.start != p.start;
        let kind = kind_of(p);
        if moved && kind != PKind::Primary {
            return Err(format!("{} is a{} partition: it can be resized but not moved", p.path, if kind == PKind::Extended { "n extended" } else { " logical" }));
        }
        if r.start == p.start && r.size == p.size {
            continue; // nothing to do
        }
        let fs = p.fstype.to_ascii_lowercase();
        if kind != PKind::Extended {
            if r.size < p.size {
                match fs.as_str() {
                    "" | "swap" => {}
                    "ext2" | "ext3" | "ext4" | "ntfs" | "btrfs" => {
                        let floor = shrink_floor(p).ok_or_else(|| format!("cannot tell how small {} may become (filesystem not clean, hibernated or unreadable)", p.path))?;
                        if r.size < floor {
                            return Err(format!("{} holds {} of data: it cannot shrink below {}", p.path, fmt_size(p.min_size.unwrap_or(0)), fmt_size(floor)));
                        }
                    }
                    other => return Err(format!("cannot shrink a '{other}' filesystem (supported: ext2/3/4, NTFS, btrfs, swap)")),
                }
            } else if r.size > p.size && !matches!(fs.as_str(), "" | "swap" | "ext2" | "ext3" | "ext4" | "ntfs" | "btrfs" | "xfs") {
                return Err(format!("cannot grow a '{fs}' filesystem (supported: ext2/3/4, NTFS, btrfs, xfs, swap)"));
            }
        }
        extra.resize.push(ResizeOp { partition: PartRef { path: p.path.clone(), start: p.start }, fstype: fs, old_size: p.size, new_start: r.start, new_size: r.size });
        if let Some(it) = items.iter_mut().find(|i| i.id == p.path) {
            it.start = r.start;
            it.end = r.start + r.size;
            it.touched = true;
        }
        if let Some(v) = vparts.iter_mut().find(|v| v.path == p.path) {
            v.start = r.start;
            v.end = r.start + r.size;
            v.size = r.size;
            v.min_size = None;
        }
    }

    // ── labels, flags, checks (existing partitions) ─────────────────────────
    for l in &ed.labels {
        let p = d.partition(&l.partition).filter(|p| !was_deleted(&p.path)).ok_or_else(|| format!("cannot label {}: not a kept partition of {}", l.partition, d.path))?;
        if p.fstype.is_empty() {
            return Err(format!("{} has no filesystem to label", p.path));
        }
        extra.labels.push(LabelOp { target: Src::Existing(p.path.clone()), fstype: p.fstype.clone(), label: l.label.clone() });
    }
    for f in &ed.flags {
        let p = d.partition(&f.partition).filter(|p| !was_deleted(&p.path)).ok_or_else(|| format!("cannot set a flag on {}: not a kept partition of {}", f.partition, d.path))?;
        check_flag(&f.flag)?;
        extra.flags.push(FlagOp { target: Src::Existing(p.path.clone()), flag: f.flag.clone(), on: f.on });
    }
    for c in &ed.checks {
        let p = d.partition(c).filter(|p| !was_deleted(&p.path)).ok_or_else(|| format!("cannot check {c}: not a kept partition of {}", d.path))?;
        if p.in_use() {
            return Err(format!("{c} is in use"));
        }
        extra.checks.push(PartRef { path: p.path.clone(), start: p.start });
    }

    // ── new partitions ──────────────────────────────────────────────────────
    let mut news: Vec<&super::config::ManualNew> = ed.create.iter().collect();
    news.sort_by_key(|n| n.start);
    let mut parts: Vec<NewPart> = Vec::new();
    let mut entries: Vec<ManualEntry> = Vec::new();
    for n in &news {
        if n.start % MIB != 0 || n.size % MIB != 0 || n.size == 0 {
            return Err("new partitions must start and end on a 1 MiB boundary".into());
        }
        let end = n.start + n.size;
        let kind = match n.kind.as_str() {
            "" | "primary" => PKind::Primary,
            "extended" => PKind::Extended,
            "logical" => PKind::Logical,
            k => return Err(format!("unknown partition kind '{k}'")),
        };
        if kind != PKind::Primary && table != "msdos" {
            return Err("extended and logical partitions only exist on MBR disks".into());
        }
        let mp = n.mountpoint.as_str();
        if kind == PKind::Extended && (!mp.is_empty() || n.fs.is_some() || n.copy_of.is_some()) {
            return Err("an extended partition is only a container: it has no filesystem or mount point".into());
        }
        if !mp.is_empty() && mp != "bios_grub" && !valid_mountpoint(mp) {
            return Err(format!("invalid mount point '{mp}'"));
        }
        if mp == "bios_grub" && table != "gpt" {
            return Err("a BIOS boot partition only exists on GPT disks".into());
        }
        let need = match mp {
            "/boot/efi" => MIN_ESP,
            "/boot" => MIN_BOOT,
            _ => MIB,
        };
        if n.size < need {
            return Err(format!("{} partition is too small: {} (need {})", if mp.is_empty() { "new" } else { mp }, fmt_size(n.size), fmt_size(need)));
        }
        for f in &n.flags {
            check_flag(f)?;
        }
        let mut copy = None;
        if let Some(src) = &n.copy_of {
            let sp = d.partition(src).filter(|p| !was_deleted(&p.path)).ok_or_else(|| format!("cannot copy {src}: not a kept partition of {}", d.path))?;
            if extra.resize.iter().any(|r| r.partition.path == sp.path) {
                return Err(format!("{src} is also resized in this session; apply one change at a time"));
            }
            if sp.in_use() {
                return Err(format!("{src} is in use; unmount it before copying"));
            }
            if n.size < sp.size {
                return Err(format!("the copy needs at least {} (size of {src})", fmt_size(sp.size)));
            }
            if n.fs.is_some() {
                return Err("a copied partition keeps the filesystem of its source".into());
            }
            copy = Some(PartRef { path: sp.path.clone(), start: sp.start });
        }
        let idx = parts.len();
        let mut np = NewPart::new(role_for(mp), n.start, n.size);
        np.kind = kind;
        np.label = n.label.clone();
        np.copy_of = copy;
        np.flags = n.flags.clone();
        parts.push(np);
        items.push(Item { id: format!("new:{idx}"), start: n.start, end, kind, touched: true });
        let dev = format!("new:{idx}");
        let mut flags: Vec<String> = n.flags.clone();
        if mp == "bios_grub" && !flags.iter().any(|f| f == "bios_grub") {
            flags.push("bios_grub".into());
        }
        let src_fs = n.copy_of.as_ref().and_then(|s| d.partition(s)).map(|p| p.fstype.clone()).unwrap_or_default();
        vparts.push(Partition {
            path: dev.clone(),
            number: 0,
            start: n.start,
            end,
            size: n.size,
            fstype: if n.copy_of.is_some() { src_fs } else { n.fs.map(|f| f.name().to_string()).unwrap_or_default() },
            label: n.label.clone().unwrap_or_default(),
            uuid: String::new(),
            mountpoints: vec![],
            parttype: String::new(),
            flags,
            kind: match kind {
                PKind::Primary => "primary",
                PKind::Extended => "extended",
                PKind::Logical => "logical",
            }
            .into(),
            min_size: None,
            used: None,
            os: None,
        });
        if kind == PKind::Extended {
            continue;
        }
        // formatted (with or without a mount point), or kept as a copy that is mounted
        if n.copy_of.is_some() {
            if !mp.is_empty() && mp != "bios_grub" {
                entries.push(ManualEntry { device: dev, mountpoint: mp.into(), format: false, fs: None, encrypt: n.encrypt, label: None });
            }
        } else if (!mp.is_empty() && mp != "bios_grub") || n.fs.is_some() {
            entries.push(ManualEntry { device: dev, mountpoint: mp.into(), format: true, fs: n.fs, encrypt: n.encrypt, label: n.label.clone() });
        }
    }

    // ── final layout checks ─────────────────────────────────────────────────
    for it in items.iter().filter(|i| i.touched) {
        if it.start < MIB || it.end > top {
            return Err(format!("{} does not fit on the disk (usable range {} to {})", it.id, fmt_size(MIB), fmt_size(top)));
        }
    }
    let (mut tops, mut logicals): (Vec<&Item>, Vec<&Item>) = items.iter().partition(|i| i.kind != PKind::Logical);
    tops.sort_by_key(|i| i.start);
    logicals.sort_by_key(|i| i.start);
    for w in tops.windows(2) {
        if w[0].end > w[1].start {
            return Err(format!("{} and {} overlap", w[0].id, w[1].id));
        }
    }
    let limit = if table == "gpt" { 128 } else { 4 };
    if tops.len() > limit {
        return Err(format!("too many partitions: this {} table holds at most {limit} primary{} partitions", if table == "gpt" { "GPT" } else { "MBR" }, if table == "gpt" { "" } else { " (plus one extended)" }));
    }
    if tops.iter().filter(|i| i.kind == PKind::Extended).count() > 1 {
        return Err("an MBR disk can have only one extended partition".into());
    }
    let ext = tops.iter().find(|i| i.kind == PKind::Extended).cloned();
    for (n, l) in logicals.iter().enumerate() {
        let e = ext.ok_or_else(|| format!("{} is a logical partition but there is no extended partition", l.id))?;
        if l.start < e.start || l.end > e.end {
            return Err(format!("{} lies outside the extended partition", l.id));
        }
        if n > 0 && logicals[n - 1].end > l.start {
            return Err(format!("{} and {} overlap", logicals[n - 1].id, l.id));
        }
        if l.touched {
            let prev_end = if n > 0 { logicals[n - 1].end } else { e.start };
            if l.start < prev_end + MIB {
                return Err(format!("{}: logical partitions need 1 MiB of room in front of them for the extended boot record", l.id));
            }
        }
    }
    if d.partitions.iter().any(|p| p.kind == "extended") && whole {
        // fresh table: nothing to carry over
    }

    extra.kept = d
        .partitions
        .iter()
        .filter(|p| !was_deleted(&p.path))
        .map(|p| PartRef { path: p.path.clone(), start: extra.resize.iter().find(|r| r.partition.path == p.path).map(|r| r.new_start).unwrap_or(p.start) })
        .collect();
    let delete: Vec<PartRef> = if whole { vec![] } else { deleted.iter().map(|p| PartRef { path: p.path.clone(), start: p.start }).collect() };
    let mut vd = d.clone();
    vd.table = Some(table);
    vd.partitions = vparts;
    vd.partitions.sort_by_key(|p| p.start);
    let out = disks.iter().map(|x| if x.path == d.path { vd.clone() } else { x.clone() }).collect();
    Ok(EditOut { disks: out, parts, entries, extra, delete })
}

fn check_flag(f: &str) -> Res<()> {
    const OK: &[&str] = &["boot", "esp", "bios_grub", "lvm", "raid", "swap", "hidden", "msftdata", "msftres", "diag", "irst", "legacy_boot", "prep"];
    if OK.contains(&f) {
        Ok(())
    } else {
        Err(format!("unknown partition flag '{f}'"))
    }
}

fn plan_manual(entries: &[ManualEntry], bootdisk: Option<&str>, edit: Option<&ManualEdit>, disks: &[Disk], facts: &Facts) -> Res<Plan> {
    let (vdisks, new_parts, new_entries, extra, deleted) = match edit {
        Some(ed) => {
            let o = apply_edit(ed, disks)?;
            (o.disks, o.parts, o.entries, o.extra, o.delete)
        }
        None => (disks.to_vec(), vec![], vec![], EditExtras::default(), vec![]),
    };
    let disks = &vdisks[..];
    let all_entries: Vec<ManualEntry> = new_entries.into_iter().chain(entries.iter().cloned()).collect();
    let entries = &all_entries[..];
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
            if fs.map(|f| !f.posix()).unwrap_or(false) {
                return Err("root filesystem must be ext2/3/4, xfs, btrfs, f2fs or jfs".into());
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
            src: match e.device.strip_prefix("new:").and_then(|i| i.parse::<usize>().ok()) {
                Some(i) => Src::New(i),
                None => Src::Existing(e.device.clone()),
            },
            mountpoint: if mp.is_empty() { None } else { Some(mp) },
            fs,
            format: e.format,
            existing_fstype: part.fstype.clone(),
            crypt: if e.encrypt { Some(crypt_name(&e.mountpoint, out.len())) } else { None },
            label: e.label.clone(),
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
        disk: edit.map(|e| e.disk.clone()),
        new_table: edit.and_then(|e| e.new_table.clone()),
        shrink: None,
        delete: deleted,
        extra,
        create: new_parts,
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
    summarize_manual(&mut p, edit);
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
        Partitioning::Manual { entries, bootloader_disk, edit } => plan_manual(entries, bootloader_disk.as_deref(), edit.as_ref(), disks, facts),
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
    let mut ordered: Vec<&NewPart> = parts.iter().filter(|p| p.kind != PKind::Logical).collect();
    ordered.extend(parts.iter().filter(|p| p.kind == PKind::Logical));
    for p in ordered {
        let gpt = table == "gpt";
        if p.kind == PKind::Extended {
            s.push_str(&format!("start={}, size={}, type=5\n", p.start / ls, p.size / ls));
            continue;
        }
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
            (Role::Data, true) => ("L", ""),
            (Role::Data, false) => ("83", ""),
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
    use crate::installer::config::{ManualFlag, ManualLabel, ManualResize};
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
            used: None,
            os: None,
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
    fn alongside_drag_from_free_space_takes_free_plus_partition() {
        let d = win_disk(); // sda2 (NTFS, 400 GiB) followed by ~111 GiB free
        let free = d.free[0].clone();
        let run = |gib: u64, part: Option<&str>| {
            plan(
                &Partitioning::Alongside { disk: "/dev/sda".into(), partition: part.map(String::from), free_start: Some(free.start), size_bytes: gib * GIB },
                &SwapPolicy::default(),
                FsType::Ext4,
                &[d.clone()],
                &facts(true, 8 * GIB),
            )
        };
        // 150 GiB = all ~111 GiB of free space + ~39 GiB taken from Windows
        let p = run(150, Some("/dev/sda2")).unwrap();
        let sh = p.shrink.as_ref().expect("partition shrinks");
        let total: u64 = p.create.iter().map(|c| c.size).sum();
        assert!(total >= 148 * GIB && total <= 150 * GIB, "total {total}");
        assert_eq!(p.create[0].start, sh.start + sh.new_size);
        assert!(sh.old_size - sh.new_size >= 38 * GIB && sh.old_size - sh.new_size <= 41 * GIB);
        // 50 GiB fits in the free space: no shrink, placed at the end of it
        let q = run(50, None).unwrap();
        assert!(q.shrink.is_none());
        assert!(q.create.iter().map(|c| c.size).sum::<u64>() <= 50 * GIB);
        assert!(q.create.last().unwrap().start >= free.end - 51 * GIB);
        // more than free space with no partition named is refused; too much from Windows is refused
        assert!(run(150, None).is_err());
        assert!(run(450, Some("/dev/sda2")).is_err());
        // a partition that is not adjacent is refused
        assert!(run(150, Some("/dev/sda1")).is_err());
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
        ManualEntry { device: dev.into(), mountpoint: mp.into(), format, fs: None, encrypt: false, label: None }
    }

    #[test]
    fn manual_ok_and_errors() {
        let d = manual_disk();
        let ok = vec![me("/dev/sda1", "/boot/efi", false), me("/dev/sda2", "/", true), me("/dev/sda3", "swap", false), me("/dev/sda4", "/home", false)];
        let p = plan(&Partitioning::Manual { entries: ok.clone(), bootloader_disk: None, edit: None }, &SwapPolicy::default(), FsType::Ext4, &[d.clone()], &facts(true, 8 * GIB)).unwrap();
        assert_eq!(p.entries.len(), 4);
        // missing root
        let r = plan(&Partitioning::Manual { entries: vec![me("/dev/sda1", "/boot/efi", false)], bootloader_disk: None, edit: None }, &SwapPolicy::default(), FsType::Ext4, &[d.clone()], &facts(true, 8 * GIB));
        assert!(r.unwrap_err().contains("root"));
        // root not formatted
        let r = plan(&Partitioning::Manual { entries: vec![me("/dev/sda1", "/boot/efi", false), me("/dev/sda2", "/", false)], bootloader_disk: None, edit: None }, &SwapPolicy::default(), FsType::Ext4, &[d.clone()], &facts(true, 8 * GIB));
        assert!(r.is_err());
        // UEFI without ESP
        let r = plan(&Partitioning::Manual { entries: vec![me("/dev/sda2", "/", true)], bootloader_disk: None, edit: None }, &SwapPolicy::default(), FsType::Ext4, &[d.clone()], &facts(true, 8 * GIB));
        assert!(r.unwrap_err().contains("EFI"));
        // BIOS on GPT without bios_grub
        let r = plan(&Partitioning::Manual { entries: vec![me("/dev/sda2", "/", true)], bootloader_disk: None, edit: None }, &SwapPolicy::default(), FsType::Ext4, &[d.clone()], &facts(false, 8 * GIB));
        assert!(r.unwrap_err().contains("bios_grub"));
        // duplicate mount point
        let r = plan(&Partitioning::Manual { entries: vec![me("/dev/sda1", "/boot/efi", false), me("/dev/sda2", "/", true), me("/dev/sda4", "/", true)], bootloader_disk: None, edit: None }, &SwapPolicy::default(), FsType::Ext4, &[d.clone()], &facts(true, 8 * GIB));
        assert!(r.is_err());
        // mounted partition refused
        let mut d2 = d;
        d2.partitions[1].mountpoints = vec!["/mnt".into()];
        let r = plan(&Partitioning::Manual { entries: ok, bootloader_disk: None, edit: None }, &SwapPolicy::default(), FsType::Ext4, &[d2], &facts(true, 8 * GIB));
        assert!(r.is_err());
    }

    #[test]
    fn sfdisk_scripts() {
        let parts = vec![
            NewPart::new(Role::Esp, MIB, ESP_SIZE),
            NewPart::new(Role::Root, MIB + ESP_SIZE, 10 * GIB),
            NewPart::new(Role::Swap, MIB + ESP_SIZE + 10 * GIB, 4 * GIB),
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
        let r = plan_with(&Partitioning::Manual { entries: vec![esp.clone(), root.clone()], bootloader_disk: None, edit: None }, &PlanOpts::default(), &[d.clone()], &facts(true, 8 * GIB));
        assert!(r.unwrap_err().contains("/boot"));
        let boot = me("/dev/sda3", "/boot", true);
        let p = plan_with(&Partitioning::Manual { entries: vec![esp, root, boot], bootloader_disk: None, edit: None }, &PlanOpts::default(), &[d.clone()], &facts(true, 8 * GIB)).unwrap();
        assert!(p.encrypted);
        let mut bad = me("/dev/sda3", "/boot", true);
        bad.encrypt = true;
        assert!(plan_with(&Partitioning::Manual { entries: vec![bad], bootloader_disk: None, edit: None }, &PlanOpts::default(), &[d], &facts(true, 8 * GIB)).is_err());
    }

    // ── visual editor ───────────────────────────────────────────────────────
    use crate::installer::config::{ManualEdit, ManualNew};

    fn mn(start_mib: u64, size_mib: u64, mp: &str) -> ManualNew {
        ManualNew { start: start_mib * MIB, size: size_mib * MIB, mountpoint: mp.into(), fs: None, encrypt: false, kind: String::new(), label: None, copy_of: None, flags: vec![] }
    }
    fn edit_plan(ed: ManualEdit, entries: Vec<ManualEntry>, d: Disk, efi: bool) -> Res<Plan> {
        plan_with(&Partitioning::Manual { entries, bootloader_disk: None, edit: Some(ed) }, &PlanOpts::default(), &[d], &facts(efi, 8 * GIB))
    }
    fn blank_edit(table: &str, create: Vec<ManualNew>) -> ManualEdit {
        ManualEdit { disk: "/dev/sda".into(), new_table: Some(table.into()), create, ..Default::default() }
    }
    fn disk_with_two() -> Disk {
        let mut d = disk(100 * GIB);
        d.table = Some("gpt".into());
        d.partitions = vec![part(1, MIB, 512 * MIB, "vfat", None), part(2, 513 * MIB, 60 * GIB, "ext4", None)];
        d.free = vec![FreeSpace { start: 513 * MIB + 60 * GIB, end: 100 * GIB - MIB, size: 40 * GIB - 514 * MIB }];
        d
    }

    #[test]
    fn editor_new_table_layout() {
        let ed = blank_edit("gpt", vec![mn(1, 512, "/boot/efi"), mn(513, 40 * 1024, "/"), mn(513 + 40 * 1024, 4096, "swap")]);
        let p = edit_plan(ed, vec![], disk_with_two(), true).unwrap();
        assert_eq!(p.disk.as_deref(), Some("/dev/sda"));
        assert_eq!(p.new_table.as_deref(), Some("gpt"));
        assert_eq!(p.create.len(), 3);
        assert_eq!(p.create[0].role, Role::Esp);
        assert_eq!(p.create[2].role, Role::Swap);
        assert_eq!(p.entries.iter().filter(|e| matches!(e.src, Src::New(_))).count(), 3);
        assert!(p.entries.iter().find(|e| e.mountpoint.as_deref() == Some("/boot/efi")).unwrap().fs == Some(FsType::Vfat));
        assert!(p.summary.iter().any(|l| l.contains("new GPT")));
    }

    #[test]
    fn editor_delete_and_recreate() {
        // delete sda2 (60 GiB) and make a 30 GiB root + 30 GiB /home in its place; keep the ESP
        let ed = ManualEdit {
            disk: "/dev/sda".into(), new_table: None, delete: vec!["/dev/sda2".into()],
            create: vec![mn(513, 30 * 1024, "/"), mn(513 + 30 * 1024, 30 * 1024, "/home")],
            ..Default::default()
        };
        let esp = ManualEntry { device: "/dev/sda1".into(), mountpoint: "/boot/efi".into(), format: false, fs: None, encrypt: false, label: None };
        let p = edit_plan(ed, vec![esp], disk_with_two(), true).unwrap();
        assert_eq!(p.delete.iter().map(|d| d.path.clone()).collect::<Vec<_>>(), vec!["/dev/sda2".to_string()]);
        assert_eq!(p.new_table, None);
        assert_eq!(p.create.len(), 2);
        // an entry that still points at the deleted partition is rejected
        let ed = ManualEdit { disk: "/dev/sda".into(), new_table: None, delete: vec!["/dev/sda2".into()], create: vec![mn(513, 30 * 1024, "/")], ..Default::default() };
        let bad = ManualEntry { device: "/dev/sda2".into(), mountpoint: "/home".into(), format: true, fs: None, encrypt: false, label: None };
        let esp = ManualEntry { device: "/dev/sda1".into(), mountpoint: "/boot/efi".into(), format: false, fs: None, encrypt: false, label: None };
        assert!(edit_plan(ed, vec![esp, bad], disk_with_two(), true).is_err());
    }

    #[test]
    fn editor_rejects_bad_geometry() {
        let esp = |m: u64| mn(1, m, "/boot/efi");
        // does not fit on the disk
        assert!(edit_plan(blank_edit("gpt", vec![esp(512), mn(513, 200 * 1024, "/")]), vec![], disk_with_two(), true).is_err());
        // overlap
        assert!(edit_plan(blank_edit("gpt", vec![esp(512), mn(256, 40 * 1024, "/")]), vec![], disk_with_two(), true).is_err());
        // not aligned
        let mut n = mn(513, 40 * 1024, "/");
        n.start += 512;
        assert!(edit_plan(blank_edit("gpt", vec![esp(512), n]), vec![], disk_with_two(), true).is_err());
        // free space in an existing table only starts after the kept partitions
        let ed = ManualEdit { disk: "/dev/sda".into(), new_table: None, delete: vec![], create: vec![mn(600, 10 * 1024, "/")], ..Default::default() };
        assert!(edit_plan(ed, vec![], disk_with_two(), true).is_err());
        // too small
        assert!(edit_plan(blank_edit("gpt", vec![esp(50), mn(513, 40 * 1024, "/")]), vec![], disk_with_two(), true).is_err());
        assert!(edit_plan(blank_edit("gpt", vec![esp(512), mn(513, 4096, "/")]), vec![], disk_with_two(), true).is_err());
    }

    // ── GParted-style operations ─────────────────────────────────────────────
    fn rs(path: &str, start_mib: u64, size_mib: u64) -> ManualResize {
        ManualResize { partition: path.into(), start: start_mib * MIB, size: size_mib * MIB }
    }
    fn mem(dev: &str, mp: &str) -> ManualEntry {
        ManualEntry { device: dev.into(), mountpoint: mp.into(), format: false, fs: None, encrypt: false, label: None }
    }
    /// ESP, 60 GiB ext4 (3 GiB of data), 30 GiB NTFS, 10 GiB free at the end.
    fn disk_resizable() -> Disk {
        let mut d = disk(100 * GIB);
        d.table = Some("gpt".into());
        d.partitions = vec![
            part(1, MIB, 512 * MIB, "vfat", None),
            part(2, 513 * MIB, 40 * GIB, "ext4", Some(3 * GIB)),
            part(3, 513 * MIB + 40 * GIB, 30 * GIB, "ntfs", Some(8 * GIB)),
        ];
        d.free = vec![FreeSpace { start: 513 * MIB + 70 * GIB, end: 100 * GIB - MIB, size: 30 * GIB - 514 * MIB }];
        d
    }
    fn resize_edit(r: Vec<ManualResize>) -> ManualEdit {
        ManualEdit { disk: "/dev/sda".into(), resize: r, ..Default::default() }
    }
    fn keep_plan(ed: ManualEdit, d: Disk) -> Res<Plan> {
        edit_plan(ed, vec![mem("/dev/sda1", "/boot/efi"), ManualEntry { format: true, ..mem("/dev/sda2", "/") }], d, true)
    }

    #[test]
    fn editor_shrink_grow_and_move() {
        // shrink ntfs by 10 GiB (ok), then the ext4 root is formatted anyway to satisfy the layout checks
        let mut root = mem("/dev/sda2", "/");
        root.format = true;
        let run = |r: Vec<ManualResize>| edit_plan(resize_edit(r), vec![mem("/dev/sda1", "/boot/efi"), root.clone()], disk_resizable(), true);
        let p = run(vec![rs("/dev/sda3", 513 + 40 * 1024, 20 * 1024)]).unwrap();
        assert_eq!(p.extra.resize.len(), 1);
        assert!(p.summary.iter().any(|l| l.starts_with("Shrink /dev/sda3")));
        // below the filesystem's minimum + margin
        assert!(run(vec![rs("/dev/sda3", 513 + 40 * 1024, 8 * 1024)]).is_err());
        // grow ext4 into the gap after shrinking ntfs and moving it right
        let p = run(vec![rs("/dev/sda3", 513 + 50 * 1024, 20 * 1024), rs("/dev/sda2", 513, 50 * 1024)]).unwrap();
        assert_eq!(p.extra.resize.len(), 2);
        assert!(p.summary.iter().any(|l| l.starts_with("Move and resize /dev/sda3") && l.contains("do not interrupt")));
        // overlap with a neighbour is refused
        assert!(run(vec![rs("/dev/sda2", 513, 45 * 1024)]).unwrap_err().contains("overlap"));
        // unaligned and out-of-disk values
        assert!(run(vec![ManualResize { partition: "/dev/sda3".into(), start: 513 * MIB + 40 * GIB, size: 10 * GIB + 7 }]).is_err());
        assert!(run(vec![rs("/dev/sda3", 513 + 40 * 1024, 90 * 1024)]).is_err());
        // an untouched resize entry is a no-op
        let p = run(vec![rs("/dev/sda3", 513 + 40 * 1024, 30 * 1024)]).unwrap();
        assert!(p.extra.resize.is_empty());
    }

    #[test]
    fn editor_resize_filesystem_limits() {
        let mut d = disk_resizable();
        d.partitions[2].fstype = "f2fs".into();
        d.partitions[2].min_size = None;
        let r = |d: &Disk, size_gib: u64| keep_plan(resize_edit(vec![rs("/dev/sda3", 513 + 40 * 1024, size_gib * 1024)]), d.clone());
        assert!(r(&d, 20).unwrap_err().contains("cannot shrink"));
        assert!(r(&d, 35).unwrap_err().contains("cannot grow"));
        // a partition with no filesystem can change freely, a mounted one cannot
        d.partitions[2].fstype = String::new();
        assert!(r(&d, 20).is_ok());
        d.partitions[2].mountpoints = vec!["/mnt".into()];
        d.in_use = true;
        assert!(r(&d, 20).is_err());
    }

    #[test]
    fn editor_extended_and_logical() {
        let mut d = disk(100 * GIB);
        d.table = Some("msdos".into());
        d.partitions = vec![part(1, MIB, 40 * GIB, "ext4", None)];
        d.free = vec![FreeSpace { start: MIB + 40 * GIB, end: 100 * GIB - MIB, size: 60 * GIB - 2 * MIB }];
        let ext = |s: u64, sz: u64| ManualNew { kind: "extended".into(), ..mn(s, sz, "") };
        let log = |s: u64, sz: u64, mp: &str, fs: Option<FsType>| ManualNew { kind: "logical".into(), fs, ..mn(s, sz, mp) };
        let ed = |create: Vec<ManualNew>| ManualEdit { disk: "/dev/sda".into(), create, ..Default::default() };
        let run = |create: Vec<ManualNew>| edit_plan(ed(create), vec![ManualEntry { format: true, ..mem("/dev/sda1", "/") }], d.clone(), false);
        // extended with two logicals: one formatted data partition and one swap
        let base = 41 * 1024 + 1;
        let p = run(vec![ext(base, 50 * 1024), log(base + 1, 20 * 1024, "", Some(FsType::Ntfs)), log(base + 20 * 1024 + 2, 4096, "swap", None)]);
        let p = p.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(p.create.iter().filter(|c| c.kind == PKind::Logical).count(), 2);
        assert!(p.summary.iter().any(|l| l.contains("extended")));
        assert!(p.entries.iter().any(|e| e.mountpoint.is_none() && e.fs == Some(FsType::Ntfs) && e.format));
        // a logical partition without an extended partition, or outside it
        assert!(run(vec![log(base, 1024, "", Some(FsType::Ext4))]).unwrap_err().contains("no extended"));
        assert!(run(vec![ext(base, 10 * 1024), log(base + 20 * 1024, 1024, "", None)]).unwrap_err().contains("outside"));
        // no room for the extended boot record
        assert!(run(vec![ext(base, 10 * 1024), log(base, 1024, "", None)]).unwrap_err().contains("extended boot record"));
        // extended on GPT is refused; two extended partitions are refused
        let mut g = d.clone();
        g.table = Some("gpt".into());
        assert!(edit_plan(ed(vec![ext(base, 1024)]), vec![ManualEntry { format: true, ..mem("/dev/sda1", "/") }], g, true).is_err());
        assert!(run(vec![ext(base, 1024), ext(base + 2048, 1024)]).is_err());
        // formatted partitions on MBR never exceed 4 primary
        assert!(d.partitions.len() < 4);
    }

    #[test]
    fn editor_copy_labels_flags_checks() {
        let d = disk_resizable();
        let copy = ManualNew { copy_of: Some("/dev/sda3".into()), ..mn(513 + 70 * 1024, 30 * 1024 - 1, "") };
        let mut root = mem("/dev/sda2", "/");
        root.format = true;
        let run = |create: Vec<ManualNew>, labels: Vec<ManualLabel>, flags: Vec<ManualFlag>, checks: Vec<String>| {
            edit_plan(ManualEdit { disk: "/dev/sda".into(), create, labels, flags, checks, ..Default::default() }, vec![mem("/dev/sda1", "/boot/efi"), root.clone()], d.clone(), true)
        };
        // the copy must be at least as big as its source (30 GiB) and must fit
        assert!(run(vec![copy.clone()], vec![], vec![], vec![]).is_err());
        let small = ManualNew { size: 10 * GIB, ..copy.clone() };
        assert!(run(vec![small], vec![], vec![], vec![]).unwrap_err().contains("at least"));
        let ok = run(vec![ManualNew { start: 513 * MIB + 70 * GIB, size: 29 * GIB, ..copy.clone() }], vec![], vec![], vec![]);
        assert!(ok.is_err()); // 29 GiB < 30 GiB source
        let mut big = d.clone();
        big.partitions[2].size = 20 * GIB;
        big.partitions[2].end = big.partitions[2].start + 20 * GIB;
        big.free[0].start = big.partitions[2].end;
        let q = edit_plan(
            ManualEdit { disk: "/dev/sda".into(), create: vec![ManualNew { start: 513 * MIB + 60 * GIB, size: 25 * GIB, ..copy.clone() }], ..Default::default() },
            vec![mem("/dev/sda1", "/boot/efi"), root.clone()],
            big,
            true,
        )
        .unwrap();
        assert_eq!(q.create[0].copy_of.as_ref().unwrap().path, "/dev/sda3");
        assert!(q.summary.iter().any(|l| l.contains("copy of /dev/sda3")));
        // labels, flags, checks
        let l = ManualLabel { partition: "/dev/sda3".into(), label: "Games".into() };
        let f = ManualFlag { partition: "/dev/sda3".into(), flag: "msftdata".into(), on: true };
        let p = run(vec![], vec![l.clone()], vec![f], vec!["/dev/sda3".into()]).unwrap();
        assert_eq!((p.extra.labels.len(), p.extra.flags.len(), p.extra.checks.len()), (1, 1, 1));
        assert!(run(vec![], vec![], vec![ManualFlag { partition: "/dev/sda3".into(), flag: "bogus".into(), on: true }], vec![]).is_err());
        assert!(run(vec![], vec![ManualLabel { partition: "/dev/sda9".into(), label: "x".into() }], vec![], vec![]).is_err());
    }

    #[test]
    fn editor_formatted_partition_without_mount_point() {
        let d = disk_resizable();
        let ed = ManualEdit { disk: "/dev/sda".into(), create: vec![ManualNew { fs: Some(FsType::Exfat), label: Some("USB".into()), ..mn(513 + 70 * 1024, 10 * 1024, "") }], ..Default::default() };
        let mut root = mem("/dev/sda2", "/");
        root.format = true;
        let p = edit_plan(ed, vec![mem("/dev/sda1", "/boot/efi"), root], d, true).unwrap();
        let e = p.entries.iter().find(|e| e.src == Src::New(0)).unwrap();
        assert!(e.format && e.mountpoint.is_none() && e.fs == Some(FsType::Exfat) && e.label.as_deref() == Some("USB"));
    }

    #[test]
    fn editor_mbr_limits_and_bios_grub() {
        let five: Vec<ManualNew> = (0..5).map(|i| mn(1 + i * 10 * 1024, 10 * 1024, if i == 0 { "/" } else { "" })).collect();
        assert!(edit_plan(blank_edit("msdos", five), vec![], disk_with_two(), false).is_err());
        // BIOS + GPT needs a bios_grub partition; the editor can create one
        let no = blank_edit("gpt", vec![mn(1, 40 * 1024, "/")]);
        assert!(edit_plan(no, vec![], disk_with_two(), false).is_err());
        let yes = blank_edit("gpt", vec![mn(1, 2, "bios_grub"), mn(3, 40 * 1024, "/")]);
        let p = edit_plan(yes, vec![], disk_with_two(), false).unwrap();
        assert_eq!(p.create[0].role, Role::BiosGrub);
        assert_eq!(p.entries.len(), 1);
        assert!(matches!(p.boot, BootTarget::Bios { .. }));
        // bios_grub on MBR makes no sense
        assert!(edit_plan(blank_edit("msdos", vec![mn(1, 2, "bios_grub"), mn(3, 40 * 1024, "/")]), vec![], disk_with_two(), false).is_err());
        // MBR + BIOS is fine without it
        assert!(edit_plan(blank_edit("msdos", vec![mn(1, 40 * 1024, "/")]), vec![], disk_with_two(), false).is_ok());
    }

    #[test]
    fn editor_refuses_busy_or_live_disks() {
        let mut d = disk_with_two();
        d.in_use = true;
        assert!(edit_plan(blank_edit("gpt", vec![mn(1, 512, "/boot/efi"), mn(513, 40 * 1024, "/")]), vec![], d, true).is_err());
        let mut d = disk_with_two();
        d.is_live_medium = true;
        assert!(edit_plan(blank_edit("gpt", vec![mn(1, 512, "/boot/efi"), mn(513, 40 * 1024, "/")]), vec![], d, true).is_err());
    }
}
