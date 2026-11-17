.pragma library

// GParted-style partition model for the installer's manual editor.
//
// The editor keeps a list of PENDING OPERATIONS per disk (like GParted's
// operation list). Everything the UI shows is the result of replaying that list
// on a copy of the probed disk, so "Undo" is just dropping the last operation.
// The same list is turned into the installer's `manual` partitioning config
// (toConfig) which the Rust side validates again before anything is written.
//
// Pure functions only: no QML types, so it can be tested with node.

var MIB = 1048576
var GIB = 1024 * MIB

// filesystems that can be created ("" = leave unformatted); swap is "linux-swap" in GParted
var FS = [
    { id: "ext4",  name: "ext4",       color: "#5b8def" },
    { id: "ext3",  name: "ext3",       color: "#6f9bf1" },
    { id: "ext2",  name: "ext2",       color: "#86abf3" },
    { id: "btrfs", name: "btrfs",      color: "#d97706" },
    { id: "xfs",   name: "xfs",        color: "#c2410c" },
    { id: "f2fs",  name: "f2fs",       color: "#0d9488" },
    { id: "jfs",   name: "jfs",        color: "#a16207" },
    { id: "vfat",  name: "fat32",      color: "#16a34a" },
    { id: "fat16", name: "fat16",      color: "#4ade80" },
    { id: "ntfs",  name: "ntfs",       color: "#38bdf8" },
    { id: "exfat", name: "exfat",      color: "#0ea5e9" },
    { id: "swap",  name: "linux-swap", color: "#dc2626" },
    { id: "",      name: "unformatted", color: "#71717a" }
]

// names lsblk / blkid report -> our ids
function fsId(t) {
    t = (t || "").toLowerCase()
    if (t === "ntfs3") return "ntfs"
    if (t === "fat32" || t === "vfat") return "vfat"
    return t
}
function fsInfo(id) {
    id = fsId(id)
    for (var i = 0; i < FS.length; ++i) if (FS[i].id === id) return FS[i]
    return id === "" ? FS[FS.length - 1] : { id: id, name: id, color: "#a1a1aa" }
}
function fsName(id) { return fsInfo(id).name }
function fsColor(id) { return fsInfo(id).color }

var FLAGS = ["boot", "esp", "bios_grub", "lvm", "raid", "swap", "hidden", "msftdata", "msftres", "diag", "irst", "legacy_boot", "prep"]

// Resizing rules, identical to the engine's (layout.rs)
function canShrink(fs) { fs = fsId(fs); return ["", "swap", "ext2", "ext3", "ext4", "ntfs", "btrfs"].indexOf(fs) >= 0 }
function canGrow(fs) { fs = fsId(fs); return ["", "swap", "ext2", "ext3", "ext4", "ntfs", "btrfs", "xfs"].indexOf(fs) >= 0 }
function needsMin(fs) { fs = fsId(fs); return ["ext2", "ext3", "ext4", "ntfs", "btrfs"].indexOf(fs) >= 0 }
function alignUp(v, a) { return Math.ceil(v / a) * a }
function alignDown(v, a) { return Math.floor(v / a) * a }
function shrinkFloor(p) {
    if (p.min == null) return null
    return alignUp(p.min + Math.max(p.min / 10, 512 * MIB), MIB)
}

function sizeText(b) {
    if (b == null) return "—"
    if (b >= GIB) return (Math.round(b / GIB * 100) / 100) + " GiB"
    if (b >= MIB) return (Math.round(b / MIB * 10) / 10) + " MiB"
    if (b >= 1024) return Math.round(b / 1024) + " KiB"
    return b + " B"
}

// ── layout ──────────────────────────────────────────────────────────────

function fromDisk(disk) {
    var parts = []
    disk.partitions.forEach(function (p) {
        parts.push({
            ref: p.path, orig: true, path: p.path, name: p.path.replace("/dev/", ""),
            kind: p.kind || "primary", start: p.start, size: p.size,
            fs: fsId(p.fstype), label: p.label || "", flags: (p.flags || []).slice(),
            used: p.used == null ? null : p.used, min: p.min_size == null ? null : p.min_size,
            busy: (p.mountpoints || []).length > 0, os: p.os || null,
            mp: "", enc: false, fmt: false, copyOf: null,
            o: { start: p.start, size: p.size, label: p.label || "", flags: (p.flags || []).slice(), fs: fsId(p.fstype) },
            labelSet: false, checked: false
        })
    })
    return { disk: disk, table: disk.table, wiped: false, parts: parts, nid: 1 }
}
function clone(L) {
    return JSON.parse(JSON.stringify({ table: L.table, wiped: L.wiped, parts: L.parts, nid: L.nid }), function (k, v) { return v })
}
function byRef(L, ref) {
    for (var i = 0; i < L.parts.length; ++i) if (L.parts[i].ref === ref) return L.parts[i]
    return null
}
function end(p) { return p.start + p.size }
function sorted(L) { return L.parts.slice().sort(function (a, b) { return a.start - b.start }) }
function extended(L) { for (var i = 0; i < L.parts.length; ++i) if (L.parts[i].kind === "extended") return L.parts[i]; return null }
function logicals(L) { return sorted(L).filter(function (p) { return p.kind === "logical" }) }
function tops(L) { return sorted(L).filter(function (p) { return p.kind !== "logical" }) }

var MIN_GAP = 4 * MIB

// Free ("unallocated") areas. `lo` is the first byte a partition may start at.
function gaps(L, diskSize) {
    var out = [], hi = alignDown(diskSize - MIB, MIB), cur = MIB
    function add(a, b, ctx, ext) {
        var s = alignUp(a, MIB), e = alignDown(b, MIB)
        if (e - s >= MIN_GAP) out.push({ start: s, size: e - s, lo: ctx === "logical" ? s + MIB : s, ctx: ctx, ext: ext || null })
    }
    tops(L).forEach(function (p) { add(cur, p.start, "top"); cur = Math.max(cur, end(p)) })
    add(cur, hi + MIB, "top")
    var x = extended(L)
    if (x) {
        var c = x.start
        logicals(L).forEach(function (p) {
            // each logical partition has its EBR in the MiB before it
            if (p.start - MIB - c >= MIN_GAP) out.push({ start: c, size: p.start - MIB - c + MIB, lo: c + MIB, ctx: "logical", ext: x.ref })
            c = end(p)
        })
        if (end(x) - c >= MIN_GAP + MIB) out.push({ start: c, size: end(x) - c, lo: c + MIB, ctx: "logical", ext: x.ref })
    }
    out.sort(function (a, b) { return a.start - b.start })
    return out
}

// How far a partition may move/grow: [lo, hi) of free room around it.
function room(L, p, diskSize) {
    var hiDisk = alignDown(diskSize - MIB, MIB) + MIB - MIB // keep the last MiB for the GPT backup
    hiDisk = alignDown(diskSize - MIB, MIB)
    var x = p.kind === "logical" ? byRef(L, extendedRef(L)) : null
    var lo, hi
    if (p.kind === "logical") {
        var ls = logicals(L), i = ls.indexOf(ls.filter(function (q) { return q.ref === p.ref })[0])
        lo = (i > 0 ? end(ls[i - 1]) : x.start) + MIB
        hi = i < ls.length - 1 ? ls[i + 1].start - MIB : end(x)
        return { lo: lo, hi: hi }
    }
    var t = tops(L), j = t.map(function (q) { return q.ref }).indexOf(p.ref)
    lo = j > 0 ? end(t[j - 1]) : MIB
    hi = j < t.length - 1 ? t[j + 1].start : hiDisk
    if (p.kind === "extended") {
        var ls2 = logicals(L)
        return { lo: p.start, hi: hi, minEnd: ls2.length ? end(ls2[ls2.length - 1]) : p.start + MIB }
    }
    return { lo: lo, hi: hi }
}
function extendedRef(L) { var x = extended(L); return x ? x.ref : null }

function primaryCount(L) { return L.parts.filter(function (p) { return p.kind !== "logical" }).length }
function tableLimit(L) { return L.table === "msdos" ? 4 : 128 }

function defaultTable(efi, diskSize) { return efi || diskSize >= 2 * 1099511627776 ? "gpt" : "msdos" }

// ── operations ──────────────────────────────────────────────────────────
// op = {t, ...}. apply() mutates L and returns "" or an error text.

function inGap(L, diskSize, start, size, kind) {
    var ok = false
    gaps(L, diskSize).forEach(function (g) {
        var want = kind === "logical" ? "logical" : "top"
        if (g.ctx === want && start >= g.lo && start + size <= g.start + g.size) ok = true
    })
    return ok
}

function mpTaken(L, mp, exceptRef) {
    if (mp === "" || mp === "swap" || mp === "bios_grub") return null
    for (var i = 0; i < L.parts.length; ++i) if (L.parts[i].mp === mp && L.parts[i].ref !== exceptRef) return L.parts[i]
    return null
}

function apply(L, op, ctx) {
    var ds = ctx.diskSize, p
    switch (op.t) {
    case "table":
        L.table = op.table; L.wiped = true; L.parts = []; L.nid = 1
        return ""
    case "create": {
        if (!L.table) L.table = defaultTable(ctx.efi, ds)
        var kind = op.kind || "primary"
        if (kind !== "primary" && L.table !== "msdos") return "Extended and logical partitions only exist on MBR disks."
        if (op.size < MIB || op.start % MIB || op.size % MIB) return "Partitions start and end on a 1 MiB boundary."
        if (kind === "extended" && extended(L)) return "An MBR disk holds only one extended partition."
        if (kind === "logical" && !extended(L)) return "Create an extended partition first."
        if (kind !== "logical" && primaryCount(L) >= tableLimit(L)) return L.table === "msdos" ? "An MBR disk holds at most 4 primary partitions (an extended partition counts as one)." : "A GPT disk holds at most 128 partitions."
        if (!inGap(L, ds, op.start, op.size, kind)) return "There is not enough free space there."
        if (op.mp && mpTaken(L, op.mp, "")) {
            // moving the mount point away from the other partition keeps "one mount point, one partition"
            mpTaken(L, op.mp, "").mp = ""
        }
        p = {
            ref: "n" + L.nid, orig: false, path: "", name: "new #" + L.nid, kind: kind, start: op.start, size: op.size,
            fs: kind === "extended" ? "" : (op.fs == null ? "ext4" : fsId(op.fs)), label: op.label || "", flags: (op.flags || []).slice(),
            used: null, min: null, busy: false, os: null, mp: op.mp || "", enc: !!op.enc, fmt: true,
            copyOf: op.copyOf || null, o: null, labelSet: false, checked: false
        }
        if (op.copyOf) { var src = byRef(L, op.copyOf); if (src) { p.fs = src.fs; p.used = src.used } }
        L.nid++
        L.parts.push(p)
        return ""
    }
    case "delete": {
        p = byRef(L, op.ref)
        if (!p) return "No such partition."
        if (p.busy) return p.name + " is mounted. It cannot be changed."
        if (p.kind === "extended" && logicals(L).length) return "Delete the logical partitions inside the extended partition first."
        L.parts = L.parts.filter(function (q) { return q.ref !== op.ref })
        return ""
    }
    case "resize": {
        p = byRef(L, op.ref)
        if (!p) return "No such partition."
        if (p.busy) return p.name + " is mounted. It cannot be changed."
        if (op.start % MIB || op.size % MIB || op.size < MIB) return "Partitions start and end on a 1 MiB boundary."
        var r = room(L, p, ds)
        if (op.start < r.lo || op.start + op.size > r.hi) return "There is not enough free space for that."
        if (p.kind === "extended") {
            if (op.start !== p.start) return "An extended partition can be resized but not moved."
            if (op.start + op.size < r.minEnd) return "The extended partition cannot end before its last logical partition."
        }
        if (p.orig) {
            var moved = op.start !== p.o.start
            if (moved && p.kind !== "primary") return p.name + " is a" + (p.kind === "extended" ? "n extended" : " logical") + " partition: it can be resized but not moved."
            if (p.kind !== "extended" && op.size !== p.o.size) {
                if (op.size < p.o.size) {
                    if (!canShrink(p.o.fs)) return "A " + fsName(p.o.fs) + " filesystem cannot be shrunk."
                    if (needsMin(p.o.fs)) {
                        var fl = shrinkFloor(p)
                        if (fl == null) return "Cannot tell how small " + p.name + " may become (filesystem not clean, hibernated or unreadable)."
                        if (op.size < fl) return p.name + " holds " + sizeText(p.min) + " of data: it cannot shrink below " + sizeText(fl) + "."
                    }
                } else if (!canGrow(p.o.fs)) return "A " + fsName(p.o.fs) + " filesystem cannot be grown."
            }
        }
        p.start = op.start; p.size = op.size
        return ""
    }
    case "format": {
        p = byRef(L, op.ref)
        if (!p) return "No such partition."
        if (p.busy) return p.name + " is mounted. It cannot be changed."
        if (p.kind === "extended") return "An extended partition has no filesystem."
        p.fs = fsId(op.fs); p.fmt = true; p.label = op.label || ""; p.copyOf = null; p.labelSet = false
        if (p.fs === "") { p.fmt = p.orig ? false : true }
        if (p.fs === "swap") p.mp = p.mp === "swap" ? "swap" : (p.mp === "/" ? "" : p.mp)
        return ""
    }
    case "label": {
        p = byRef(L, op.ref)
        if (!p) return "No such partition."
        if (p.busy) return p.name + " is mounted. It cannot be changed."
        if (p.fs === "" || p.kind === "extended") return p.name + " has no filesystem to label."
        p.label = op.label || ""; p.labelSet = true
        return ""
    }
    case "flag": {
        p = byRef(L, op.ref)
        if (!p) return "No such partition."
        var has = p.flags.indexOf(op.flag) >= 0
        if (op.on && !has) p.flags.push(op.flag)
        if (!op.on && has) p.flags = p.flags.filter(function (f) { return f !== op.flag })
        return ""
    }
    case "check": {
        p = byRef(L, op.ref)
        if (!p) return "No such partition."
        if (!p.orig) return "Only an existing filesystem can be checked."
        if (p.busy) return p.name + " is mounted. It cannot be checked."
        if (["ext2", "ext3", "ext4", "ntfs", "btrfs", "xfs", "vfat", "fat16", "exfat", "f2fs", "jfs"].indexOf(p.fs) < 0) return "A " + fsName(p.fs) + " filesystem cannot be checked."
        p.checked = true
        return ""
    }
    case "use": {
        p = byRef(L, op.ref)
        if (!p) return "No such partition."
        if (p.kind === "extended") return "An extended partition is only a container."
        var mp = op.mp || ""
        if (mp === "bios_grub" && L.table !== "gpt") return "A BIOS boot partition only exists on GPT disks."
        var other = mpTaken(L, mp, p.ref)
        if (other) other.mp = ""
        p.mp = mp; p.enc = !!op.enc && mp !== "" && mp !== "/boot" && mp !== "/boot/efi" && mp !== "bios_grub"
        if (mp === "") { p.enc = false }
        else if (p.orig && !p.fmt) {
            if (mp === "/") { p.fmt = true; if (!p.fs || p.fs === "swap" || p.fs === "ntfs" || p.fs === "vfat") p.fs = "ext4" }
            if (mp === "swap" && p.fs !== "swap") { p.fmt = true; p.fs = "swap" }
            if (mp === "/boot/efi" && p.fs !== "vfat") { p.fmt = true; p.fs = "vfat" }
        }
        if (p.enc) p.fmt = true
        if (mp === "swap") p.fs = "swap"
        if (mp === "/boot/efi") p.fs = "vfat"
        if (mp === "bios_grub") p.fs = ""
        return ""
    }
    case "paste": {
        // copy an existing partition's contents into free space (new partition)
        var s = byRef(L, op.src)
        if (!s || !s.orig) return "Only an existing partition can be copied."
        if (s.fs === "" ) return "The partition has no filesystem to copy."
        if (op.size < s.o.size) return "The copy needs at least " + sizeText(s.o.size) + " (the size of " + s.name + ")."
        var err = apply(L, { t: "create", kind: op.kind || "primary", start: op.start, size: op.size, fs: s.fs, label: s.label, copyOf: s.path, mp: "" }, ctx)
        return err
    }
    }
    return "Unknown operation."
}

// Replay all operations on a fresh copy.
function build(disk, ops, ctx) {
    var L = fromDisk(disk)
    ctx = { diskSize: disk.size, efi: !!ctx.efi }
    for (var i = 0; i < ops.length; ++i) {
        var e = apply(L, ops[i], ctx)
        if (e !== "") return { L: L, error: e, at: i }
    }
    return { L: L, error: "", at: -1 }
}

function describe(op, disk) {
    function nm(ref) { for (var i = 0; i < disk.partitions.length; ++i) if (disk.partitions[i].path === ref) return ref.replace("/dev/", ""); return "new partition" }
    switch (op.t) {
    case "table": return "Create a new " + (op.table === "gpt" ? "GPT" : "MBR") + " partition table on " + disk.path.replace("/dev/", "")
    case "create": return "Create " + (op.kind === "extended" ? "extended partition" : op.kind === "logical" ? "logical partition" : "primary partition") + " (" + sizeText(op.size) + (op.fs ? ", " + fsName(op.fs) : "") + (op.mp ? ", " + (op.mp === "/boot/efi" ? "EFI" : op.mp) : "") + ")"
    case "paste": return "Paste " + nm(op.src) + " into free space (" + sizeText(op.size) + ")"
    case "delete": return "Delete " + nm(op.ref)
    case "resize": return "Resize/Move " + nm(op.ref) + " to " + sizeText(op.size)
    case "format": return "Format " + nm(op.ref) + " as " + fsName(op.fs)
    case "label": return "Set label on " + nm(op.ref) + " to \"" + op.label + "\""
    case "flag": return (op.on ? "Set" : "Clear") + " flag " + op.flag + " on " + nm(op.ref)
    case "check": return "Check " + nm(op.ref)
    case "use": return op.mp === "" ? "Do not use " + nm(op.ref) : "Use " + nm(op.ref) + " as " + (op.mp === "/boot/efi" ? "EFI system" : op.mp === "bios_grub" ? "BIOS boot" : op.mp) + (op.enc ? " (encrypted)" : "")
    }
    return op.t
}

// ── what the user decided, across all disks ─────────────────────────────

function mounts(layouts) {
    var out = []
    layouts.forEach(function (x) {
        x.L.parts.forEach(function (p) { if (p.mp !== "") out.push({ mp: p.mp, enc: p.enc, size: p.size, disk: x.disk.path, part: p }) })
    })
    return out
}

function issues(layouts, opt) {
    var out = [], m = mounts(layouts), efi = opt.efi
    var root = m.filter(function (x) { return x.mp === "/" })[0]
    var edited = layouts.filter(function (x) { return x.ops > 0 })
    if (edited.length > 1) out.push("Change one disk at a time: " + edited.map(function (x) { return x.disk.path }).join(" and ") + " both have pending operations.")
    layouts.forEach(function (x) { if (x.error) out.push(x.error) })
    if (!root) out.push("Select a partition and use it as / (root), or create one in free space.")
    else if (root.size < 10 * GIB) out.push("The root partition needs at least 10 GiB.")
    if (efi && !m.some(function (x) { return x.mp === "/boot/efi" })) out.push("UEFI: use a FAT32 partition of 100 MiB or more as the EFI system partition.")
    if (!efi && root) {
        var x = layouts.filter(function (l) { return l.disk.path === root.disk })[0]
        if (x && x.L.table === "gpt" && !x.L.parts.some(function (p) { return p.mp === "bios_grub" || p.flags.indexOf("bios_grub") >= 0 }))
            out.push("BIOS + GPT: add a 'BIOS boot' partition (1 to 2 MiB) on " + root.disk + ".")
    }
    if (root && root.enc && !m.some(function (y) { return y.mp === "/boot" && !y.enc }))
        out.push("An encrypted root needs a separate, unencrypted /boot partition.")
    return out
}

// ── config for the Rust side ────────────────────────────────────────────

function fsOrNull(id) { id = fsId(id); return id === "" ? null : id }

// ops of the (single) edited disk -> { entries, edit } for `partitioning`
function toConfig(layouts) {
    var entries = [], edit = null
    layouts.forEach(function (x) {
        var L = x.L, d = x.disk
        if (x.ops > 0) {
            edit = { disk: d.path, new_table: L.wiped ? L.table : null, delete: [], create: [], resize: [], labels: [], flags: [], checks: [] }
            if (!L.wiped) {
                d.partitions.forEach(function (p) { if (!byRef(L, p.path)) edit.delete.push(p.path) })
            }
            // existing partitions that stayed
            L.parts.forEach(function (p) {
                if (!p.orig) return
                if (L.wiped) return
                if (p.start !== p.o.start || p.size !== p.o.size) edit.resize.push({ partition: p.path, start: p.start, size: p.size })
                if (!p.fmt && p.labelSet && p.label !== p.o.label) edit.labels.push({ partition: p.path, label: p.label })
                p.o.flags.forEach(function (f) { if (p.flags.indexOf(f) < 0) edit.flags.push({ partition: p.path, flag: f, on: false }) })
                p.flags.forEach(function (f) { if (p.o.flags.indexOf(f) < 0) edit.flags.push({ partition: p.path, flag: f, on: true }) })
                if (p.checked && !p.fmt) edit.checks.push(p.path)
            })
        }
        L.parts.forEach(function (p) {
            if (p.orig && !L.wiped) {
                if (p.mp !== "" || p.fmt)
                    entries.push({ device: p.path, mountpoint: p.mp, format: p.fmt,
                                   fs: p.fmt && p.mp !== "swap" && p.mp !== "/boot/efi" ? fsOrNull(p.fs) : null,
                                   encrypt: p.enc, label: p.fmt && p.label !== "" ? p.label : null })
            } else if (x.ops > 0) {
                var n = { start: p.start, size: p.size, mountpoint: p.mp, kind: p.kind,
                          fs: (p.kind === "extended" || p.mp === "swap" || p.mp === "/boot/efi" || p.mp === "bios_grub") ? null : (p.copyOf ? null : fsOrNull(p.fs)),
                          encrypt: p.enc, label: p.label !== "" ? p.label : null, copy_of: p.copyOf || null, flags: p.flags.slice() }
                edit.create.push(n)
            }
        })
    })
    var out = { mode: "manual", entries: entries }
    if (edit) out.edit = edit
    return out
}

// ── helpers for the UI ──────────────────────────────────────────────────

// Which actions make sense for a partition / free space (drives toolbar + menu)
function actions(L, sel, clip, ctx) {
    var a = { new: false, del: false, resize: false, copy: false, paste: false, format: false, label: false, flags: false, check: false, use: false }
    if (!sel) return a
    if (sel.free) {
        a.new = true
        a.paste = !!clip && sel.free.ctx === "top"
        return a
    }
    var p = sel.part
    if (!p || p.busy) return a
    a.del = !(p.kind === "extended" && logicals(L).length)
    a.resize = true
    a.copy = p.orig && p.fs !== "" && p.kind !== "extended"
    a.format = p.kind !== "extended"
    a.label = p.fs !== "" && p.kind !== "extended"
    a.flags = true
    a.check = p.orig && !p.fmt && p.kind !== "extended"
    a.use = p.kind !== "extended"
    return a
}

// Rows of the table: partitions, extended containers, free space, in disk order
function rows(L, diskSize) {
    var g = gaps(L, diskSize), out = []
    var items = []
    L.parts.forEach(function (p) { items.push({ start: p.start, part: p, free: null, depth: p.kind === "logical" ? 1 : 0 }) })
    g.forEach(function (f) { items.push({ start: f.start, part: null, free: f, depth: f.ctx === "logical" ? 1 : 0 }) })
    // a free area starting where an extended partition starts must come after it; logicals after their extended
    items.sort(function (a, b) {
        if (a.start !== b.start) return a.start - b.start
        var ak = a.part && a.part.kind === "extended" ? 0 : 1, bk = b.part && b.part.kind === "extended" ? 0 : 1
        return ak - bk
    })
    return items
}

// ── disk bar ────────────────────────────────────────────────────────────

// widths proportional to size, but never thinner than minW; the rest shrinks to fit
function widths(sizes, total, minW) {
    var sum = sizes.reduce(function (a, b) { return a + b }, 0), w = [], i
    if (sum <= 0 || total <= 0) return sizes.map(function () { return 0 })
    var fixed = 0, flex = 0
    for (i = 0; i < sizes.length; ++i) { w.push(sizes[i] / sum * total); }
    for (var pass = 0; pass < 3; ++pass) {
        fixed = 0; flex = 0
        for (i = 0; i < w.length; ++i) { if (w[i] <= minW) fixed += minW; else flex += w[i] }
        var k = flex > 0 ? Math.max(0, (total - fixed) / flex) : 1
        for (i = 0; i < w.length; ++i) w[i] = w[i] <= minW ? minW : w[i] * k
    }
    return w
}

// top-level items of the bar; an extended partition carries its logical partitions and free areas in `kids`
function barItems(L, diskSize, W) {
    var g = gaps(L, diskSize), top = []
    tops(L).forEach(function (p) { top.push({ part: p, free: null, start: p.start, size: p.size, kids: [] }) })
    g.forEach(function (f) { if (f.ctx === "top") top.push({ part: null, free: f, start: f.start, size: f.size, kids: [] }) })
    top.sort(function (a, b) { return a.start - b.start })
    var w = widths(top.map(function (t) { return t.size }), W - 4 * (top.length - 1), 30), x = 0
    top.forEach(function (t, i) {
        t.x = x; t.w = w[i]; x += w[i] + 4
        if (t.part && t.part.kind === "extended") {
            var kids = []
            logicals(L).forEach(function (p) { kids.push({ part: p, free: null, start: p.start, size: p.size }) })
            g.forEach(function (f) { if (f.ctx === "logical") kids.push({ part: null, free: f, start: f.start, size: f.size }) })
            kids.sort(function (a, b) { return a.start - b.start })
            var kw = widths(kids.map(function (k) { return k.size }), t.w - 12 - 3 * Math.max(0, kids.length - 1), 26), kx = 0
            kids.forEach(function (k, j) { k.x = kx; k.w = kw[j]; kx += kw[j] + 3 })
            t.kids = kids
        }
    })
    return top
}
