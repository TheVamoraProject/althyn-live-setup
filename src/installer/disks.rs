//! Disk discovery: lsblk (devices, filesystems, mounts) + parted (geometry and
//! free space). Parsers are pure functions so they are unit-tested.

use super::sys::Runner;
use super::Res;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MIB: u64 = 1 << 20;
pub const GIB: u64 = 1 << 30;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Partition {
    pub path: String,
    pub number: u32,
    /// Byte offsets; `end` is exclusive.
    pub start: u64,
    pub end: u64,
    pub size: u64,
    pub fstype: String,
    pub label: String,
    pub uuid: String,
    pub mountpoints: Vec<String>,
    /// GPT type GUID (lowercase) or MBR type byte as lsblk reports it.
    pub parttype: String,
    /// parted flags: boot, esp, bios_grub, ...
    pub flags: Vec<String>,
    /// "primary" | "logical" | "extended" (MBR); "primary" on GPT.
    pub kind: String,
    /// Smallest size the filesystem can be shrunk to (bytes), when known.
    pub min_size: Option<u64>,
    /// Bytes in use inside the filesystem, when it can be told cheaply (probe only).
    #[serde(default)]
    pub used: Option<u64>,
    /// Operating system / role detected on this partition (probe only).
    #[serde(default)]
    pub os: Option<super::osdetect::OsTag>,
}

impl Partition {
    pub fn is_esp(&self) -> bool {
        self.flags.iter().any(|f| f == "esp")
            || self.parttype.eq_ignore_ascii_case("c12a7328-f81f-11d2-ba4b-00a0c93ec93b")
            || (self.parttype.eq_ignore_ascii_case("0xef"))
    }
    pub fn is_bios_grub(&self) -> bool {
        self.flags.iter().any(|f| f == "bios_grub") || self.parttype.eq_ignore_ascii_case("21686148-6449-6e6f-744e-656564454649")
    }
    pub fn in_use(&self) -> bool {
        !self.mountpoints.is_empty()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct FreeSpace {
    pub start: u64,
    pub end: u64,
    pub size: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Disk {
    pub path: String,
    pub model: String,
    pub size: u64,
    pub removable: bool,
    pub transport: String,
    /// "gpt" | "msdos" | None (no partition table)
    pub table: Option<String>,
    pub logical_sector: u64,
    pub partitions: Vec<Partition>,
    pub free: Vec<FreeSpace>,
    /// Something on this disk is mounted (e.g. the live medium) or swapped on.
    pub in_use: bool,
    /// The disk the live system was booted from.
    pub is_live_medium: bool,
}

impl Disk {
    pub fn partition(&self, path: &str) -> Option<&Partition> {
        self.partitions.iter().find(|p| p.path == path)
    }
}

/// Device node of partition `n` of `disk` (`/dev/sda` -> `/dev/sda1`, `/dev/nvme0n1` -> `/dev/nvme0n1p1`).
pub fn partition_path(disk: &str, n: u32) -> String {
    if disk.chars().last().map(|c| c.is_ascii_digit()).unwrap_or(false) {
        format!("{disk}p{n}")
    } else {
        format!("{disk}{n}")
    }
}

/// Partition number from a device path (`/dev/sda3` -> 3, `/dev/nvme0n1p2` -> 2).
pub fn trailing_number(path: &str) -> u32 {
    let digits: String = path.chars().rev().take_while(|c| c.is_ascii_digit()).collect::<Vec<_>>().into_iter().rev().collect();
    digits.parse().unwrap_or(0)
}

fn flex_u64(v: &Value) -> u64 {
    match v {
        Value::Number(n) => n.as_u64().unwrap_or(0),
        Value::String(s) => s.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

fn flex_str(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

fn flex_bool(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::String(s) => s == "1" || s == "true",
        Value::Number(n) => n.as_u64().unwrap_or(0) != 0,
        _ => false,
    }
}

fn mountpoints(v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    match v {
        Value::Array(a) => {
            for m in a {
                if let Some(s) = m.as_str() {
                    if !s.is_empty() {
                        out.push(s.to_string());
                    }
                }
            }
        }
        Value::String(s) if !s.is_empty() => out.push(s.clone()),
        _ => {}
    }
    out
}

/// lsblk columns we need; keep in sync with [`parse_lsblk`].
pub const LSBLK_COLS: &str = "NAME,PATH,SIZE,TYPE,FSTYPE,LABEL,UUID,MOUNTPOINTS,PTTYPE,PARTTYPE,PARTN,RM,MODEL,RO,TRAN,START";

/// One block device node from lsblk with its children flattened.
#[derive(Debug, Clone)]
struct Node {
    path: String,
    size: u64,
    typ: String,
    fstype: String,
    label: String,
    uuid: String,
    mounts: Vec<String>,
    parttype: String,
    partn: u32,
    rm: bool,
    model: String,
    ro: bool,
    tran: String,
    start_sectors: u64,
    children: Vec<Node>,
}

fn node_from(v: &Value) -> Node {
    Node {
        path: flex_str(&v["path"]),
        size: flex_u64(&v["size"]),
        typ: flex_str(&v["type"]),
        fstype: flex_str(&v["fstype"]),
        label: flex_str(&v["label"]),
        uuid: flex_str(&v["uuid"]),
        mounts: if v.get("mountpoints").is_some() { mountpoints(&v["mountpoints"]) } else { mountpoints(&v["mountpoint"]) },
        parttype: flex_str(&v["parttype"]),
        partn: {
            let n = flex_u64(&v["partn"]) as u32;
            if n > 0 { n } else { trailing_number(&flex_str(&v["path"])) }
        },
        rm: flex_bool(&v["rm"]),
        model: flex_str(&v["model"]).trim().to_string(),
        ro: flex_bool(&v["ro"]),
        tran: flex_str(&v["tran"]),
        start_sectors: flex_u64(&v["start"]),
        children: v["children"].as_array().map(|a| a.iter().map(node_from).collect()).unwrap_or_default(),
    }
}

fn collect_mounts(n: &Node, out: &mut Vec<String>) {
    out.extend(n.mounts.iter().cloned());
    for c in &n.children {
        collect_mounts(c, out);
    }
}

fn collect_fs(n: &Node, out: &mut Vec<String>) {
    out.push(n.fstype.clone());
    for c in &n.children {
        collect_fs(c, out);
    }
}

fn is_live_mount(m: &str) -> bool {
    m == "/cdrom" || m.starts_with("/run/live") || m.starts_with("/usr/lib/live/mount") || m.starts_with("/lib/live/mount") || m.starts_with("/run/archiso")
}

/// Parse `lsblk -J -b -p -o <LSBLK_COLS>` into disks (no geometry yet).
/// `include_loop` also lists loop devices (used by tests).
pub fn parse_lsblk(json: &str, include_loop: bool) -> Res<Vec<Disk>> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("bad lsblk output: {e}"))?;
    let mut disks = Vec::new();
    for d in v["blockdevices"].as_array().ok_or("lsblk: no blockdevices")? {
        let n = node_from(d);
        let wanted = n.typ == "disk" || (include_loop && n.typ == "loop");
        if !wanted || n.size == 0 || n.ro && n.typ != "loop" {
            continue;
        }
        if n.path.starts_with("/dev/zram") || n.path.starts_with("/dev/ram") {
            continue;
        }
        let mut mounts = Vec::new();
        collect_mounts(&n, &mut mounts);
        let mut fss = Vec::new();
        collect_fs(&n, &mut fss);
        let live = mounts.iter().any(|m| is_live_mount(m)) || fss.iter().any(|f| f == "iso9660");
        let partitions = n
            .children
            .iter()
            .filter(|c| c.typ == "part")
            .map(|c| Partition {
                path: c.path.clone(),
                number: c.partn,
                start: c.start_sectors * 512,
                end: c.start_sectors * 512 + c.size,
                size: c.size,
                fstype: c.fstype.clone(),
                label: c.label.clone(),
                uuid: c.uuid.clone(),
                mountpoints: {
                    let mut m = Vec::new();
                    collect_mounts(c, &mut m);
                    m
                },
                parttype: c.parttype.clone(),
                flags: Vec::new(),
                kind: "primary".into(),
                min_size: None,
                used: None,
                os: None,
            })
            .collect();
        disks.push(Disk {
            path: n.path.clone(),
            model: n.model.clone(),
            size: n.size,
            removable: n.rm,
            transport: n.tran.clone(),
            table: None,
            logical_sector: 512,
            partitions,
            free: Vec::new(),
            in_use: !mounts.is_empty(),
            is_live_medium: live,
        });
    }
    Ok(disks)
}

/// Rows from `parted -sm <disk> unit B print free`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PartedInfo {
    pub table: Option<String>,
    pub logical_sector: u64,
    /// (number, start, end_exclusive, kind, flags)
    pub parts: Vec<(u32, u64, u64, String, Vec<String>)>,
    pub free: Vec<FreeSpace>,
}

fn b(s: &str) -> u64 {
    s.trim_end_matches('B').parse().unwrap_or(0)
}

pub fn parse_parted(out: &str, disk_size: u64) -> PartedInfo {
    let mut info = PartedInfo { logical_sector: 512, ..Default::default() };
    for line in out.lines() {
        let line = line.trim().trim_end_matches(';');
        if line.is_empty() || line == "BYT" {
            continue;
        }
        let f: Vec<&str> = line.split(':').collect();
        if line.starts_with('/') {
            // /dev/sda:size:transport:logical:physical:table:model:
            if f.len() >= 6 {
                info.logical_sector = f[3].parse().unwrap_or(512);
                info.table = match f[5] {
                    "gpt" => Some("gpt".into()),
                    "msdos" => Some("msdos".into()),
                    _ => None,
                };
            }
            continue;
        }
        if f.len() >= 5 && f[4] == "free" {
            let (s, e) = (b(f[1]), b(f[2]) + 1);
            if e > s {
                info.free.push(FreeSpace { start: s, end: e, size: e - s });
            }
            continue;
        }
        if f.len() >= 7 {
            let n: u32 = f[0].parse().unwrap_or(0);
            let flags: Vec<String> = f[6].split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect();
            let kind = if info.table.as_deref() == Some("msdos") && !f[5].is_empty() { f[5].to_string() } else { "primary".into() };
            info.parts.push((n, b(f[1]), b(f[2]) + 1, kind, flags));
        }
    }
    if info.table.is_none() && info.parts.is_empty() && info.free.is_empty() && disk_size > 2 * MIB {
        info.free.push(FreeSpace { start: MIB, end: disk_size - MIB, size: disk_size - 2 * MIB });
    }
    info
}

/// Smallest size an ext2/3/4 or NTFS filesystem can shrink to, if it can be determined.
pub fn fs_min_size(rn: &Runner, path: &str, fstype: &str) -> Option<u64> {
    match fstype {
        "ext2" | "ext3" | "ext4" => {
            let (ok, out, _) = rn.query_any("resize2fs", &["-P", path]).ok()?;
            if !ok {
                return None;
            }
            let blocks: u64 = out.lines().find_map(|l| l.strip_prefix("Estimated minimum size of the filesystem:"))?.trim().parse().ok()?;
            let (_, tl, _) = rn.query_any("tune2fs", &["-l", path]).ok()?;
            let bs: u64 = tl.lines().find_map(|l| l.strip_prefix("Block size:"))?.trim().parse().ok()?;
            Some(blocks * bs)
        }
        "ntfs" | "ntfs3" => {
            let (ok, out, err) = rn.query_any("ntfsresize", &["--info", "--force", "--no-progress-bar", path]).ok()?;
            if !ok {
                return None;
            }
            parse_ntfs_min(&format!("{out}\n{err}"))
        }
        _ => None,
    }
}

/// Bytes used inside a filesystem: mounted -> df; ext2/3/4 and NTFS -> their tools.
pub fn fs_used(rn: &Runner, p: &Partition) -> Option<u64> {
    if !p.mountpoints.is_empty() && p.mountpoints[0] != "[SWAP]" {
        let (ok, out, _) = rn.query_any("df", &["-B1", "--output=used", &p.path]).ok()?;
        if ok {
            return out.lines().nth(1)?.trim().parse().ok();
        }
    }
    match p.fstype.as_str() {
        "ext2" | "ext3" | "ext4" => {
            let (ok, out, _) = rn.query_any("tune2fs", &["-l", &p.path]).ok()?;
            if !ok {
                return None;
            }
            let get = |k: &str| -> Option<u64> { out.lines().find_map(|l| l.strip_prefix(k))?.trim().parse().ok() };
            Some(get("Block count:")?.saturating_sub(get("Free blocks:")?) * get("Block size:")?)
        }
        "ntfs" | "ntfs3" => {
            let (ok, out, err) = rn.query_any("ntfsresize", &["--info", "--force", "--no-progress-bar", &p.path]).ok()?;
            if !ok {
                return None;
            }
            let t = format!("{out}\n{err}");
            let l = t.lines().find(|l| l.trim().starts_with("Space in use"))?;
            let n: f64 = l.split(':').nth(1)?.split_whitespace().next()?.parse().ok()?;
            Some((n * 1_000_000.0) as u64)
        }
        _ => None,
    }
}

pub fn parse_ntfs_min(text: &str) -> Option<u64> {
    for l in text.lines() {
        if let Some(rest) = l.trim().strip_prefix("You might resize at ") {
            return rest.split_whitespace().next()?.parse().ok();
        }
    }
    None
}

fn read_swaps() -> Vec<String> {
    std::fs::read_to_string("/proc/swaps")
        .unwrap_or_default()
        .lines()
        .skip(1)
        .filter_map(|l| l.split_whitespace().next().map(|s| s.to_string()))
        .collect()
}

/// List disks with geometry. `with_min_sizes` also asks the filesystem tools for
/// shrink limits (slow-ish; needs root). `only` restricts to one device path.
pub fn list_disks(rn: &Runner, include_loop: bool, with_min_sizes: bool, only: Option<&str>) -> Res<Vec<Disk>> {
    let json = rn.query("lsblk", &["-J", "-b", "-p", "-o", LSBLK_COLS])?;
    let mut disks = parse_lsblk(&json, include_loop)?;
    if let Some(o) = only {
        disks.retain(|d| d.path == o);
    }
    let swaps = read_swaps();
    for d in &mut disks {
        if let Ok((_, out, _)) = rn.query_any("parted", &["-sm", &d.path, "unit", "B", "print", "free"]) {
            let info = parse_parted(&out, d.size);
            d.table = info.table.clone();
            d.logical_sector = info.logical_sector;
            d.free = info.free;
            for p in &mut d.partitions {
                if let Some((_, _, _, kind, flags)) = info.parts.iter().find(|x| x.0 == p.number) {
                    p.kind = kind.clone();
                    p.flags = flags.clone();
                }
                // parted knows exact offsets; trust it over lsblk START when present
                if let Some((_, s, e, _, _)) = info.parts.iter().find(|x| x.0 == p.number) {
                    p.start = *s;
                    p.end = *e;
                    p.size = e - s;
                }
            }
        } else {
            d.free.clear();
        }
        // Without a running udev lsblk cannot report filesystems; ask blkid directly.
        for p in &mut d.partitions {
            if p.fstype.is_empty() {
                if let Ok(t) = rn.query("blkid", &["-s", "TYPE", "-o", "value", &p.path]) {
                    p.fstype = t.trim().to_string();
                }
            }
            if p.label.is_empty() && !p.fstype.is_empty() {
                if let Ok(t) = rn.query("blkid", &["-p", "-s", "LABEL", "-o", "value", &p.path]) {
                    p.label = t.trim().to_string();
                }
            }
            if p.parttype.is_empty() {
                // low-level probe: works without udev
                if let Ok(t) = rn.query("blkid", &["-p", "-s", "PART_ENTRY_TYPE", "-o", "value", &p.path]) {
                    p.parttype = t.trim().to_lowercase();
                }
            }
        }
        if d.partitions.iter().any(|p| swaps.contains(&p.path)) {
            d.in_use = true;
        }
        for p in &mut d.partitions {
            if swaps.contains(&p.path) && p.mountpoints.is_empty() {
                p.mountpoints.push("[SWAP]".into());
            }
        }
        if with_min_sizes {
            for p in &mut d.partitions {
                if !p.in_use() && p.kind != "extended" {
                    p.min_size = fs_min_size(rn, &p.path, &p.fstype);
                }
                if !p.fstype.is_empty() && p.kind != "extended" {
                    let snap = p.clone();
                    p.used = fs_used(rn, &snap);
                }
            }
        }
    }
    Ok(disks)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LSBLK: &str = r#"{"blockdevices":[
      {"name":"/dev/sda","path":"/dev/sda","size":107374182400,"type":"disk","fstype":null,"label":null,"uuid":null,"mountpoints":[null],"pttype":"gpt","parttype":null,"partn":null,"rm":false,"model":"QEMU HARDDISK ","ro":false,"tran":"sata","start":null,
       "children":[
        {"name":"/dev/sda1","path":"/dev/sda1","size":536870912,"type":"part","fstype":"vfat","label":null,"uuid":"AAAA-BBBB","mountpoints":[null],"parttype":"c12a7328-f81f-11d2-ba4b-00a0c93ec93b","partn":1,"rm":false,"model":null,"ro":false,"tran":null,"start":2048},
        {"name":"/dev/sda2","path":"/dev/sda2","size":53687091200,"type":"part","fstype":"ntfs","label":"Windows","uuid":"1234","mountpoints":[null],"parttype":"ebd0a0a2-b9e5-4433-87c0-68b6b72699c7","partn":2,"rm":false,"model":null,"ro":false,"tran":null,"start":1050624}]},
      {"name":"/dev/sdb","path":"/dev/sdb","size":8589934592,"type":"disk","fstype":null,"label":null,"uuid":null,"mountpoints":[null],"pttype":"dos","parttype":null,"partn":null,"rm":true,"model":"USB","ro":false,"tran":"usb","start":null,
       "children":[{"name":"/dev/sdb1","path":"/dev/sdb1","size":4000000000,"type":"part","fstype":"iso9660","label":"LIVE","uuid":"x","mountpoints":["/run/live/medium"],"parttype":"0x83","partn":1,"rm":true,"model":null,"ro":false,"tran":null,"start":2048}]},
      {"name":"/dev/zram0","path":"/dev/zram0","size":1000,"type":"disk","fstype":"swap","label":null,"uuid":null,"mountpoints":["[SWAP]"],"pttype":null,"parttype":null,"partn":null,"rm":false,"model":null,"ro":false,"tran":null,"start":null}
    ]}"#;

    #[test]
    fn lsblk_parse() {
        let d = parse_lsblk(LSBLK, false).unwrap();
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].path, "/dev/sda");
        assert_eq!(d[0].model, "QEMU HARDDISK");
        assert!(!d[0].in_use && !d[0].is_live_medium);
        assert_eq!(d[0].partitions.len(), 2);
        assert!(d[0].partitions[0].is_esp());
        assert_eq!(d[0].partitions[1].start, 1050624 * 512);
        assert!(d[1].is_live_medium && d[1].in_use && d[1].removable);
    }

    #[test]
    fn parted_parse_gpt() {
        let out = "BYT;\n/dev/sda:107374182400B:scsi:512:512:gpt:QEMU HARDDISK:;\n1:1048576B:538968063B:537919488B:fat32:EFI:boot, esp;\n2:538968064B:54226059263B:53687091200B:ntfs:Windows:msftdata;\n2:54226059264B:107373133823B:53147074560B:free;\n";
        let p = parse_parted(out, 107374182400);
        assert_eq!(p.table.as_deref(), Some("gpt"));
        assert_eq!(p.parts.len(), 2);
        assert_eq!(p.parts[0].4, vec!["boot".to_string(), "esp".to_string()]);
        assert_eq!(p.parts[1].2, 54226059264);
        assert_eq!(p.free.len(), 1);
        assert_eq!(p.free[0].start, 54226059264);
        assert_eq!(p.free[0].end, 107373133824);
    }

    #[test]
    fn parted_parse_msdos_kinds() {
        let out = "BYT;\n/dev/sda:1000000000B:scsi:512:512:msdos:X:;\n1:1048576B:500000767B:499952192B:ntfs::boot;\n2:500000768B:900000767B:399999999B:::lba;\n";
        let p = parse_parted(out, 1_000_000_000);
        assert_eq!(p.table.as_deref(), Some("msdos"));
        assert_eq!(p.parts.len(), 2);
    }

    #[test]
    fn parted_no_table_is_all_free() {
        let p = parse_parted("", 10 * GIB);
        assert_eq!(p.table, None);
        assert_eq!(p.free.len(), 1);
    }

    #[test]
    fn paths() {
        assert_eq!(partition_path("/dev/sda", 2), "/dev/sda2");
        assert_eq!(partition_path("/dev/nvme0n1", 2), "/dev/nvme0n1p2");
        assert_eq!(partition_path("/dev/loop0", 1), "/dev/loop0p1");
    }

    #[test]
    fn ntfs_min() {
        let t = "Cluster size       : 4096 bytes\nYou might resize at 12884901888 bytes or 12885 MB (freeing 40000 MB).\n";
        assert_eq!(parse_ntfs_min(t), Some(12884901888));
    }
}
