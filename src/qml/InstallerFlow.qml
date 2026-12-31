import QtQuick
import QtQuick.Controls
import Qt5Compat.GraphicalEffects
import "PartModel.js" as PM
import "I18n.js" as I18n

// Installer / OEM-setup pages. This is ONE page of the welcome card (same
// wallpaper, same frosted card, same arrow pill): WelcomeScreen drives it with
// next() / back() and shows its own pill. All logic lives in Rust; this file
// collects choices, shows the plan and the progress.
//
//   kind "install": after "Install" on the Install/Try chooser
//   kind "oem":     first boot after an OEM install (language page comes
//                   from the normal welcome flow)
Item {
    id: flow

    // ── page protocol of the welcome card ───────────────────────────────
    opacity: 0
    visible: opacity > 0
    property real pageSlide: 0
    transform: Translate { y: flow.pageSlide }

    property var controller: null
    property string locale: "en_US.UTF-8"
    property string kind: "install"            // "install" | "oem"
    property string oemSession: "session.vamora.althyn"
    /// Emitted when "back" is pressed on the first installer page.
    signal exitBack()

    // ── translations (I18n.js) ──────────────────────────────────────────
    // Keys are the English strings; anything not translated stays English.
    readonly property bool rtl: I18n.isRtl(locale)
    LayoutMirroring.enabled: rtl
    LayoutMirroring.childrenInherit: true
    function tx(s) { return I18n.tr(flow.locale, s) }
    function fx(s) { return I18n.fmt(I18n.tr(flow.locale, s), Array.prototype.slice.call(arguments, 1)) }

    readonly property real gib: 1024 * 1024 * 1024
    // Theme + accent are pushed in by WelcomeScreen from VamoraSys
    property bool dark: true
    property color accentSys: "#7dd3fc"
    readonly property color accent: accentSys
    readonly property color accentInk: (0.299 * accent.r + 0.587 * accent.g + 0.114 * accent.b) > 0.6 ? "#18181b" : "#fafafa"
    readonly property color ink:    dark ? "#f4f4f5" : "#18181b"
    readonly property color soft:   dark ? "#a1a1aa" : "#71717a"
    readonly property color invInk: accentInk
    readonly property color hair:   dark ? Qt.rgba(1, 1, 1, 0.12) : Qt.rgba(0.89, 0.89, 0.91, 0.95)
    readonly property color tile:   dark ? Qt.rgba(0.094, 0.094, 0.106, 0.60) : Qt.rgba(1, 1, 1, 0.58)
    readonly property color hoverBg: dark ? Qt.rgba(1, 1, 1, 0.08) : Qt.rgba(0.09, 0.09, 0.11, 0.06)
    readonly property color pickBg: Qt.rgba(accent.r, accent.g, accent.b, dark ? 0.28 : 0.38)
    readonly property color danger: dark ? "#f87171" : "#dc2626"   // red only for destructive/error text
    readonly property color warn:   soft

    // ── collected choices ───────────────────────────────────────────────
    property string installType: "oem"        // "normal" | "oem"
    property string method: "erase"            // "erase" | "alongside" | "manual"
    property string diskPath: ""
    property bool   swapEnabled: true
    property bool   swapHibernate: false
    property string alongsideChoice: ""        // "part:/dev/sda2" | "free:12345"
    property real   alongsideGiB: 30
    property string kbLayout: "us"
    property string kbVariant: ""
    property string timezone: "UTC"
    property string fullName: ""
    property string username: ""
    property string password: ""
    property string password2: ""
    property string hostname: "althyn"
    property bool   autologin: false
    property bool   eraseConfirmed: false
    property bool   userEdited: false
    // advanced partitioning / security
    property string rootFs: "ext4"             // ext4 | btrfs | xfs
    property bool   homeEnabled: false
    property string homeFs: ""                 // "" = same as root
    property bool   encryptEnabled: false
    property string encPass: ""
    property string encPass2: ""
    // network / software
    property bool   offline: false
    property bool   persistNet: true
    property var    netStatus: null
    property var    wifiList: []
    property bool   wifiBusy: false
    property string wifiError: ""
    property string wifiSsid: ""
    property string wifiPsk: ""
    property var    pkgGroups: []
    property string extraPkgs: ""
    property bool   advMicrocode: true
    property bool   advSsh: false
    property bool   advFirewall: false
    property string kernelParams: ""
    property string grubTimeout: ""
    // results
    property var    warnings: []
    property string failureHint: ""

    // ── state ───────────────────────────────────────────────────────────
    property var    probe: null
    property bool   probing: false
    property string probeError: ""
    property var    planResult: null
    property string planError: ""
    property bool   planning: false
    property bool   pendingAfterPlan: false
    property var    keyboards: []
    property var    timezones: []
    property var    tzFiltered: []
    property int    pageIndex: 0
    property real   percent: 0
    property string stepName: ""
    property string logText: ""
    property string installError: ""
    property bool   running: false
    property bool   finished: false
    property string accountError: ""
    // ── OEM first-boot choices ──
    property var    countries: []
    property var    countryFiltered: []
    property string country: ""                 // ISO 3166 alpha-2
    property var    countryZones: []
    property string regionError: ""
    property bool   devMobile: false            // phone / tablet
    property bool   devCellular: false          // phone
    property string bioKind: ""                 // "" | "howdy" | "fingerprint"
    property bool   bioOptIn: true
    property string scalePreset: "default"      // default | medium | large
    readonly property var scaleValues: ({ "default": "1.0", "medium": "1.25", "large": "1.5" })
    property string themeChoice: "light"
    property bool   autoUpdates: true
    property bool   vanoOn: false
    property bool   aiKeyOn: false
    property bool   screenTimeOn: false
    property bool   quickNote: false
    property string cellChoice: "skip"          // sim | esim | skip (placeholder page)
    property bool   cellNote: false
    readonly property bool tzNeeded: !(country !== "" && countryZones.length === 1)
    readonly property var oemPages: {
        var p = ["region", "keyboard"]
        if (tzNeeded) p.push("timezone")
        p.push("appearance")
        if (devMobile) p.push("quickstart")
        p.push("network")
        if (devCellular) p.push("cellular")
        p.push("privacy", "account")
        if (bioKind !== "") p.push("biometrics")
        p.push("updates", "ai", "screentime", "theme", "progress", "done")
        return p
    }

    readonly property var pageIds: kind === "oem"
        ? oemPages
        : (installType === "oem"
            ? ["type", "network", "disk", "options", "software", "summary", "progress", "done"]
            : ["type", "network", "disk", "options", "keyboard", "timezone", "account", "software", "summary", "progress", "done"])
    readonly property string pageId: pageIds[Math.min(pageIndex, pageIds.length - 1)]

    // Used by the welcome card's arrow pill
    readonly property bool onDone: pageId === "done"
    readonly property bool backBlocked: planning || (pageId === "progress" && installError === "")
    readonly property bool fwdBlocked: planning || (pageId === "progress" && installError === "")
        || (pageId === "summary" && planResult !== null && planResult.erases_disk && !eraseConfirmed)

    function gibText(b) { return (b / gib).toFixed(1) + " GiB" }

    function begin() {
        // Called by the card when the page is shown for the first time.
        if (keyboards.length === 0) {
            keyboards = JSON.parse(controller.keyboards_json())
            timezones = JSON.parse(controller.timezones_json())
            countries = JSON.parse(controller.countries_json())
            filterCountries("")
            filterTz("")
            try {
                var d = JSON.parse(controller.device_info_json())
                devMobile = d.mobile === true; devCellular = d.cellular === true; bioKind = d.biometrics || ""
            } catch (e) {}
            themeChoice = controller.get_setting("appearance.theme") === "dark" ? "dark" : "light"
            // preselect the country from the language's region, e.g. fr_DZ -> DZ
            var rg = (locale.split("_")[1] || "").split(".")[0]
            for (var i = 0; i < countries.length; ++i)
                if (countries[i].cc === rg) { pickCountry(countries[i]); break }
        }
        if (kind === "install" && probe === null && !probing) startProbe()
    }
    onKindChanged: pageIndex = 0
    onPageIdChanged: { if (pageId === "network") refreshNet(); if (pageId === "options" && method === "manual") { edBuildAll(); edOpen = true } }

    function refreshNet() {
        controller.start_task("net_status", "")
        controller.start_task("wifi_list", "")
        pollTimer.start()
    }
    function connectWifi() {
        wifiBusy = true; wifiError = ""
        controller.start_task("wifi_connect", JSON.stringify({ ssid: wifiSsid, psk: wifiPsk }))
        pollTimer.start()
    }
    function toggleGroup(id) {
        var a = pkgGroups.slice(), i = a.indexOf(id)
        if (i >= 0) a.splice(i, 1); else a.push(id)
        pkgGroups = a
    }
    readonly property var fsCycle: ["ext4", "btrfs", "xfs"]
    readonly property bool anyManualEncrypt: edAnyEncrypt()
    readonly property bool needPass: method === "manual" ? anyManualEncrypt : encryptEnabled

    function filterTz(q) {
        q = q.toLowerCase()
        var base = (country !== "" && countryZones.length > 1) ? countryZones : timezones
        tzFiltered = base.filter(function (t) { return q === "" || t.toLowerCase().indexOf(q) >= 0 })
    }

    function filterCountries(q) {
        q = q.toLowerCase()
        countryFiltered = countries.filter(function (c) { return q === "" || c.name.toLowerCase().indexOf(q) >= 0 || c.cc.toLowerCase() === q })
    }

    function pickCountry(c) {
        country = c.cc; countryZones = c.zones; regionError = ""
        if (c.zones.length > 0) timezone = c.zones[0]
        filterTz("")
    }

    // live preview: the setup session's own VamoraSys settings
    function setScale(id) { scalePreset = id; controller.set_setting("display.scale", scaleValues[id]) }
    function setTheme(id) { controller.set_setting("appearance.theme", id); themeChoice = id }

    // apply at once, so the test field and the password use the chosen layout
    function setKeyboard(layout, variant) {
        kbLayout = layout; kbVariant = variant
        controller.apply_keyboard(layout, variant)
    }

    function variantsFor(code) {
        for (var i = 0; i < keyboards.length; ++i)
            if (keyboards[i].code === code) return [{ code: "", name: flow.tx("Default") }].concat(keyboards[i].variants)
        return [{ code: "", name: flow.tx("Default") }]
    }

    // ── helper-task plumbing ────────────────────────────────────────────
    function startProbe() {
        probing = true; probeError = ""
        controller.start_task("probe", "")
        pollTimer.start()
    }

    function disks() { return probe ? probe.disks : [] }
    function currentDisk() {
        var d = disks()
        for (var i = 0; i < d.length; ++i) if (d[i].path === diskPath) return d[i]
        return null
    }
    function usableDisks() { return disks().filter(function (d) { return !d.is_live_medium }) }

    function alongsideOptions() {
        var d = currentDisk(), out = [], usedFree = {}
        if (!d || !d.table) return out
        var minGive = 12 * gib
        d.partitions.forEach(function (p) {
            if (shrinkReason(d, p) === "") {
                var keep = p.min_size + Math.max(p.min_size / 10, 512 * 1024 * 1024)
                var maxGive = Math.floor((p.size - keep) / gib) * gib
                // free space right after this partition can be taken together with the shrunk part
                var fk = "", fsz = 0
                d.free.forEach(function (f) {
                    if (f.start >= p.end && f.start - p.end <= 16 * 1048576 && f.size >= 64 * 1048576) { fk = "free:" + f.start; fsz = f.size; usedFree[fk] = true }
                })
                out.push({ key: "part:" + p.path, text: flow.fx("Shrink {0}", p.path), sub: p.fstype + ", " + gibText(p.size), min: minGive, max: maxGive + fsz,
                           start: p.start, size: p.size, freeKey: fk, freeSize: fsz,
                           label: (p.os && p.os.name ? p.os.name : p.path.replace("/dev/", "")) })
            }
        })
        d.free.forEach(function (f) {
            var k = "free:" + f.start
            if (f.size >= minGive && !usedFree[k])
                out.push({ key: k, text: flow.tx("Use free space"), sub: gibText(f.size), min: minGive, max: f.size, start: f.start, size: f.size, freeKey: "", freeSize: 0, label: flow.tx("Free space") })
        })
        return out
    }

    function shrinkReason(d, p) {
        if (p.mountpoints.length > 0) return "It is in use right now."
        if (d.table === "msdos" && p.kind !== "primary") return "Only primary partitions can be shrunk on an MBR disk."
        var fs = (p.fstype || "").toLowerCase()
        if (fs === "bitlocker") return "BitLocker is on. Turn it off in Windows first."
        if (fs === "apfs" || fs === "hfsplus" || fs === "hfs") return "macOS volumes must be shrunk from macOS (Disk Utility), then come back."
        if (["ext2", "ext3", "ext4", "ntfs"].indexOf(fs) < 0) return fs ? "A " + fs + " filesystem cannot be shrunk here (supported: ext4, NTFS)." : "This partition cannot be shrunk."
        if (!p.min_size) return fs === "ntfs" ? "Windows is hibernated or was not shut down cleanly. Start Windows, turn off Fast Startup, shut down fully, then try again." : "The filesystem is not clean, so its minimum size is unknown."
        var keep = p.min_size + Math.max(p.min_size / 10, 512 * 1024 * 1024)
        if (Math.floor((p.size - keep) / gib) * gib < 12 * gib) return "There is not enough free room inside it (12 GiB needed)."
        return ""
    }
    function osFamily(p) { return p.os ? p.os.family : "data" }
    function osLabel(p) {
        if (p.os && p.os.name) return p.os.name
        return p.fstype ? p.fstype : "Unknown"
    }
    function famColor(f) {
        if (f === "windows") return "#3b82f6"
        if (f === "macos") return "#a1a1aa"
        if (f === "linux") return "#f59e0b"
        if (f === "swap") return "#14b8a6"
        return "#78716c"
    }
    // Segments of the disk bar, in disk order, with a display weight that keeps tiny partitions visible.
    function alongBar() {
        var d = currentDisk(), segs = []
        if (!d || !d.table) return segs
        var opts = alongsideOptions(), ok = {}, groupOf = {}
        opts.forEach(function (o) { ok[o.key] = o; if (o.freeKey) groupOf[o.freeKey] = o.key })
        d.partitions.forEach(function (p) {
            if (p.kind === "extended") return
            var o = ok["part:" + p.path]
            segs.push({ key: "part:" + p.path, kind: "part", start: p.start, size: p.size, title: osLabel(p), fam: osFamily(p), isOs: !!(p.os && p.os.is_os),
                        dev: p.path.replace("/dev/", ""), fstype: p.fstype, canUse: !!o, groupKey: "part:" + p.path, reason: o ? "" : shrinkReason(d, p) })
        })
        d.free.forEach(function (f) {
            if (f.size < 64 * 1048576) return
            var fk = "free:" + f.start, o = ok[fk] || ok[groupOf[fk]]
            segs.push({ key: fk, kind: "free", start: f.start, size: f.size, title: flow.tx("Free space"), fam: "free", isOs: false, dev: "", fstype: "",
                        canUse: !!o, groupKey: groupOf[fk] ? groupOf[fk] : fk, reason: o ? "" : flow.tx("Too small (12 GiB needed).") })
        })
        segs.sort(function (a, b) { return a.start - b.start })
        var tot = 0
        segs.forEach(function (s) { s.w = Math.max(s.size / d.size, 0.05); tot += s.w })
        var cum = 0
        segs.forEach(function (s) { s.fx = cum / tot; s.fw = s.w / tot; cum += s.w })
        return segs
    }
    // Default target: free space if there is some (the biggest; the last one on a tie),
    // otherwise the last shrinkable OS partition on the disk.
    function alongDefault() {
        var o = alongsideOptions()
        if (o.length === 0) { alongsideChoice = ""; return }
        for (var i = 0; i < o.length; ++i) if (o[i].key === alongsideChoice) return
        var best = null, bestScore = -1
        o.forEach(function (x) {
            var sc = x.key.indexOf("free:") === 0 ? x.size : (x.freeSize >= x.min ? x.freeSize : -1)
            if (sc > bestScore || (sc === bestScore && best && x.start > best.start)) { best = x; bestScore = sc }
        })
        if (bestScore < 0) { best = o[0]; o.forEach(function (x) { if (x.start > best.start) best = x }) }
        pickAlongside(best, bestScore >= 0)
    }
    function pickAlongside(o, preferFree) {
        alongsideChoice = o.key
        alongNote = ""
        if (o.key.indexOf("free:") === 0) { alongsideGiB = o.max / gib; return }          // free space: all of it
        if (preferFree && o.freeSize >= o.min) { alongsideGiB = o.freeSize / gib; return } // the free space next to it
        // one OS, nothing free: half of what it can give (like Ubuntu's installer), user drags from there
        var g = Math.round(o.max / 2 / gib) * gib
        alongsideGiB = Math.max(o.min, Math.min(o.max, g)) / gib
    }
    property string alongNote: ""
    function alongDetected() {
        var d = currentDisk(), out = []
        if (!d) return out
        d.partitions.forEach(function (p) {
            if (p.os && p.os.is_os) out.push({ fam: p.os.family, text: p.os.name, dev: p.path.replace("/dev/", ""), size: p.size })
        })
        return out
    }

    function selectedAlongside() {
        var o = alongsideOptions()
        for (var i = 0; i < o.length; ++i) if (o[i].key === alongsideChoice) return o[i]
        return null
    }

    // ── partition editor (GParted-style: a list of pending operations per disk) ──
    // All logic lives in PartModel.js; here only the state the UI binds to.
    property var    edOps: ({})            // disk path -> [operation]
    property var    edClip: null           // copied partition { path, name, size, fs, used }
    property string edSelKey: ""
    property bool   edOpen: false
    property var    edLayouts: []          // [{ disk, L, ops, error }]
    property var    edRowList: []
    property var    edBarList: []
    property real   edBarW: 900
    property string edMsg: ""
    readonly property real mibB: 1048576

    function edEfi() { return !!(probe && probe.system.efi) }
    function edBuildAll() {
        var out = []
        disks().forEach(function (d) {
            if (d.is_live_medium) return
            var ops = edOps[d.path] ? edOps[d.path] : []
            var r = PM.build(d, ops, { efi: edEfi() })
            out.push({ disk: d, L: r.L, ops: ops.length, error: r.error })
        })
        edLayouts = out
        edViewRefresh()
    }
    function edLayoutOf(path) {
        for (var i = 0; i < edLayouts.length; ++i) if (edLayouts[i].disk.path === path) return edLayouts[i]
        return null
    }
    function edCur() { return edLayoutOf(diskPath) }
    function edKeyOf(it) { return it.part ? "p:" + it.part.ref : "f:" + it.free.start + ":" + it.free.ctx }
    function edViewRefresh() {
        var x = edCur()
        if (!x) { edRowList = []; edBarList = []; return }
        edRowList = PM.rows(x.L, x.disk.size)
        edBarList = PM.barItems(x.L, x.disk.size, edBarW)
        var found = edRowList.some(function (it) { return edKeyOf(it) === edSelKey })
        if (!found) {
            var f = edRowList.filter(function (it) { return it.free && it.depth === 0 })
            edSelKey = f.length ? edKeyOf(f[0]) : (edRowList.length ? edKeyOf(edRowList[0]) : "")
        }
    }
    onEdBarWChanged: edViewRefresh()
    onDiskPathChanged: { edBuildAll() }
    function edSelItem() {
        for (var i = 0; i < edRowList.length; ++i) if (edKeyOf(edRowList[i]) === edSelKey) return edRowList[i]
        return null
    }
    function edActions() {
        var x = edCur(), s = edSelItem()
        return PM.actions(x ? x.L : null, s, edClip, {})
    }
    function edOpCount() { var x = edCur(); return x ? x.ops : 0 }
    function edOtherDirty() {
        for (var k in edOps) if (k !== diskPath && edOps[k].length > 0) return k
        return ""
    }
    // Add one operation. Returns "" or the reason it is not possible.
    function edPush(op) {
        var d = currentDisk()
        if (!d) return flow.tx("Choose a disk.")
        var other = edOtherDirty()
        if (other !== "") return "Clear the pending operations on " + other + " first: one disk at a time."
        var ops = (edOps[d.path] ? edOps[d.path] : []).concat([op])
        var r = PM.build(d, ops, { efi: edEfi() })
        if (r.error) return r.error
        var n = {}
        for (var k in edOps) n[k] = edOps[k]
        n[d.path] = ops
        edOps = n
        edBuildAll()
        return ""
    }
    function edUndo() {
        var d = currentDisk(); if (!d || !edOps[d.path] || edOps[d.path].length === 0) return
        edUndoTo(edOps[d.path].length - 1)
    }
    function edUndoTo(count) {
        var d = currentDisk(); if (!d) return
        var n = {}
        for (var k in edOps) n[k] = edOps[k]
        n[d.path] = (edOps[d.path] ? edOps[d.path] : []).slice(0, count)
        edOps = n
        edBuildAll()
    }
    function edClear() { edUndoTo(0) }
    function edReset() { edOps = ({}); edSelKey = ""; edClip = null; edBuildAll() }

    function edMounts() {
        var out = []
        edLayouts.forEach(function (x) { if (x.ops >= 0) x.L.parts.forEach(function (p) { if (p.mp !== "") out.push({ mp: p.mp, enc: p.enc }) }) })
        return out
    }
    function edAnyEncrypt() { return edMounts().some(function (m) { return m.enc }) }
    function edIssues() {
        var list = PM.issues(edLayouts, { efi: edEfi() })
        if (edAnyEncrypt() && (encPass.length < 8 || encPass !== encPass2))
            list.push("Encrypted partitions: type a passphrase (8+ characters, twice).")
        return list
    }
    function edJson() { return PM.toConfig(edLayouts) }
    function edPending() {
        var d = currentDisk(); if (!d) return []
        return (edOps[d.path] ? edOps[d.path] : []).map(function (o) { return PM.describe(o, d) })
    }

    function partitioningJson() {
        if (method === "erase") return { mode: "erase", disk: diskPath }
        if (method === "alongside") {
            var o = selectedAlongside()
            if (!o) return { mode: "alongside", disk: diskPath, size_bytes: 0 }
            var sz = Math.round(alongsideGiB) * gib
            if (o.freeSize > 0 && Math.abs(alongsideGiB * gib - o.freeSize) < 0.75 * gib) sz = o.freeSize
            if (sz >= o.max - 0.5 * gib) sz = o.max
            if (o.key.indexOf("free:") === 0)
                return { mode: "alongside", disk: diskPath, free_start: parseInt(o.key.substring(5)), size_bytes: sz >= o.max ? 0 : sz }
            var r = { mode: "alongside", disk: diskPath, partition: o.key.substring(5), size_bytes: sz }
            if (o.freeKey) r.free_start = parseInt(o.freeKey.substring(5))
            return r
        }
        return edJson()
    }

    function configJson() {
        var cfg = {
            install_type: installType,
            partitioning: partitioningJson(),
            locale: locale,
            timezone: timezone,
            keyboard: { layout: kbLayout, variant: kbVariant },
            hostname: hostname,
            swap: { enabled: swapEnabled, hibernate: swapHibernate },
            root_fs: rootFs,
            home: { enabled: homeEnabled && method !== "manual", fs: homeFs === "" ? null : homeFs },
            encryption: { enabled: needPass, passphrase: needPass ? encPass : "" },
            network: { offline: offline, persist_connections: persistNet },
            advanced: { microcode: advMicrocode, ssh: advSsh, firewall: advFirewall, kernel_params: kernelParams,
                        grub_timeout: grubTimeout === "" ? null : parseInt(grubTimeout) },
            packages: pkgGroups.map(function (g) { return "group:" + g })
                .concat(extraPkgs.split(/[\s,]+/).filter(function (x) { return x !== "" }))
        }
        if (installType === "normal")
            cfg.user = { full_name: fullName, username: username, password: password, autologin: autologin }
        return JSON.stringify(cfg)
    }

    function oemJson() {
        return JSON.stringify({
            locale: locale, timezone: timezone,
            keyboard: { layout: kbLayout, variant: kbVariant },
            hostname: hostname, session: oemSession,
            user: { full_name: fullName, username: username, password: password, autologin: autologin },
            country: country,
            prefs: {
                scale: scaleValues[scalePreset], theme: themeChoice, auto_updates: autoUpdates,
                vano: vanoOn, ai_key: aiKeyOn, screen_time: screenTimeOn,
                biometrics: (bioKind !== "" && bioOptIn) ? bioKind : "", privacy_reviewed: true
            }
        })
    }

    function startInstall() {
        running = true; installError = ""; failureHint = ""; warnings = []; percent = 0; logText = ""; stepName = ""
        if (kind === "oem") controller.start_task("oem_finish", oemJson())
        else controller.start_task("install", configJson())
        pollTimer.start()
    }

    function appendLog(s) {
        logText += s + "\n"
        if (logText.length > 6000) logText = logText.substring(logText.length - 4000)
    }

    function handleLine(task, line) {
        var e
        try { e = JSON.parse(line) } catch (x) { return }
        if (task === "probe") {
            if (e.ok) {
                probe = e
                var u = usableDisks()
                if (u.length > 0 && diskPath === "") diskPath = u[0].path
                edReset()
            } else probeError = e.error || "probing failed"
        } else if (task === "plan") {
            if (e.ok) planResult = e; else planError = e.error || "invalid choice"
            if (e.event === "error") planError = e.message
        } else if (task === "net_status") {
            if (e.ok) netStatus = e
        } else if (task === "wifi_list") {
            if (e.ok) wifiList = e.networks
        } else if (task === "wifi_connect") {
            wifiBusy = false
            if (e.ok) { wifiError = ""; wifiPsk = ""; refreshNet() } else wifiError = e.error || "could not connect"
        } else {
            if (e.event === "step") { stepName = e.name; percent = e.percent }
            else if (e.event === "progress") percent = e.percent
            else if (e.event === "log") appendLog(e.line)
            else if (e.event === "error") { installError = e.message; appendLog("ERROR: " + e.message) }
            else if (e.event === "warn") { var w = warnings.slice(); w.push(e.message); warnings = w; appendLog("WARNING: " + e.message) }
            else if (e.event === "failure") failureHint = e.hint
            else if (e.event === "done") { finished = true; percent = 100 }
        }
    }

    Timer {
        id: pollTimer
        interval: 250; repeat: true
        onTriggered: {
            var any = false
            var tasks = ["probe", "plan", "net_status", "wifi_list", "wifi_connect", flow.kind === "oem" ? "oem_finish" : "install"]
            tasks.forEach(function (t) {
                var r = JSON.parse(flow.controller.poll_task(t))
                r.lines.forEach(function (l) { flow.handleLine(t, l) })
                if (r.running) any = true
                else if (r.exit !== null) {
                    if (t === "probe") flow.probing = false
                    if (t === "plan") flow.planning = false
                    if (t === "install" || t === "oem_finish") flow.running = false
                }
            })
            if (!any) stop()
        }
    }

    onPlanningChanged: {
        if (!planning && pendingAfterPlan) {
            pendingAfterPlan = false
            if (planResult && !planError) pageIndex++
        }
    }
    onFinishedChanged: if (finished && pageId === "progress") pageIndex++

    function next() {
        if (fwdBlocked) return
        var id = pageId
        if (id === "region") {
            if (country === "") { regionError = flow.tx("Choose a country or region."); return }
            pageIndex++
            return
        }
        if (id === "theme") { pageIndex++; startInstall(); return }
        if (id === "disk") {
            if (method !== "manual" && diskPath === "") { planError = flow.tx("Choose a disk."); return }
            planError = ""
            pageIndex++
            return
        }
        if (id === "options") {
            if (needPass && encPass.length < 8) { planError = flow.tx("Encryption passphrase: at least 8 characters."); return }
            if (needPass && encPass !== encPass2) { planError = flow.tx("The encryption passphrases do not match."); return }
            planning = true; planError = ""; planResult = null
            controller.start_task("plan", configJson())
            pollTimer.start()
            pendingAfterPlan = true
            return
        }
        if (id === "account") {
            if (!/^[a-z_][a-z0-9_-]{0,31}$/.test(username)) { accountError = flow.tx("Username: lowercase letters, digits, - and _ only."); return }
            if (password.length === 0) { accountError = flow.tx("Enter a password."); return }
            if (password !== password2) { accountError = flow.tx("Passwords do not match."); return }
            if (!/^[A-Za-z0-9-]{1,63}$/.test(hostname)) { accountError = flow.tx("Invalid computer name."); return }
            if (fullName.indexOf(":") >= 0 || fullName.indexOf(",") >= 0) { accountError = flow.tx("Full name cannot contain ':' or ','."); return }
            accountError = ""
            if (kind === "oem") { pageIndex++; return }
        }
        if (id === "summary") { pageIndex++; startInstall(); return }
        pageIndex++
    }

    function back() {
        if (backBlocked) return
        if (pageId === "progress") installError = ""
        if (pageIndex > 0) pageIndex--
        else exitBack()
    }

    // ── small styled building blocks (match the welcome card) ───────────
    component SubPage: Item {
        property string pid: ""
        anchors.fill: parent
        opacity: flow.pageId === pid ? 1 : 0
        visible: opacity > 0
        Behavior on opacity { NumberAnimation { duration: 160 } }
    }

    component PickRow: Rectangle {
        id: pr
        property string title: ""
        property string subtitle: ""
        property bool sel: false
        signal clicked()
        width: ListView.view ? ListView.view.width : (parent ? parent.width : 200)
        height: 46
        radius: height / 2
        property string icon: ""
        color: sel ? flow.pickBg : prMa.containsMouse ? flow.hoverBg : "transparent"
        border.color: flow.accent; border.width: sel ? 1.5 : 0
        Behavior on color { ColorAnimation { duration: 120 } }
        MouseArea { id: prMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: pr.clicked() }
        Row {
            anchors.left: parent.left; anchors.leftMargin: 18
            anchors.right: parent.right; anchors.rightMargin: 48
            anchors.verticalCenter: parent.verticalCenter
            spacing: 12
            Icon { visible: pr.icon !== ""; name: pr.icon; size: 18; color: pr.sel ? flow.ink : flow.soft; anchors.verticalCenter: parent.verticalCenter }
            Text {
                id: prTitle
                text: pr.title
                font.family: "Inter"; font.pixelSize: 15
                font.weight: pr.sel ? Font.SemiBold : Font.Normal
                color: pr.sel ? flow.ink : flow.ink
                elide: Text.ElideRight
                width: Math.min(implicitWidth, parent.width - (pr.icon !== "" ? 30 : 0))
                anchors.verticalCenter: parent.verticalCenter
            }
            Text {
                text: pr.subtitle
                visible: pr.subtitle !== ""
                font.family: "Inter"; font.pixelSize: 13
                color: flow.soft
                elide: Text.ElideRight
                width: Math.max(0, Math.min(implicitWidth, parent.width - prTitle.width - parent.spacing))
                anchors.verticalCenter: parent.verticalCenter
            }
        }
        Image { id: prCheck; source: "assets/icons/check.svg"; width: 16; height: 16; sourceSize: Qt.size(16, 16); visible: false
                anchors.right: parent.right; anchors.rightMargin: 18; anchors.verticalCenter: parent.verticalCenter }
        ColorOverlay { source: prCheck; anchors.fill: prCheck; color: flow.ink; visible: pr.sel }
    }

    component CheckRow: Item {
        id: cr
        property string label: ""
        property bool checked: false
        property bool dim: false
        signal toggled(bool value)
        implicitHeight: 34
        height: 34
        opacity: dim ? 0.4 : 1
        MouseArea { anchors.fill: parent; enabled: !cr.dim; cursorShape: Qt.PointingHandCursor; onClicked: cr.toggled(!cr.checked) }
        Rectangle {
            id: box
            width: 22; height: 22; radius: 11
            anchors.verticalCenter: parent.verticalCenter
            color: cr.checked ? flow.accent : flow.tile
            border.color: cr.checked ? "transparent" : flow.hair
            border.width: 1
            Behavior on color { ColorAnimation { duration: 120 } }
            Image { id: boxCheck; source: "assets/icons/check.svg"; width: 14; height: 14; sourceSize: Qt.size(14, 14); visible: false; anchors.centerIn: parent }
            ColorOverlay { source: boxCheck; anchors.fill: boxCheck; color: flow.invInk; visible: cr.checked }
        }
        Text {
            anchors.left: box.right; anchors.leftMargin: 12
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter
            text: cr.label
            font.family: "Inter"; font.pixelSize: 14
            color: flow.ink
            wrapMode: Text.WordWrap
        }
    }

    component Field: TextField {
        height: 44
        font.family: "Inter"; font.pixelSize: 14
        color: flow.ink
        placeholderTextColor: flow.soft
        property string icon: ""
        leftPadding: icon !== "" ? 46 : 20; rightPadding: 20
        selectByMouse: true
        Icon { visible: parent.icon !== ""; name: parent.icon; size: 16; color: flow.soft; x: 18; anchors.verticalCenter: parent.verticalCenter }
        background: Rectangle {
            radius: height / 2
            color: flow.tile
            border.color: parent.activeFocus ? flow.accent : flow.hair
            border.width: parent.activeFocus ? 2 : 1
        }
    }

    component Chip: Rectangle {
        id: chip
        property string label: ""
        property bool on: false
        property bool dim: false
        signal clicked()
        property string icon: ""
        width: chipRow.implicitWidth + 28
        height: 34; radius: 17
        opacity: dim ? 0.4 : 1
        scale: chipMa.pressed ? 0.95 : 1
        Behavior on scale { NumberAnimation { duration: 90 } }
        color: on ? flow.accent : chipMa.containsMouse ? flow.hoverBg : flow.tile
        border.color: on ? "transparent" : flow.hair
        border.width: 1
        MouseArea { id: chipMa; anchors.fill: parent; hoverEnabled: true; enabled: !chip.dim; cursorShape: Qt.PointingHandCursor; onClicked: chip.clicked() }
        Row {
            id: chipRow
            anchors.centerIn: parent
            spacing: 4
            Icon { visible: chip.icon !== ""; name: chip.icon; size: 14; color: chip.on ? flow.invInk : flow.ink; anchors.verticalCenter: parent.verticalCenter }
            Text { id: chipText; text: chip.label; font.family: "Inter"; font.pixelSize: 13; font.weight: Font.Medium; color: chip.on ? flow.invInk : flow.ink; anchors.verticalCenter: parent.verticalCenter }
        }
    }

    component Heading: Text {
        anchors.top: parent.top
        anchors.topMargin: 26
        anchors.horizontalCenter: parent.horizontalCenter
        font.family: "Inter"
        font.pixelSize: Math.min(flow.width * 0.038, 24)
        font.weight: Font.SemiBold
        color: flow.ink
    }

    component Body: Text {
        font.family: "Inter"; font.pixelSize: 14
        color: flow.ink
        wrapMode: Text.WordWrap
    }

    component OptionCard: Rectangle {
        id: oc
        property string title: ""
        property string desc: ""
        property bool sel: false
        signal clicked()
        radius: 24
        property string icon: ""
        property int iconSize: 28
        property int titleSize: 17
        scale: ocMa.pressed ? 0.97 : 1
        Behavior on scale { NumberAnimation { duration: 90 } }
        color: sel ? flow.pickBg : ocMa.containsMouse ? flow.hoverBg : flow.tile
        border.color: sel ? flow.accent : flow.hair
        border.width: sel ? 2 : 1
        Behavior on color { ColorAnimation { duration: 140 } }
        MouseArea { id: ocMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: oc.clicked() }
        Column {
            anchors.fill: parent; anchors.margins: 24; spacing: 12
            Icon { visible: oc.icon !== ""; name: oc.icon; size: oc.iconSize; color: flow.ink }
            Text { width: parent.width; text: oc.title; font.family: "Inter"; font.pixelSize: oc.titleSize; font.weight: Font.SemiBold; color: flow.ink; wrapMode: Text.WordWrap }
            Text { width: parent.width; text: oc.desc; font.family: "Inter"; font.pixelSize: 13; color: flow.soft; wrapMode: Text.WordWrap }
        }
    }

    // Everything sits between the heading and the arrow pill (82 px at the bottom)
    Item {
        id: body
        anchors.fill: parent
        anchors.topMargin: 74
        anchors.bottomMargin: 88
        anchors.leftMargin: 24
        anchors.rightMargin: 24

        // ── installation type ───────────────────────────────────────────
        SubPage {
            pid: "type"
            Row {
                anchors.centerIn: parent
                spacing: 20
                OptionCard {
                    width: 320; height: 190
                    icon: "laptop"
                    title: flow.tx("Normal installation")
                    desc: flow.tx("Choose keyboard, timezone and create your account now.")
                    sel: flow.installType === "normal"
                    onClicked: flow.installType = "normal"
                }
                OptionCard {
                    width: 320; height: 190
                    icon: "package"
                    title: flow.tx("OEM installation")
                    desc: flow.tx("Install now. The first boot asks for language, keyboard, timezone and account. For a computer you will sell or give away.")
                    sel: flow.installType === "oem"
                    onClicked: flow.installType = "oem"
                }
            }
        }

        // ── disk + method ───────────────────────────────────────────────
        SubPage {
            pid: "disk"
            Body {
                id: sysInfo
                anchors.top: parent.top
                width: parent.width
                horizontalAlignment: Text.AlignHCenter
                font.pixelSize: 13; color: flow.soft
                text: flow.probing ? flow.tx("Looking for disks…")
                    : flow.probeError !== "" ? flow.probeError
                    : flow.probe ? (flow.probe.hardware.cpu.model + " (" + flow.probe.hardware.cpu.threads + " threads)  ·  RAM " + flow.gibText(flow.probe.system.ram)
                        + (flow.probe.hardware.gpus.length ? "  ·  " + flow.probe.hardware.gpus.map(function (g) { return g.name }).join(", ") : "")
                        + "\n" + (flow.probe.system.efi ? "UEFI" : "BIOS") + (flow.probe.hardware.firmware.secure_boot ? " (Secure Boot on)" : "")
                        + "  ·  " + flow.probe.hardware.network.length + " network adapter" + (flow.probe.hardware.network.length === 1 ? "" : "s")
                        + "  ·  " + flow.usableDisks().length + " disk" + (flow.usableDisks().length === 1 ? "" : "s")) : ""
            }
            Text { id: diskHead; anchors.top: sysInfo.bottom; anchors.topMargin: 14; anchors.left: parent.left; anchors.leftMargin: 4
                   text: flow.tx("Disk"); font.family: "Inter"; font.pixelSize: 11; font.weight: Font.SemiBold; font.capitalization: Font.AllUppercase; font.letterSpacing: 1.2; color: flow.soft }
            Chip { anchors.verticalCenter: diskHead.verticalCenter; anchors.right: parent.horizontal; x: parent.width / 2 - width - 16
                   label: flow.tx("Rescan"); icon: "refresh-cw"; onClicked: flow.startProbe() }
            ListView {
                id: diskList
                anchors.top: diskHead.bottom; anchors.topMargin: 14
                anchors.bottom: parent.bottom
                anchors.left: parent.left
                width: parent.width / 2 - 12
                clip: true; spacing: 3
                boundsBehavior: Flickable.StopAtBounds
                model: flow.usableDisks()
                delegate: PickRow {
                    icon: "hard-drive"
                    title: modelData.path
                    subtitle: flow.gibText(modelData.size) + (modelData.model ? "  " + modelData.model : "")
                    sel: flow.diskPath === modelData.path
                    onClicked: { flow.diskPath = modelData.path; flow.alongsideChoice = ""; flow.alongNote = "" }
                }
            }
            Text { id: methodHead; anchors.top: sysInfo.bottom; anchors.topMargin: 14; x: parent.width / 2 + 16
                   text: flow.tx("Method"); font.family: "Inter"; font.pixelSize: 11; font.weight: Font.SemiBold; font.capitalization: Font.AllUppercase; font.letterSpacing: 1.2; color: flow.soft }
            Column {
                anchors.top: methodHead.bottom; anchors.topMargin: 14
                x: parent.width / 2 + 12
                width: parent.width / 2 - 12
                spacing: 3
                PickRow { icon: "eraser"; title: flow.tx("Erase disk"); subtitle: flow.tx("recommended"); sel: flow.method === "erase"; onClicked: flow.method = "erase" }
                PickRow { icon: "columns-2"; title: flow.tx("Install alongside"); subtitle: flow.tx("keep other systems"); sel: flow.method === "alongside"; onClicked: flow.method = "alongside" }
                PickRow { icon: "sliders-horizontal"; title: flow.tx("Manual"); subtitle: flow.tx("create, delete, format"); sel: flow.method === "manual"; onClicked: flow.method = "manual" }
            }
        }

        // ── method options ──────────────────────────────────────────────
        SubPage {
            pid: "options"

            Flickable {
                id: optFlick
                visible: flow.method !== "manual"
                anchors.top: parent.top; anchors.bottom: optMsg.top; anchors.bottomMargin: 6
                anchors.left: parent.left; anchors.right: parent.right
                clip: true
                contentHeight: optCol.height + 8
                boundsBehavior: Flickable.StopAtBounds
                ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }
            Column {
                id: optCol
                width: optFlick.width - 12
                spacing: 12

            // erase
            Column {
                visible: flow.method === "erase"
                width: parent.width; spacing: 12
                Body { width: parent.width; text: flow.fx("Everything on {0} will be erased and replaced with a boot partition, the system and swap.", flow.diskPath) }
                CheckRow {
                    width: parent.width
                    label: flow.probe ? flow.fx("Create a swap partition, sized from your RAM ({0} for this computer)", flow.gibText(flow.probe.system.swap_preview)) : flow.tx("Create a swap partition, sized from your RAM")
                    checked: flow.swapEnabled; onToggled: flow.swapEnabled = value
                }
                CheckRow {
                    width: parent.width
                    label: flow.tx("Make swap large enough for hibernation")
                    dim: !flow.swapEnabled
                    checked: flow.swapHibernate; onToggled: flow.swapHibernate = value
                }
            }

            // alongside
            Column {
                id: alongCol
                visible: flow.method === "alongside"
                width: parent.width; spacing: 10
                readonly property var segs: flow.alongBar()
                readonly property var sel: flow.selectedAlongside()
                readonly property var detected: flow.alongDetected()
                Component.onCompleted: flow.alongDefault()
                onSegsChanged: flow.alongDefault()
                readonly property var blockRect: {
                    var o = sel; flow.alongsideGiB; abar.width
                    if (!o || segs.length === 0) return null
                    var X = flow.alongsideGiB * flow.gib, left = 0, right = 0
                    if (o.key.indexOf("part:") === 0) {
                        var t = rectOf(o.key), f = o.freeKey ? rectOf(o.freeKey) : null
                        if (!t) return null
                        right = f ? f.x0 + f.w : t.x0 + t.w
                        if (f && X <= o.freeSize) left = f.x0 + f.w - X / o.freeSize * f.w
                        else left = t.x0 + t.w - (X - (f ? o.freeSize : 0)) / t.size * t.w
                    } else {
                        var r = rectOf(o.key); if (!r) return null
                        right = r.x0 + r.w; left = right - X / r.size * r.w
                    }
                    return { x: left, w: Math.max(6, right - left) }
                }
                function rectOf(key) {
                    for (var i = 0; i < segs.length; ++i) if (segs[i].key === key) {
                        var g = segs[i], w = abar.width - 8
                        return { x0: 4 + g.fx * w, w: Math.max(6, g.fw * w - 3), size: g.size }
                    }
                    return null
                }
                // pointer x (in disk-bar pixels) -> size of the new block, whose RIGHT edge is fixed
                function dragTo(px) {
                    var o = sel; if (!o) return
                    var X = 0
                    if (o.key.indexOf("part:") === 0) {
                        var t = rectOf(o.key), f = o.freeKey ? rectOf(o.freeKey) : null
                        if (!t) return
                        if (f && px >= f.x0) X = (f.x0 + f.w - px) / f.w * o.freeSize
                        else X = o.freeSize + (t.x0 + t.w - px) / t.w * t.size
                    } else {
                        var r = rectOf(o.key); if (!r) return
                        X = (r.x0 + r.w - px) / r.w * r.size
                    }
                    X = Math.max(o.min, Math.min(o.max, X))
                    if (o.freeSize > 0 && Math.abs(X - o.freeSize) < 0.75 * flow.gib && o.freeSize >= o.min) X = o.freeSize   // magnet: exactly the free space
                    flow.alongsideGiB = X >= o.max - 0.5 * flow.gib ? o.max / flow.gib : (X === o.freeSize ? X / flow.gib : Math.round(X / flow.gib))
                }
                Body {
                    width: parent.width
                    visible: flow.alongsideOptions().length === 0
                    text: flow.tx("Nothing on this disk can be shrunk or used. It needs an unmounted ext4 or NTFS partition with room to spare, or at least 12 GiB unallocated.")
                }
                // detected systems
                Flow {
                    width: parent.width; spacing: 8
                    visible: alongCol.detected.length > 0
                    Text { text: flow.tx("Found on this disk"); font.family: "Inter"; font.pixelSize: 13; color: flow.soft; height: 26; verticalAlignment: Text.AlignVCenter }
                    Repeater {
                        model: alongCol.detected
                        Rectangle {
                            height: 26; radius: 13; width: detRow.implicitWidth + 20
                            color: Qt.rgba(Qt.color(flow.famColor(modelData.fam)).r, Qt.color(flow.famColor(modelData.fam)).g, Qt.color(flow.famColor(modelData.fam)).b, 0.18)
                            border.width: 1; border.color: Qt.rgba(Qt.color(flow.famColor(modelData.fam)).r, Qt.color(flow.famColor(modelData.fam)).g, Qt.color(flow.famColor(modelData.fam)).b, 0.6)
                            Row {
                                id: detRow; anchors.centerIn: parent; spacing: 6
                                Rectangle { width: 8; height: 8; radius: 4; color: flow.famColor(modelData.fam); anchors.verticalCenter: parent.verticalCenter }
                                Text { text: modelData.text + "  ·  " + modelData.dev + "  ·  " + flow.gibText(modelData.size); font.family: "Inter"; font.pixelSize: 12; color: flow.ink; anchors.verticalCenter: parent.verticalCenter }
                            }
                        }
                    }
                }
                // the disk
                Rectangle {
                    id: abar
                    width: parent.width; height: 76; radius: 14
                    color: flow.tile; border.color: flow.hair; border.width: 1
                    visible: alongCol.segs.length > 0
                    Repeater {
                        model: alongCol.segs
                        Item {
                            id: seg
                            readonly property var s: modelData
                            readonly property bool inGroup: flow.alongsideChoice !== "" && s.groupKey === flow.alongsideChoice
                            readonly property var o: inGroup ? alongCol.sel : null
                            readonly property bool selPart: o !== null && o.key.indexOf("part:") === 0
                            readonly property real segW: Math.max(6, s.fw * (abar.width - 8) - 3)
                            readonly property real xb: inGroup ? flow.alongsideGiB * flow.gib : 0
                            readonly property real fsz: o ? o.freeSize : 0
                            readonly property real blkT: selPart ? Math.max(0, xb - fsz) : 0
                            readonly property real blk: !inGroup ? 0 : (s.kind === "part" ? blkT : Math.min(xb, s.size))
                            readonly property real newFrac: Math.min(1, blk / s.size)
                            x: 4 + s.fx * (abar.width - 8); y: 4; width: segW; height: abar.height - 8
                            readonly property color fc: Qt.color(flow.famColor(s.fam === "free" ? "data" : s.fam))
                            // existing system (kept part)
                            Rectangle {
                                width: seg.segW * (1 - seg.newFrac); height: parent.height; radius: 9
                                color: s.fam === "free" ? "transparent" : Qt.rgba(seg.fc.r, seg.fc.g, seg.fc.b, s.canUse || s.isOs ? 0.28 : 0.14)
                                border.width: 1
                                border.color: s.fam === "free" ? flow.hair : Qt.rgba(seg.fc.r, seg.fc.g, seg.fc.b, 0.75)
                                opacity: s.canUse || seg.inGroup ? 1 : 0.6
                                visible: width > 2
                                Column {
                                    anchors.centerIn: parent; width: parent.width - 8; visible: parent.width > 56
                                    Text { width: parent.width; horizontalAlignment: Text.AlignHCenter; elide: Text.ElideRight; text: s.title
                                           font.family: "Inter"; font.pixelSize: 12; font.weight: Font.Medium; color: flow.ink }
                                    Text { width: parent.width; horizontalAlignment: Text.AlignHCenter; elide: Text.ElideRight
                                           text: flow.gibText(s.size * (1 - seg.newFrac)); font.family: "Inter"; font.pixelSize: 11; color: flow.soft }
                                }
                            }
                            MouseArea {
                                anchors.fill: parent
                                cursorShape: seg.inGroup ? Qt.SizeHorCursor : (s.canUse ? Qt.PointingHandCursor : Qt.ForbiddenCursor)
                                onPressed: function (m) {
                                    if (seg.inGroup) { alongCol.dragTo(mapToItem(abar, m.x, m.y).x); return }
                                    var o = null
                                    flow.alongsideOptions().forEach(function (x) { if (x.key === s.groupKey) o = x })
                                    if (o) flow.pickAlongside(o, s.kind === "free")
                                    else flow.alongNote = (s.dev ? s.dev + ": " : "") + s.reason
                                }
                                onPositionChanged: function (m) { if (pressed && seg.inGroup) alongCol.dragTo(mapToItem(abar, m.x, m.y).x) }
                            }
                        }
                    }
                    // ONE block for everything VamoraOS gets (free space and shrunk slice together)
                    Rectangle {
                        id: nblock
                        readonly property var r: alongCol.blockRect
                        visible: r !== null
                        x: r ? r.x : 0; y: 4; width: r ? r.w : 0; height: abar.height - 8; radius: 9
                        color: flow.accent
                        Column {
                            anchors.centerIn: parent; width: parent.width - 16; visible: parent.width > 80
                            Text { width: parent.width; horizontalAlignment: Text.AlignHCenter; elide: Text.ElideRight; text: "VamoraOS"
                                   font.family: "Inter"; font.pixelSize: 12; font.weight: Font.SemiBold; color: flow.invInk }
                            Text { width: parent.width; horizontalAlignment: Text.AlignHCenter; text: flow.gibText(flow.alongsideGiB * flow.gib)
                                   font.family: "Inter"; font.pixelSize: 11; color: flow.invInk; opacity: 0.85 }
                        }
                        Rectangle {
                            visible: alongCol.sel !== null && alongCol.sel.min !== alongCol.sel.max
                            x: -width / 2; anchors.verticalCenter: parent.verticalCenter
                            width: 10; height: parent.height - 6; radius: 5
                            color: flow.dark ? "#f4f4f5" : "white"; border.color: flow.hair; border.width: 1
                            Rectangle { anchors.centerIn: parent; width: 2; height: 18; radius: 1; color: flow.soft }
                        }
                    }
                }
                // numbers + fine control
                Item {
                    width: parent.width; height: 40
                    visible: alongCol.sel !== null
                    Text {
                        id: alongInfo
                        width: parent.width - 120; wrapMode: Text.WordWrap
                        anchors.left: parent.left; anchors.verticalCenter: parent.verticalCenter
                        font.family: "Inter"; font.pixelSize: 13; color: flow.ink
                        readonly property var o: alongCol.sel
                        text: !o ? "" : o.key.indexOf("part:") === 0
                            ? flow.fx("VamoraOS gets {0}", flow.gibText(flow.alongsideGiB * flow.gib)) + (o.freeSize > 0 && flow.alongsideGiB * flow.gib > o.freeSize + 1048576 ? " (" + flow.fx("{0} free + {1} from {2}", flow.gibText(o.freeSize), flow.gibText(flow.alongsideGiB * flow.gib - o.freeSize), o.label) + ")" : "")
                              + ".  " + flow.fx("{0} keeps {1}.", o.label, flow.gibText(o.size - Math.max(0, flow.alongsideGiB * flow.gib - o.freeSize)))
                            : flow.fx("VamoraOS gets {0} of the free space.", flow.gibText(flow.alongsideGiB * flow.gib))
                    }
                    Row {
                        anchors.right: parent.right; anchors.verticalCenter: parent.verticalCenter; spacing: 6
                        visible: alongCol.sel !== null && alongCol.sel.min !== alongCol.sel.max
                        Chip { label: "−5"; onClicked: flow.alongsideGiB = Math.max(alongCol.sel.min / flow.gib, Math.round(flow.alongsideGiB) - 5) }
                        Chip { label: "+5"; onClicked: flow.alongsideGiB = Math.min(alongCol.sel.max / flow.gib, Math.round(flow.alongsideGiB) + 5) }
                    }
                }
                Row {
                    visible: flow.alongNote !== ""
                    spacing: 6; width: parent.width
                    Icon { name: "info"; size: 14; color: flow.danger; anchors.top: parent.top; anchors.topMargin: 2 }
                    Text { text: flow.alongNote; width: parent.width - 22; wrapMode: Text.WordWrap; font.family: "Inter"; font.pixelSize: 12; color: flow.danger }
                }
                Body {
                    width: parent.width; font.pixelSize: 12; color: flow.soft
                    visible: alongCol.sel !== null && alongCol.sel.key.indexOf("part:") === 0
                    text: flow.tx("Back up important files first. The partition is checked and resized in place; Windows may run a disk check on its next start.")
                }
            }

            // shared: filesystem, /home, encryption
            Column {
                width: parent.width; spacing: 10
                Row {
                    spacing: 8
                    Text { text: flow.tx("Filesystem"); font.family: "Inter"; font.pixelSize: 14; color: flow.ink; anchors.verticalCenter: parent.verticalCenter; width: 90 }
                    Repeater {
                        model: flow.fsCycle
                        Chip { label: modelData; on: flow.rootFs === modelData; onClicked: flow.rootFs = modelData }
                    }
                }
                CheckRow { width: parent.width; label: flow.tx("Keep /home on a separate partition (survives a reinstall)"); checked: flow.homeEnabled; onToggled: flow.homeEnabled = value }
                Row {
                    visible: flow.homeEnabled
                    spacing: 8
                    Text { text: "/home filesystem"; font.family: "Inter"; font.pixelSize: 14; color: flow.ink; anchors.verticalCenter: parent.verticalCenter; width: 130 }
                    Chip { label: flow.tx("same as root"); on: flow.homeFs === ""; onClicked: flow.homeFs = "" }
                    Repeater {
                        model: flow.fsCycle
                        Chip { label: modelData; on: flow.homeFs === modelData; onClicked: flow.homeFs = modelData }
                    }
                }
                CheckRow { width: parent.width; label: flow.tx("Encrypt the disk (LUKS2). You type a passphrase at every start."); checked: flow.encryptEnabled; onToggled: flow.encryptEnabled = value }
                Field { visible: flow.encryptEnabled; width: Math.min(parent.width, 420); icon: "lock"; placeholderText: flow.tx("Encryption passphrase"); echoMode: TextInput.Password; onTextChanged: flow.encPass = text }
                Field { visible: flow.encryptEnabled; width: Math.min(parent.width, 420); icon: "lock"; placeholderText: flow.tx("Repeat passphrase"); echoMode: TextInput.Password; onTextChanged: flow.encPass2 = text }
            }
            }
            }

            // manual: summary (the editor itself is a window, see `pe`)
            Item {
                id: editor
                visible: flow.method === "manual" && flow.pageId === "options"
                anchors.fill: parent
                readonly property var issues: flow.edIssues()
                readonly property var pend: flow.edPending()
                Column {
                    anchors.horizontalCenter: parent.horizontalCenter
                    width: Math.min(parent.width, 560); spacing: 12
                    Row {
                        spacing: 10; anchors.horizontalCenter: parent.horizontalCenter
                        Chip { icon: "sliders-horizontal"; label: flow.tx("Open partition editor"); on: true; onClicked: flow.edOpen = true }
                    }
                    Body {
                        width: parent.width; horizontalAlignment: Text.AlignHCenter; font.pixelSize: 13; color: flow.soft
                        text: editor.pend.length === 0 ? flow.tx("No changes yet. Existing partitions are kept; choose where / goes.")
                                                      : flow.fx("{0} pending operation(s) on {1}. They are applied when the installation starts.", editor.pend.length, flow.diskPath.replace("/dev/", ""))
                    }
                    Repeater {
                        model: flow.edMounts().length ? flow.edLayouts.reduce(function (a, x) { return a.concat(x.L.parts.filter(function (p) { return p.mp !== "" }).map(function (p) { return { d: x.disk.path.replace("/dev/", ""), p: p } })) }, []) : []
                        Text {
                            width: parent.width; horizontalAlignment: Text.AlignHCenter
                            text: (modelData.p.mp === "/boot/efi" ? "EFI" : modelData.p.mp === "bios_grub" ? "BIOS boot" : modelData.p.mp) + "  →  " + (modelData.p.orig ? modelData.p.name : modelData.d + " new partition") + "  ·  " + PM.sizeText(modelData.p.size) + (modelData.p.fmt ? "  ·  format " + PM.fsName(modelData.p.fs) : "") + (modelData.p.enc ? "  ·  encrypted" : "")
                            font.family: "Inter"; font.pixelSize: 13; color: flow.ink; elide: Text.ElideRight
                        }
                    }
                    Repeater {
                        model: editor.issues
                        Row {
                            spacing: 6; anchors.horizontalCenter: parent.horizontalCenter
                            Icon { name: "info"; size: 13; color: flow.soft; anchors.verticalCenter: parent.verticalCenter }
                            Text { text: modelData; font.family: "Inter"; font.pixelSize: 12; color: flow.soft; width: Math.min(implicitWidth, 520); elide: Text.ElideRight; anchors.verticalCenter: parent.verticalCenter }
                        }
                    }
                    Field { visible: flow.anyManualEncrypt; anchors.horizontalCenter: parent.horizontalCenter; width: 320; icon: "lock"; placeholderText: flow.tx("Encryption passphrase"); echoMode: TextInput.Password; onTextChanged: flow.encPass = text }
                    Field { visible: flow.anyManualEncrypt; anchors.horizontalCenter: parent.horizontalCenter; width: 320; icon: "lock"; placeholderText: flow.tx("Repeat passphrase"); echoMode: TextInput.Password; onTextChanged: flow.encPass2 = text }
                }
            }

            Body {
                id: optMsg
                anchors.bottom: parent.bottom
                width: parent.width
                horizontalAlignment: Text.AlignHCenter
                visible: flow.planError !== "" || flow.planning
                color: flow.planning ? flow.soft : flow.danger
                text: flow.planning ? flow.tx("Checking…") : flow.planError
            }
        }

        // ── network (before installing: Wi-Fi, offline mode) ────────────
        SubPage {
            pid: "network"
            Body {
                id: netInfo
                anchors.top: parent.top
                width: parent.width
                horizontalAlignment: Text.AlignHCenter
                font.pixelSize: 13; color: flow.soft
                text: !flow.netStatus ? flow.tx("Checking the network…")
                    : flow.netStatus.connectivity === "full" ? flow.tx("Connected to the internet")
                    : flow.netStatus.ethernet_connected ? flow.tx("Ethernet connected")
                    : flow.kind === "oem" ? flow.tx("Not connected. You can connect later.") : flow.tx("Not connected. You can install without internet.")
            }
            Text { id: wifiHead; anchors.top: netInfo.bottom; anchors.topMargin: 12; anchors.left: parent.left; anchors.leftMargin: 4
                   text: "Wi-Fi"; font.family: "Inter"; font.pixelSize: 11; font.weight: Font.SemiBold; font.capitalization: Font.AllUppercase; font.letterSpacing: 1.2; color: flow.soft }
            ListView {
                id: wifiView
                anchors.top: wifiHead.bottom; anchors.topMargin: 6
                anchors.bottom: wifiForm.top; anchors.bottomMargin: 8
                anchors.left: parent.left
                width: parent.width / 2 - 12
                clip: true; spacing: 3
                boundsBehavior: Flickable.StopAtBounds
                model: flow.wifiList
                delegate: PickRow {
                    icon: modelData.security === "" ? "wifi" : "lock"
                    title: modelData.ssid
                    subtitle: modelData.security === "" ? flow.tx("open") : modelData.signal + "%"
                    sel: flow.wifiSsid === modelData.ssid
                    onClicked: flow.wifiSsid = modelData.ssid
                }
            }
            Body {
                visible: flow.wifiList.length === 0
                anchors.left: parent.left; anchors.leftMargin: 8
                anchors.top: wifiHead.bottom; anchors.topMargin: 14
                width: parent.width / 2 - 24
                font.pixelSize: 13; color: flow.soft
                text: flow.tx("No Wi-Fi networks found.")
            }
            Column {
                id: wifiForm
                anchors.bottom: parent.bottom
                anchors.left: parent.left
                width: parent.width / 2 - 12
                spacing: 6
                Field { width: parent.width; icon: "lock"; placeholderText: flow.tx("Wi-Fi password"); echoMode: TextInput.Password; text: flow.wifiPsk; onTextChanged: flow.wifiPsk = text; visible: flow.wifiSsid !== "" }
                Row {
                    spacing: 8
                    Chip { icon: "wifi"; label: flow.wifiBusy ? flow.tx("Connecting…") : flow.tx("Connect"); visible: flow.wifiSsid !== ""; dim: flow.wifiBusy; onClicked: flow.connectWifi() }
                    Chip { label: flow.tx("Rescan"); icon: "refresh-cw"; onClicked: flow.refreshNet() }
                }
                Body { width: parent.width; visible: flow.wifiError !== ""; text: flow.wifiError; color: flow.danger; font.pixelSize: 12 }
            }
            Column {
                visible: flow.kind !== "oem"
                x: parent.width / 2 + 16
                anchors.top: wifiHead.top
                width: parent.width / 2 - 16
                spacing: 8
                Text { text: flow.tx("Installation"); font.family: "Inter"; font.pixelSize: 11; font.weight: Font.SemiBold; font.capitalization: Font.AllUppercase; font.letterSpacing: 1.2; color: flow.soft }
                CheckRow { width: parent.width; label: flow.tx("Offline installation: use only what is on this medium"); checked: flow.offline; onToggled: flow.offline = value }
                CheckRow { width: parent.width; label: flow.tx("Keep my Wi-Fi/Ethernet settings on the new system"); checked: flow.persistNet; onToggled: flow.persistNet = value }
                Body { width: parent.width; font.pixelSize: 12; color: flow.soft
                       text: flow.tx("The system itself is always installed from this medium, no internet needed. Internet is only used for extra packages.") }
            }
        }

        // ── software: packages and advanced ─────────────────────────────
        SubPage {
            pid: "software"
            Flickable {
                id: swFlick
                anchors.fill: parent
                clip: true
                contentHeight: swCol.height + 8
                boundsBehavior: Flickable.StopAtBounds
                ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }
                Column {
                    id: swCol
                    width: swFlick.width - 12
                    spacing: 6
                    Text { text: flow.tx("Extra software"); font.family: "Inter"; font.pixelSize: 11; font.weight: Font.SemiBold; font.capitalization: Font.AllUppercase; font.letterSpacing: 1.2; color: flow.soft }
                    Repeater {
                        model: flow.probe ? flow.probe.package_groups : []
                        CheckRow {
                            width: swCol.width
                            label: modelData.label
                            checked: flow.pkgGroups.indexOf(modelData.id) >= 0
                            onToggled: flow.toggleGroup(modelData.id)
                        }
                    }
                    Field { width: Math.min(swCol.width, 520); icon: "package"; placeholderText: flow.tx("Other packages, separated by spaces"); text: flow.extraPkgs; onTextChanged: flow.extraPkgs = text }
                    Text { topPadding: 8; text: flow.tx("Advanced"); font.family: "Inter"; font.pixelSize: 11; font.weight: Font.SemiBold; font.capitalization: Font.AllUppercase; font.letterSpacing: 1.2; color: flow.soft }
                    CheckRow { width: swCol.width; label: flow.tx("Install CPU microcode updates"); checked: flow.advMicrocode; onToggled: flow.advMicrocode = value }
                    CheckRow { width: swCol.width; label: flow.tx("Enable the SSH server"); checked: flow.advSsh; onToggled: flow.advSsh = value }
                    CheckRow { width: swCol.width; label: flow.tx("Enable the firewall"); checked: flow.advFirewall; onToggled: flow.advFirewall = value }
                    Row {
                        spacing: 8
                        Field { width: 320; icon: "terminal"; placeholderText: flow.tx("Extra kernel parameters"); text: flow.kernelParams; onTextChanged: flow.kernelParams = text }
                        Field { width: 150; icon: "clock"; placeholderText: flow.tx("Boot menu seconds"); text: flow.grubTimeout; inputMethodHints: Qt.ImhDigitsOnly; onTextChanged: flow.grubTimeout = text.replace(/[^0-9]/g, "") }
                    }
                }
            }
        }

        // ── keyboard ────────────────────────────────────────────────────
        SubPage {
            pid: "keyboard"
            ListView {
                id: kbList
                anchors.top: parent.top; anchors.bottom: kbTest.top; anchors.bottomMargin: 10
                anchors.left: parent.left
                width: parent.width / 2 - 8
                clip: true; spacing: 3
                boundsBehavior: Flickable.StopAtBounds
                ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }
                model: flow.keyboards
                delegate: PickRow {
                    title: modelData.name
                    sel: flow.kbLayout === modelData.code
                    onClicked: flow.setKeyboard(modelData.code, "")
                }
                onVisibleChanged: if (visible) {
                    for (var i = 0; i < flow.keyboards.length; ++i)
                        if (flow.keyboards[i].code === flow.kbLayout) { positionViewAtIndex(i, ListView.Center); break }
                }
            }
            ListView {
                anchors.top: parent.top; anchors.bottom: kbTest.top; anchors.bottomMargin: 10
                anchors.right: parent.right
                width: parent.width / 2 - 8
                clip: true; spacing: 3
                boundsBehavior: Flickable.StopAtBounds
                ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }
                model: flow.variantsFor(flow.kbLayout)
                delegate: PickRow {
                    title: modelData.name
                    sel: flow.kbVariant === modelData.code
                    onClicked: flow.setKeyboard(flow.kbLayout, modelData.code)
                }
            }
            Field {
                id: kbTest
                anchors.bottom: parent.bottom
                width: parent.width
                icon: "keyboard"; placeholderText: flow.tx("Type here to test your keyboard")
            }
        }

        // ── timezone ────────────────────────────────────────────────────
        SubPage {
            pid: "timezone"
            Field {
                id: tzSearch
                anchors.top: parent.top
                width: parent.width
                icon: "globe"; placeholderText: flow.tx("Search, for example Europe or Algiers")
                onTextChanged: flow.filterTz(text)
            }
            ListView {
                anchors.top: tzSearch.bottom; anchors.topMargin: 10
                anchors.bottom: parent.bottom
                width: parent.width
                clip: true; spacing: 3
                boundsBehavior: Flickable.StopAtBounds
                ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }
                model: flow.tzFiltered
                delegate: PickRow {
                    title: modelData
                    sel: flow.timezone === modelData
                    onClicked: flow.timezone = modelData
                }
            }
        }

        // ── country / region (OEM) ──────────────────────────────────────
        SubPage {
            pid: "region"
            Field {
                id: crSearch
                anchors.top: parent.top
                width: parent.width
                icon: "globe"; placeholderText: flow.tx("Search countries and regions")
                onTextChanged: flow.filterCountries(text)
            }
            ListView {
                id: crList
                anchors.top: crSearch.bottom; anchors.topMargin: 10
                anchors.bottom: crErr.top; anchors.bottomMargin: 4
                width: parent.width
                clip: true; spacing: 3
                boundsBehavior: Flickable.StopAtBounds
                ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }
                model: flow.countryFiltered
                delegate: PickRow {
                    title: modelData.name
                    sel: flow.country === modelData.cc
                    onClicked: flow.pickCountry(modelData)
                }
                onVisibleChanged: if (visible) {
                    for (var i = 0; i < flow.countryFiltered.length; ++i)
                        if (flow.countryFiltered[i].cc === flow.country) { positionViewAtIndex(i, ListView.Center); break }
                }
            }
            Body { id: crErr; anchors.bottom: parent.bottom; width: parent.width; height: visible ? implicitHeight : 0
                   visible: flow.regionError !== ""; text: flow.regionError; color: flow.danger; font.pixelSize: 12 }
        }

        // ── appearance: text and icon size (OEM) ────────────────────────
        SubPage {
            pid: "appearance"
            Body {
                anchors.top: parent.top
                width: parent.width
                horizontalAlignment: Text.AlignHCenter
                font.pixelSize: 13; color: flow.soft
                text: flow.tx("Choose the size of text and icons. You can change it later in Settings.")
            }
            Row {
                anchors.centerIn: parent
                spacing: 20
                Repeater {
                    model: [ { id: "default", label: "Default", isz: 26, tsz: 16 },
                             { id: "medium",  label: "Medium",  isz: 34, tsz: 20 },
                             { id: "large",   label: "Large",   isz: 44, tsz: 25 } ]
                    OptionCard {
                        width: Math.min(200, (flow.width - 48 - 40) / 3); height: 190
                        icon: "type"; iconSize: modelData.isz
                        title: flow.tx(modelData.label); titleSize: modelData.tsz
                        sel: flow.scalePreset === modelData.id
                        onClicked: flow.setScale(modelData.id)
                    }
                }
            }
        }

        // ── quick start (OEM, phones/tablets, placeholder) ──────────────
        SubPage {
            pid: "quickstart"
            Row {
                anchors.centerIn: parent
                spacing: 20
                OptionCard {
                    width: Math.min(300, (flow.width - 48 - 20) / 2); height: 190
                    icon: "smartphone"
                    title: flow.tx("Set up using another device")
                    desc: flow.tx("Bring an Android, iOS or VamoraOS device nearby to transfer your settings.")
                    sel: false
                    onClicked: flow.quickNote = true
                }
                OptionCard {
                    width: Math.min(300, (flow.width - 48 - 20) / 2); height: 190
                    icon: "user"
                    title: flow.tx("Set up without another device")
                    desc: flow.tx("Configure this device manually.")
                    sel: true
                    onClicked: flow.quickNote = false
                }
            }
            Body {
                anchors.bottom: parent.bottom; anchors.bottomMargin: 8
                width: parent.width; horizontalAlignment: Text.AlignHCenter
                visible: flow.quickNote; font.pixelSize: 13; color: flow.soft
                text: flow.tx("Not available yet.")
            }
        }

        // ── cellular / eSIM (OEM, phones, placeholder) ──────────────────
        SubPage {
            pid: "cellular"
            Row {
                anchors.centerIn: parent
                spacing: 16
                OptionCard {
                    width: Math.min(220, (flow.width - 48 - 32) / 3); height: 190
                    icon: "signal"; title: flow.tx("Activate your SIM")
                    sel: flow.cellChoice === "sim"
                    onClicked: { flow.cellChoice = "sim"; flow.cellNote = true }
                }
                OptionCard {
                    width: Math.min(220, (flow.width - 48 - 32) / 3); height: 190
                    icon: "smartphone"; title: flow.tx("Set up an eSIM"); desc: flow.tx("Transfer or download an eSIM.")
                    sel: flow.cellChoice === "esim"
                    onClicked: { flow.cellChoice = "esim"; flow.cellNote = true }
                }
                OptionCard {
                    width: Math.min(220, (flow.width - 48 - 32) / 3); height: 190
                    icon: "wifi"; title: flow.tx("Skip for now"); desc: flow.tx("Use Wi-Fi only")
                    sel: flow.cellChoice === "skip"
                    onClicked: { flow.cellChoice = "skip"; flow.cellNote = false }
                }
            }
            Body {
                anchors.bottom: parent.bottom; anchors.bottomMargin: 8
                width: parent.width; horizontalAlignment: Text.AlignHCenter
                visible: flow.cellNote; font.pixelSize: 13; color: flow.soft
                text: flow.tx("Not available yet.")
            }
        }

        // ── data & privacy (OEM) ────────────────────────────────────────
        SubPage {
            pid: "privacy"
            Column {
                anchors.centerIn: parent
                width: Math.min(parent.width, 560)
                spacing: 16
                Icon { anchors.horizontalCenter: parent.horizontalCenter; name: "shield-check"; size: 40; color: flow.ink }
                Body {
                    width: parent.width; horizontalAlignment: Text.AlignHCenter
                    text: flow.tx("Your name, password and settings stay on this device. Setup does not create an online account. You can review privacy options later in Settings.")
                }
            }
        }

        // ── biometrics (OEM, only when the hardware exists) ─────────────
        SubPage {
            pid: "biometrics"
            Column {
                anchors.centerIn: parent
                width: Math.min(parent.width, 460)
                spacing: 16
                Icon { anchors.horizontalCenter: parent.horizontalCenter; name: flow.bioKind === "fingerprint" ? "fingerprint" : "scan-face"; size: 40; color: flow.ink }
                CheckRow {
                    width: parent.width
                    label: flow.bioKind === "fingerprint" ? flow.tx("Use fingerprint unlock") : flow.tx("Use face unlock")
                    checked: flow.bioOptIn; onToggled: flow.bioOptIn = value
                }
                Body {
                    width: parent.width; font.pixelSize: 13; color: flow.soft
                    text: flow.bioKind === "fingerprint" ? flow.tx("Add your fingerprint later in Settings.") : flow.tx("Look at the camera when setup finishes. It takes a few seconds.")
                }
            }
        }

        // ── updates (OEM) ───────────────────────────────────────────────
        SubPage {
            pid: "updates"
            Column {
                anchors.centerIn: parent
                width: Math.min(parent.width, 460)
                spacing: 16
                Icon { anchors.horizontalCenter: parent.horizontalCenter; name: "refresh-cw"; size: 40; color: flow.ink }
                CheckRow { width: parent.width; label: flow.tx("Install OS updates automatically overnight"); checked: flow.autoUpdates; onToggled: flow.autoUpdates = value }
            }
        }

        // ── Vano / VamoraAI (OEM) ───────────────────────────────────────
        SubPage {
            pid: "ai"
            Column {
                anchors.centerIn: parent
                width: Math.min(parent.width, 460)
                spacing: 12
                Icon { anchors.horizontalCenter: parent.horizontalCenter; name: "sparkles"; size: 40; color: flow.ink }
                CheckRow { width: parent.width; label: flow.tx("Enable Vano"); checked: flow.vanoOn; onToggled: flow.vanoOn = value }
                CheckRow { width: parent.width; label: flow.tx("Enable the VamoraAI key (Copilot key)"); checked: flow.aiKeyOn; onToggled: flow.aiKeyOn = value }
                Body { width: parent.width; font.pixelSize: 13; color: flow.soft; text: flow.tx("Your assistant. You can turn it off any time in Settings.") }
            }
        }

        // ── screen time (OEM) ───────────────────────────────────────────
        SubPage {
            pid: "screentime"
            Row {
                anchors.centerIn: parent
                spacing: 20
                OptionCard {
                    width: Math.min(300, (flow.width - 48 - 20) / 2); height: 190
                    icon: "hourglass"; title: flow.tx("Set up Screen Time now"); desc: flow.tx("Choose downtime and app limits in Settings.")
                    sel: flow.screenTimeOn
                    onClicked: flow.screenTimeOn = true
                }
                OptionCard {
                    width: Math.min(300, (flow.width - 48 - 20) / 2); height: 190
                    icon: "clock"; title: flow.tx("Set up later in Settings")
                    sel: !flow.screenTimeOn
                    onClicked: flow.screenTimeOn = false
                }
            }
        }

        // ── light or dark (OEM, previews live) ──────────────────────────
        SubPage {
            pid: "theme"
            Row {
                anchors.centerIn: parent
                spacing: 20
                OptionCard {
                    width: Math.min(260, (flow.width - 48 - 20) / 2); height: 170
                    icon: "sun"; iconSize: 36; title: flow.tx("Light")
                    sel: flow.themeChoice === "light"
                    onClicked: flow.setTheme("light")
                }
                OptionCard {
                    width: Math.min(260, (flow.width - 48 - 20) / 2); height: 170
                    icon: "moon"; iconSize: 36; title: flow.tx("Dark")
                    sel: flow.themeChoice === "dark"
                    onClicked: flow.setTheme("dark")
                }
            }
        }

        // ── account ─────────────────────────────────────────────────────
        SubPage {
            pid: "account"
            Column {
                anchors.top: parent.top
                width: Math.min(parent.width, 520)
                anchors.horizontalCenter: parent.horizontalCenter
                spacing: 8
                Field {
                    width: parent.width; icon: "user"; placeholderText: flow.tx("Full name"); text: flow.fullName
                    onTextEdited: {
                        flow.fullName = text
                        if (!flow.userEdited) flow.username = text.toLowerCase().replace(/[^a-z0-9_-]/g, "").replace(/^[0-9-]+/, "").substring(0, 32)
                    }
                }
                Field {
                    width: parent.width; icon: "user"; placeholderText: flow.tx("Username"); text: flow.username
                    onTextEdited: { flow.userEdited = true; flow.username = text }
                }
                Field { width: parent.width; icon: "lock"; placeholderText: flow.tx("Password"); echoMode: TextInput.Password; onTextChanged: flow.password = text }
                Field { width: parent.width; icon: "lock"; placeholderText: flow.tx("Repeat password"); echoMode: TextInput.Password; onTextChanged: flow.password2 = text }
                Field { width: parent.width; icon: "laptop"; placeholderText: flow.tx("Computer name"); text: flow.hostname; onTextChanged: flow.hostname = text }
                CheckRow { width: parent.width; label: flow.tx("Log in automatically"); checked: flow.autologin; onToggled: flow.autologin = value }
                Body { width: parent.width; visible: flow.accountError !== ""; text: flow.accountError; color: flow.danger; font.pixelSize: 13 }
            }
        }

        // ── review ──────────────────────────────────────────────────────
        SubPage {
            pid: "summary"
            Column {
                anchors.top: parent.top
                width: Math.min(parent.width, 600)
                anchors.horizontalCenter: parent.horizontalCenter
                spacing: 14
                Body { width: parent.width; text: flow.planResult ? flow.planResult.plan.summary.join("\n") : "" }
                Body {
                    width: parent.width; color: flow.soft; font.pixelSize: 13
                    text: (flow.installType === "oem" ? flow.tx("OEM installation: the account is created on first boot.") : (flow.fx("User: {0}", flow.username) + "\n" + flow.fx("Timezone: {0}", flow.timezone) + "\n" + flow.fx("Keyboard: {0}", flow.kbLayout + (flow.kbVariant ? " (" + flow.kbVariant + ")" : ""))))
                          + "\n" + flow.fx("Language: {0}", flow.locale)
                }
                CheckRow {
                    width: parent.width
                    visible: flow.planResult !== null && flow.planResult.erases_disk
                    label: flow.planResult ? flow.planResult.erase_text : ""
                    checked: flow.eraseConfirmed; onToggled: flow.eraseConfirmed = value
                }
                Body {
                    width: parent.width
                    visible: flow.planResult !== null && flow.planResult.warnings.length > 0
                    color: flow.soft; font.pixelSize: 13
                    text: flow.planResult ? flow.planResult.warnings.join("\n") : ""
                }
                Body { width: parent.width; visible: flow.fwdBlocked && flow.planResult !== null && flow.planResult.erases_disk && !flow.eraseConfirmed
                       text: flow.tx("Tick the box, then press → to install."); color: flow.soft; font.pixelSize: 13 }
            }
        }

        // ── progress ────────────────────────────────────────────────────
        SubPage {
            pid: "progress"
            Body {
                id: stepLabel
                anchors.top: parent.top
                width: parent.width
                horizontalAlignment: Text.AlignHCenter
                font.pixelSize: 16; font.weight: Font.Medium
                text: flow.installError !== "" ? flow.tx("Something went wrong") : (flow.stepName !== "" ? flow.tx(flow.stepName) : flow.tx("Starting…"))
                color: flow.installError !== "" ? flow.danger : flow.accent
            }
            Rectangle {
                id: bar
                anchors.top: stepLabel.bottom; anchors.topMargin: 14
                anchors.horizontalCenter: parent.horizontalCenter
                width: Math.min(parent.width, 560); height: 10; radius: 5
                color: flow.hair
                Rectangle {
                    width: parent.width * Math.max(0, Math.min(100, flow.percent)) / 100
                    height: parent.height; radius: 5
                    color: flow.installError !== "" ? flow.danger : flow.accent
                    Behavior on width { NumberAnimation { duration: 200 } }
                }
            }
            Text {
                anchors.top: bar.bottom; anchors.topMargin: 8
                anchors.horizontalCenter: parent.horizontalCenter
                text: Math.round(flow.percent) + "%"
                font.family: "Inter"; font.pixelSize: 13; color: flow.soft
            }
            Flickable {
                id: logView
                anchors.top: bar.bottom; anchors.topMargin: 40
                anchors.bottom: parent.bottom
                anchors.horizontalCenter: parent.horizontalCenter
                width: Math.min(parent.width, 700)
                clip: true
                contentHeight: logTextItem.implicitHeight
                interactive: false
                Text {
                    id: logTextItem
                    width: parent.width
                    text: flow.logText
                    font.family: "monospace"; font.pixelSize: 11
                    color: flow.soft
                    wrapMode: Text.WrapAnywhere
                    onTextChanged: logView.contentY = Math.max(0, logView.contentHeight - logView.height)
                }
            }
            Body {
                anchors.bottom: parent.bottom
                width: parent.width
                horizontalAlignment: Text.AlignHCenter
                visible: flow.installError !== ""
                text: flow.installError + (flow.failureHint !== "" ? "\n" + flow.failureHint : "") + "\n" + flow.tx("Press ← to go back.")
                color: flow.danger; font.pixelSize: 12
            }
        }

        // ── done ────────────────────────────────────────────────────────
        SubPage {
            pid: "done"
            Column {
                anchors.centerIn: parent
                spacing: 14
                Item {
                    anchors.horizontalCenter: parent.horizontalCenter
                    width: 60; height: 60
                    Image { id: doneIcon; anchors.fill: parent; source: "assets/icons/check.svg"; sourceSize: Qt.size(60, 60); visible: false }
                    ColorOverlay { anchors.fill: doneIcon; source: doneIcon; color: flow.accent }
                }
                Text {
                    anchors.horizontalCenter: parent.horizontalCenter
                    text: flow.kind === "oem" ? flow.tx("All set") : flow.tx("Installation complete")
                    font.family: "Inter"; font.pixelSize: 34; font.weight: Font.Bold; color: flow.ink
                }
                Text {
                    anchors.horizontalCenter: parent.horizontalCenter
                    text: flow.kind === "oem" ? flow.tx("The computer is restarting…") : flow.tx("The installed system was verified. Remove the installation medium, then press → to restart.")
                    font.family: "Inter"; font.pixelSize: 16; color: flow.soft
                }
                Text {
                    visible: flow.warnings.length > 0
                    anchors.horizontalCenter: parent.horizontalCenter
                    width: Math.min(flow.width - 120, 640)
                    horizontalAlignment: Text.AlignHCenter
                    wrapMode: Text.WordWrap
                    text: flow.tx("Notes:") + "\n" + flow.warnings.join("\n")
                    font.family: "Inter"; font.pixelSize: 12; color: flow.soft
                }
            }
        }
    }

    // ── GParted-style partition editor ──────────────────────────────────
    component NumField: Field {
        id: nf
        property int value: 0
        signal commit(int v)
        width: 120; height: 38
        horizontalAlignment: TextInput.AlignRight
        inputMethodHints: Qt.ImhDigitsOnly
        validator: IntValidator { bottom: 0; top: 99999999 }
        property bool typing: false
        onValueChanged: if (!typing) text = String(value)
        Component.onCompleted: text = String(value)
        onTextEdited: typing = true
        onEditingFinished: { typing = false; commit(parseInt(text) || 0); text = String(value) }
    }

    // Partitions are shades of the accent colour; the filesystem decides the shade (the table names it too)
    function fsShade(id) {
        var i = 0
        for (var k = 0; k < PM.FS.length; ++k) if (PM.FS[k].id === PM.fsId(id)) i = k
        var a = Qt.color(accent), unf = PM.fsId(id) === ""
        var l = 0.36 + 0.34 * (i / (PM.FS.length - 1))
        return Qt.hsla(a.hslHue < 0 ? 0 : a.hslHue, unf ? 0.08 : Math.max(0.35, a.hslSaturation), unf ? 0.5 : l, 1)
    }
    function onColor(c) { var q = Qt.color(c); return (0.299 * q.r + 0.587 * q.g + 0.114 * q.b) > 0.62 ? "#18181b" : "#ffffff" }
    function edSelect(key, x, y, right) {
        edSelKey = key
        edMsg = ""
        if (right) pe.openMenu(x, y)
    }

    component PBlock: Rectangle {
        id: pb
        property var it: null
        readonly property bool isFree: it && !it.part
        readonly property string fsid: it && it.part ? (it.part.kind === "extended" ? "" : it.part.fs) : ""
        readonly property color base: isFree ? flow.hair : (it.part.kind === "extended" ? "transparent" : flow.fsShade(fsid))
        readonly property bool sel: it && flow.edSelKey === flow.edKeyOf(it)
        property bool kid: false
        radius: kid ? 6 : 9
        color: isFree ? (flow.dark ? Qt.rgba(1, 1, 1, 0.05) : Qt.rgba(0, 0, 0, 0.04)) : base
        border.width: sel ? 2 : (isFree ? 1 : 0)
        border.color: sel ? flow.ink : flow.hair
        clip: true
        Canvas {
            anchors.fill: parent; anchors.margins: 1
            visible: pb.isFree
            onWidthChanged: requestPaint()
            onHeightChanged: requestPaint()
            onPaint: {
                var c = getContext("2d"); c.clearRect(0, 0, width, height)
                c.strokeStyle = flow.dark ? "rgba(255,255,255,0.10)" : "rgba(0,0,0,0.10)"; c.lineWidth = 1
                for (var x = -height; x < width; x += 9) { c.beginPath(); c.moveTo(x, height); c.lineTo(x + height, 0); c.stroke() }
            }
        }
        Column {
            anchors.centerIn: parent; width: parent.width - 8
            visible: parent.width > 46 && !(it && it.part && it.part.kind === "extended")
            Text { width: parent.width; horizontalAlignment: Text.AlignHCenter; elide: Text.ElideRight
                   text: pb.isFree ? "unallocated" : it.part.name
                   font.family: "Inter"; font.pixelSize: 12; font.weight: Font.Medium
                   color: pb.isFree ? flow.ink : flow.onColor(pb.base) }
            Text { width: parent.width; horizontalAlignment: Text.AlignHCenter; elide: Text.ElideRight
                   text: PM.sizeText(it ? it.size : 0)
                   font.family: "Inter"; font.pixelSize: 11; opacity: 0.85
                   color: pb.isFree ? flow.soft : flow.onColor(pb.base) }
        }
        MouseArea {
            anchors.fill: parent; acceptedButtons: Qt.LeftButton | Qt.RightButton; cursorShape: Qt.PointingHandCursor
            visible: !(it && it.part && it.part.kind === "extended")
            onClicked: function (m) { var p = mapToItem(pe, m.x, m.y); flow.edSelect(flow.edKeyOf(pb.it), p.x, p.y, m.button === Qt.RightButton) }
            onDoubleClicked: flow.edRun(pb.isFree ? "new" : "resize")
        }
    }

    function edFreeSel() { var s = edSelItem(); return s && s.free ? s.free : null }
    function edPartSel() { var s = edSelItem(); return s && s.part ? s.part : null }
    function edRun(id) {
        var s = edSelItem(), x = edCur()
        if (!s || !x) return
        edMsg = ""
        if (id === "new" && s.free) pe.openNew(s.free, false)
        else if (id === "paste" && s.free && edClip) pe.openNew(s.free, true)
        else if (id === "delete" && s.part) edMsg = edPush({ t: "delete", ref: s.part.ref })
        else if (id === "resize" && s.part) pe.openResize(s.part)
        else if (id === "copy" && s.part) edClip = { path: s.part.path, name: s.part.name, size: s.part.size, fs: s.part.fs, used: s.part.used, label: s.part.label }
        else if (id === "format" && s.part) pe.openFormat(s.part)
        else if (id === "label" && s.part) pe.openLabel(s.part)
        else if (id === "flags" && s.part) pe.dKind = "flags"
        else if (id === "check" && s.part) edMsg = edPush({ t: "check", ref: s.part.ref })
        else if (id === "use" && s.part) pe.openUse(s.part)
        else if (id === "info" && s.part) pe.dKind = "info"
        else if (id === "table") { pe.dTable = x.disk.table === "gpt" ? "msdos" : "gpt"; pe.dKind = "table"; pe.dErr = "" }
        else if (id === "undo") edUndo()
        else if (id === "clear") edClear()
        pe.menuOn = false
    }
    readonly property var edAct: { edLayouts; edSelKey; edClip; return edActions() }

    Item {
        id: pe
        parent: flow.Window.window ? flow.Window.window.contentItem : flow
        anchors.fill: parent
        z: 1000
        visible: flow.edOpen && flow.pageId === "options" && flow.method === "manual"

        // dialog + menu state
        property string dKind: ""
        property string dRef: ""
        property real dLo: 0
        property real dHi: 0
        property int dPre: 0
        property int dSize: 1
        property int dPost: 0
        property int dMin: 1
        property int dMax: 1
        property bool dMove: true
        property string dPKind: "primary"
        property var dKinds: ["primary"]
        property string dFs: "ext4"
        property string dLabel: ""
        property string dMp: ""
        property bool dEnc: false
        property string dTable: "gpt"
        property string dErr: ""
        property bool menuOn: false
        property real menuX: 0
        property real menuY: 0
        readonly property real regionMiB: Math.round((dHi - dLo) / flow.mibB)

        function mib(b) { return Math.round(b / flow.mibB) }
        function clamp(v, lo, hi) { return Math.max(lo, Math.min(hi, v)) }
        function mpFs(mp, fs) { return mp === "swap" ? "swap" : mp === "/boot/efi" ? "vfat" : mp === "bios_grub" ? "" : fs }
        function openNew(free, paste) {
            var x = flow.edCur(), R = mib(free.size - (free.lo - free.start))
            dKind = paste ? "paste" : "new"; dRef = ""
            dLo = free.lo; dHi = free.start + free.size
            dMove = true; dMin = 1; dMax = R; dPre = 0; dSize = R; dPost = 0
            dKinds = free.ctx === "logical" ? ["logical"] : (x.L.table === "msdos" && !PM.extended(x.L) ? ["primary", "extended"] : ["primary"])
            dPKind = dKinds[0]; dFs = "ext4"; dLabel = ""; dMp = ""; dEnc = false; dErr = ""
            if (paste) {
                var c = flow.edClip
                dFs = c.fs; dLabel = c.label || ""
                dMin = Math.max(1, Math.ceil(c.size / flow.mibB))
                dSize = Math.min(R, Math.max(dMin, mib(c.size))); dPost = R - dSize
            } else if (free.ctx === "top" && x.L.table === "gpt" && R > 4096) {
                dSize = R
            }
        }
        function openResize(p) {
            var x = flow.edCur(), r = PM.room(x.L, p, x.disk.size)
            dKind = "resize"; dRef = p.ref; dLo = r.lo; dHi = r.hi
            var R = mib(r.hi - r.lo)
            dPre = mib(p.start - r.lo); dSize = mib(p.size); dPost = R - dPre - dSize
            dMove = p.kind === "primary" || (!p.orig && p.kind !== "extended")
            dMin = 1; dMax = R
            if (p.kind === "extended") dMin = Math.ceil((r.minEnd - p.start) / flow.mibB)
            else if (p.orig) {
                if (!PM.canShrink(p.o.fs)) dMin = mib(p.o.size)
                else if (PM.needsMin(p.o.fs)) { var fl = PM.shrinkFloor(p); dMin = fl == null ? mib(p.o.size) : Math.ceil(fl / flow.mibB) }
                if (!PM.canGrow(p.o.fs)) dMax = mib(p.o.size)
            }
            dPKind = p.kind; dErr = ""
        }
        function openFormat(p) { dKind = "format"; dRef = p.ref; dFs = p.fs === "" ? "ext4" : p.fs; dLabel = ""; dErr = "" }
        function openLabel(p) { dKind = "label"; dRef = p.ref; dLabel = p.label; dErr = "" }
        function openUse(p) { dKind = "use"; dRef = p.ref; dMp = p.mp; dEnc = p.enc; dErr = "" }
        function openMenu(x, y) { menuX = x; menuY = y; menuOn = true }
        function setPre(v) { if (!dMove) return; dPre = clamp(v, 0, regionMiB - dSize); dPost = regionMiB - dPre - dSize }
        function setSize(v) { dSize = clamp(v, dMin, Math.min(dMax, regionMiB - dPre)); dPost = regionMiB - dPre - dSize }
        function setPost(v) { setSize(regionMiB - dPre - clamp(v, 0, regionMiB)) }
        function setLeft(v) {   // drag the left edge: start moves, end stays
            if (!dMove) return
            var e = dPre + dSize
            var np = clamp(v, Math.max(0, e - dMax), e - dMin)
            dPre = np; dSize = e - np; dPost = regionMiB - e
        }
        function close() { dKind = ""; dErr = "" }
        function ok() {
            var err = ""
            var st = dLo + dPre * flow.mibB, sz = dSize * flow.mibB
            if (dKind === "new") {
                err = flow.edPush({ t: "create", kind: dPKind, start: st, size: sz, fs: dPKind === "extended" ? null : mpFs(dMp, dFs), label: dLabel, mp: dMp, enc: dEnc })
            } else if (dKind === "paste") {
                err = flow.edPush({ t: "paste", src: flow.edClip.path, kind: dKinds[0], start: st, size: sz })
            } else if (dKind === "resize") {
                var p = PM.byRef(flow.edCur().L, dRef)
                if (p && (st !== p.start || sz !== p.size)) err = flow.edPush({ t: "resize", ref: dRef, start: st, size: sz })
            } else if (dKind === "format") err = flow.edPush({ t: "format", ref: dRef, fs: dFs, label: dLabel })
            else if (dKind === "label") err = flow.edPush({ t: "label", ref: dRef, label: dLabel })
            else if (dKind === "use") err = flow.edPush({ t: "use", ref: dRef, mp: dMp, enc: dEnc })
            else if (dKind === "table") err = flow.edPush({ t: "table", table: dTable })
            if (err !== "") { dErr = err; return }
            close()
        }

        Rectangle { anchors.fill: parent; color: Qt.rgba(0, 0, 0, flow.dark ? 0.55 : 0.34); MouseArea { anchors.fill: parent } }

        Rectangle {
            id: win
            width: Math.min(pe.width - 24, 1240); height: Math.min(pe.height - 24, 820)
            anchors.centerIn: parent
            radius: 24
            color: flow.dark ? Qt.rgba(0.10, 0.10, 0.115, 0.98) : Qt.rgba(0.985, 0.985, 0.99, 0.98)
            border.color: flow.hair; border.width: 1
            onWidthChanged: flow.edBarW = Math.max(300, width - 56)
            Component.onCompleted: flow.edBarW = Math.max(300, width - 56)

            // header: title + devices
            Item {
                id: hdr
                x: 24; y: 16; width: parent.width - 48; height: 40
                Icon { id: hIc; name: "hard-drive"; size: 20; color: flow.ink; anchors.verticalCenter: parent.verticalCenter }
                Text { id: hT; x: 30; anchors.verticalCenter: parent.verticalCenter; text: "Partition editor"; font.family: "Inter"; font.pixelSize: 17; font.weight: Font.SemiBold; color: flow.ink }
                Row {
                    anchors.left: hT.right; anchors.leftMargin: 20; anchors.verticalCenter: parent.verticalCenter; spacing: 6
                    Repeater {
                        model: flow.usableDisks()
                        Chip { icon: "hard-drive"; label: modelData.path.replace("/dev/", "") + "  " + flow.gibText(modelData.size); on: flow.diskPath === modelData.path; onClicked: flow.diskPath = modelData.path }
                    }
                }
                Text {
                    anchors.right: parent.right; anchors.verticalCenter: parent.verticalCenter
                    readonly property var x0: flow.edCur()
                    text: x0 ? (x0.L.table ? (x0.L.table === "gpt" ? "GPT" : "MBR") : "no partition table") + (x0.disk.model ? "  ·  " + x0.disk.model : "") : ""
                    font.family: "Inter"; font.pixelSize: 12; color: flow.soft
                }
            }

            // toolbar
            Flow {
                id: tbar
                x: 24; y: hdr.y + hdr.height + 8; width: parent.width - 48; spacing: 6
                Chip { icon: "plus"; label: "New"; dim: !flow.edAct.new; onClicked: flow.edRun("new") }
                Chip { icon: "trash-2"; label: "Delete"; dim: !flow.edAct.del; onClicked: flow.edRun("delete") }
                Chip { icon: "arrow-left-right"; label: "Resize/Move"; dim: !flow.edAct.resize; onClicked: flow.edRun("resize") }
                Chip { icon: "copy"; label: "Copy"; dim: !flow.edAct.copy; onClicked: flow.edRun("copy") }
                Chip { icon: "clipboard-paste"; label: "Paste"; dim: !flow.edAct.paste; onClicked: flow.edRun("paste") }
                Chip { icon: "eraser"; label: "Format to"; dim: !flow.edAct.format; onClicked: flow.edRun("format") }
                Chip { icon: "tag"; label: "Label"; dim: !flow.edAct.label; onClicked: flow.edRun("label") }
                Chip { icon: "flag"; label: "Flags"; dim: !flow.edAct.flags; onClicked: flow.edRun("flags") }
                Chip { icon: "circle-check"; label: "Check"; dim: !flow.edAct.check; onClicked: flow.edRun("check") }
                Chip { icon: "layers"; label: "Use as"; dim: !flow.edAct.use; onClicked: flow.edRun("use") }
                Chip { icon: "table-2"; label: "New table"; onClicked: flow.edRun("table") }
                Chip { icon: "undo-2"; label: "Undo"; dim: flow.edOpCount() === 0; onClicked: flow.edRun("undo") }
                Chip { icon: "rotate-ccw"; label: "Clear all"; dim: flow.edOpCount() === 0; onClicked: flow.edRun("clear") }
            }

            // graphical disk bar
            Rectangle {
                id: dbar
                x: 24; y: tbar.y + tbar.height + 12; width: parent.width - 48; height: 84; radius: 14
                color: flow.tile; border.color: flow.hair; border.width: 1
                Item {
                    x: 2; y: 4; width: parent.width - 4; height: parent.height - 8
                    Repeater {
                        model: flow.edBarList
                        Item {
                            readonly property var it: modelData
                            x: it.x; width: it.w; height: parent.height
                            PBlock { anchors.fill: parent; it: modelData; visible: !(modelData.part && modelData.part.kind === "extended") }
                            Rectangle {
                                anchors.fill: parent; radius: 10; visible: modelData.part && modelData.part.kind === "extended"
                                color: "transparent"; border.width: flow.edSelKey === flow.edKeyOf(modelData) ? 2 : 1
                                border.color: flow.edSelKey === flow.edKeyOf(modelData) ? flow.ink : flow.soft
                                MouseArea { anchors.fill: parent; acceptedButtons: Qt.LeftButton | Qt.RightButton
                                            onClicked: function (m) { var p = mapToItem(pe, m.x, m.y); flow.edSelect(flow.edKeyOf(modelData), p.x, p.y, m.button === Qt.RightButton) } }
                                Text { x: 8; y: 2; text: "extended"; font.family: "Inter"; font.pixelSize: 10; color: flow.soft }
                                Item {
                                    x: 6; y: 16; width: parent.width - 12; height: parent.height - 22
                                    Repeater {
                                        model: modelData.kids
                                        PBlock { kid: true; it: modelData; x: modelData.x; width: modelData.w; height: parent.height }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // partition table
            Item {
                id: tbl
                x: 24; y: dbar.y + dbar.height + 12; width: parent.width - 48
                height: pend.y - y - 8
                readonly property var cw: [0.19, 0.12, 0.12, 0.15, 0.10, 0.10, 0.10, 0.12]
                readonly property var heads: ["Partition", "File System", "Mount Point", "Label", "Size", "Used", "Unused", "Flags"]
                Row {
                    id: th; height: 26; x: 10
                    Repeater {
                        model: tbl.heads
                        Text { width: (tbl.width - 20) * tbl.cw[index]; height: th.height; verticalAlignment: Text.AlignVCenter
                               text: modelData; font.family: "Inter"; font.pixelSize: 11; font.weight: Font.SemiBold; font.capitalization: Font.AllUppercase; font.letterSpacing: 0.5; color: flow.soft; elide: Text.ElideRight }
                    }
                }
                Rectangle { y: th.height; width: parent.width; height: 1; color: flow.hair }
                ListView {
                    id: rowsV
                    y: th.height + 3; width: parent.width; height: parent.height - y
                    clip: true; spacing: 2; boundsBehavior: Flickable.StopAtBounds
                    model: flow.edRowList
                    delegate: Rectangle {
                        id: row
                        readonly property var it: modelData
                        readonly property var p: it.part
                        readonly property bool sel: flow.edSelKey === flow.edKeyOf(it)
                        width: rowsV.width; height: 32; radius: 9
                        color: sel ? flow.pickBg : (rma.containsMouse ? flow.hoverBg : "transparent")
                        MouseArea {
                            id: rma; anchors.fill: parent; hoverEnabled: true; acceptedButtons: Qt.LeftButton | Qt.RightButton
                            onClicked: function (m) { var q = mapToItem(pe, m.x, m.y); flow.edSelect(flow.edKeyOf(row.it), q.x, q.y, m.button === Qt.RightButton) }
                            onDoubleClicked: flow.edRun(row.p ? "resize" : "new")
                        }
                        Row {
                            x: 10; height: parent.height
                            Item {
                                width: (tbl.width - 20) * tbl.cw[0]; height: parent.height
                                Row {
                                    x: row.it.depth * 18; height: parent.height; spacing: 6
                                    Text { anchors.verticalCenter: parent.verticalCenter; font.family: "Inter"; font.pixelSize: 13; color: row.p ? flow.ink : flow.soft
                                           font.italic: !row.p; text: row.p ? row.p.name : "unallocated" }
                                    Text { anchors.verticalCenter: parent.verticalCenter; visible: row.p && row.p.os && row.p.os.name; font.family: "Inter"; font.pixelSize: 11; color: flow.soft
                                           text: row.p && row.p.os ? row.p.os.name : ""; elide: Text.ElideRight; width: Math.max(0, Math.min(implicitWidth, (tbl.width - 20) * tbl.cw[0] - 100)) }
                                }
                            }
                            Item {
                                width: (tbl.width - 20) * tbl.cw[1]; height: parent.height
                                Row {
                                    spacing: 6; anchors.verticalCenter: parent.verticalCenter
                                    Rectangle { visible: !!row.p && row.p.kind !== "extended"; width: 10; height: 10; radius: 3; anchors.verticalCenter: parent.verticalCenter; color: row.p ? flow.fsShade(row.p.fs) : "transparent" }
                                    Text { anchors.verticalCenter: parent.verticalCenter; font.family: "Inter"; font.pixelSize: 13; color: row.p ? flow.ink : flow.soft; font.italic: !row.p
                                           text: !row.p ? "unallocated" : row.p.kind === "extended" ? "extended" : PM.fsName(row.p.fs) }
                                }
                            }
                            Text { width: (tbl.width - 20) * tbl.cw[2]; height: parent.height; verticalAlignment: Text.AlignVCenter; font.family: "Inter"; font.pixelSize: 13; color: flow.ink; elide: Text.ElideRight
                                   text: row.p && row.p.mp !== "" ? (row.p.mp === "/boot/efi" ? "EFI" : row.p.mp === "bios_grub" ? "BIOS boot" : row.p.mp) + (row.p.enc ? " 🔒" : "") : "" }
                            Text { width: (tbl.width - 20) * tbl.cw[3]; height: parent.height; verticalAlignment: Text.AlignVCenter; font.family: "Inter"; font.pixelSize: 13; color: flow.ink; elide: Text.ElideRight
                                   text: row.p ? row.p.label : "" }
                            Text { width: (tbl.width - 20) * tbl.cw[4]; height: parent.height; verticalAlignment: Text.AlignVCenter; font.family: "Inter"; font.pixelSize: 13; color: flow.ink
                                   text: PM.sizeText(row.it.free ? row.it.free.size : row.p.size) }
                            Text { width: (tbl.width - 20) * tbl.cw[5]; height: parent.height; verticalAlignment: Text.AlignVCenter; font.family: "Inter"; font.pixelSize: 13; color: flow.soft
                                   text: row.p && row.p.used != null && !row.p.fmt ? PM.sizeText(row.p.used) : (row.p ? "—" : "") }
                            Text { width: (tbl.width - 20) * tbl.cw[6]; height: parent.height; verticalAlignment: Text.AlignVCenter; font.family: "Inter"; font.pixelSize: 13; color: flow.soft
                                   text: row.p && row.p.used != null && !row.p.fmt ? PM.sizeText(Math.max(0, row.p.size - row.p.used)) : (row.p ? "—" : "") }
                            Text { width: (tbl.width - 20) * tbl.cw[7]; height: parent.height; verticalAlignment: Text.AlignVCenter; font.family: "Inter"; font.pixelSize: 12; color: flow.soft; elide: Text.ElideRight
                                   text: row.p ? row.p.flags.join(", ") : "" }
                        }
                    }
                }
            }

            // pending operations
            Item {
                id: pend
                x: 24; width: parent.width - 48; height: 104
                anchors.bottom: foot.top; anchors.bottomMargin: 8
                Rectangle { anchors.fill: parent; radius: 12; color: flow.tile; border.color: flow.hair; border.width: 1 }
                Text { x: 12; y: 6; text: "Pending operations (" + flow.edOpCount() + ")"; font.family: "Inter"; font.pixelSize: 11; font.weight: Font.SemiBold; font.capitalization: Font.AllUppercase; font.letterSpacing: 1; color: flow.soft }
                Text { visible: flow.edOpCount() === 0; x: 12; y: 30; text: "Nothing yet. Operations are queued here and written when the installation starts."; font.family: "Inter"; font.pixelSize: 12; color: flow.soft }
                ListView {
                    x: 8; y: 26; width: parent.width - 16; height: parent.height - 32; clip: true
                    model: flow.edPending()
                    delegate: Item {
                        id: prow
                        readonly property bool lastRow: index === ListView.view.count - 1
                        width: ListView.view.width; height: 22
                        Text { x: 4; anchors.verticalCenter: parent.verticalCenter; text: (index + 1) + ".  " + modelData; font.family: "Inter"; font.pixelSize: 12; color: flow.ink
                               width: parent.width - 30; elide: Text.ElideRight }
                        Icon { visible: prow.lastRow; name: "undo-2"; size: 14; color: flow.soft; anchors.right: parent.right; anchors.rightMargin: 4; anchors.verticalCenter: parent.verticalCenter
                               MouseArea { anchors.fill: parent; anchors.margins: -4; cursorShape: Qt.PointingHandCursor; onClicked: flow.edUndo() } }
                    }
                }
            }

            // footer: hints + done
            Item {
                id: foot
                x: 24; width: parent.width - 48; height: 56
                anchors.bottom: parent.bottom; anchors.bottomMargin: 12
                Column {
                    anchors.left: parent.left; anchors.right: doneChip.left; anchors.rightMargin: 14; anchors.verticalCenter: parent.verticalCenter
                    spacing: 1
                    Text { width: parent.width; visible: flow.edMsg !== ""; text: flow.edMsg; font.family: "Inter"; font.pixelSize: 12; color: flow.danger; elide: Text.ElideRight }
                    Repeater {
                        model: flow.edIssues().slice(0, flow.edMsg !== "" ? 1 : 2)
                        Text { width: parent.width; text: "•  " + modelData; font.family: "Inter"; font.pixelSize: 12; color: flow.soft; elide: Text.ElideRight }
                    }
                }
                Chip { id: doneChip; anchors.right: parent.right; anchors.verticalCenter: parent.verticalCenter; icon: "check"; label: "Done"; on: true; onClicked: flow.edOpen = false }
            }

            // context menu
            Item {
                anchors.fill: parent; visible: pe.menuOn; z: 5
                MouseArea { anchors.fill: parent; acceptedButtons: Qt.LeftButton | Qt.RightButton; onPressed: pe.menuOn = false }
                Rectangle {
                    x: Math.min(pe.menuX - win.x, win.width - width - 8); y: Math.min(pe.menuY - win.y, win.height - height - 8)
                    width: 210; height: mcol.height + 12; radius: 14
                    color: flow.dark ? Qt.rgba(0.14, 0.14, 0.16, 0.99) : Qt.rgba(1, 1, 1, 0.99); border.color: flow.hair; border.width: 1
                    Column {
                        id: mcol; x: 6; y: 6; width: parent.width - 12; spacing: 1
                        Repeater {
                            model: [["new", "New", "plus"], ["delete", "Delete", "trash-2"], ["resize", "Resize/Move", "arrow-left-right"], ["copy", "Copy", "copy"], ["paste", "Paste", "clipboard-paste"],
                                    ["format", "Format to…", "eraser"], ["label", "Label…", "tag"], ["flags", "Manage flags", "flag"], ["check", "Check", "circle-check"], ["use", "Use as…", "layers"], ["info", "Information", "info"]]
                            Rectangle {
                                readonly property bool en: modelData[0] === "info" ? !!flow.edPartSel() : !!flow.edAct[({ "new": "new", "delete": "del", resize: "resize", copy: "copy", paste: "paste", format: "format", label: "label", flags: "flags", check: "check", use: "use" })[modelData[0]]]
                                visible: en
                                width: mcol.width; height: en ? 32 : 0; radius: 9
                                color: mma.containsMouse ? flow.hoverBg : "transparent"
                                Row { x: 10; anchors.verticalCenter: parent.verticalCenter; spacing: 8
                                      Icon { name: modelData[2]; size: 15; color: modelData[0] === "delete" ? flow.danger : flow.ink; anchors.verticalCenter: parent.verticalCenter }
                                      Text { text: modelData[1]; font.family: "Inter"; font.pixelSize: 13; color: modelData[0] === "delete" ? flow.danger : flow.ink; anchors.verticalCenter: parent.verticalCenter } }
                                MouseArea { id: mma; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: flow.edRun(modelData[0]) }
                            }
                        }
                    }
                }
            }

            // dialogs
            Item {
                id: dlg
                anchors.fill: parent; visible: pe.dKind !== ""; z: 10
                Rectangle { anchors.fill: parent; radius: win.radius; color: Qt.rgba(0, 0, 0, flow.dark ? 0.5 : 0.28); MouseArea { anchors.fill: parent } }
                Rectangle {
                    id: dcard
                    anchors.centerIn: parent
                    width: Math.min(win.width - 40, 640); height: dcol.height + 40; radius: 20
                    color: flow.dark ? Qt.rgba(0.13, 0.13, 0.15, 1) : Qt.rgba(1, 1, 1, 1); border.color: flow.hair; border.width: 1
                    Column {
                        id: dcol; x: 20; y: 20; width: parent.width - 40; spacing: 12
                        Text {
                            text: ({ "new": "Create new partition", paste: "Paste partition", resize: "Resize / Move", format: "Format to", label: "Set label", use: "Use this partition as", flags: "Manage flags", info: "Information", table: "Create partition table" })[pe.dKind] || ""
                            font.family: "Inter"; font.pixelSize: 16; font.weight: Font.SemiBold; color: flow.ink
                        }

                        // size region: bar + three numbers (GParted layout)
                        Column {
                            width: parent.width; spacing: 10
                            visible: pe.dKind === "new" || pe.dKind === "paste" || pe.dKind === "resize"
                            Item {
                                id: rbar
                                width: parent.width; height: 46
                                Rectangle { anchors.fill: parent; radius: 10; color: flow.tile; border.color: flow.hair; border.width: 1 }
                                Rectangle {
                                    id: rblk
                                    x: pe.regionMiB > 0 ? pe.dPre / pe.regionMiB * rbar.width : 0
                                    width: Math.max(8, pe.regionMiB > 0 ? pe.dSize / pe.regionMiB * rbar.width : 0)
                                    y: 3; height: parent.height - 6; radius: 8
                                    color: flow.accent
                                    Text { anchors.centerIn: parent; text: PM.sizeText(pe.dSize * flow.mibB); font.family: "Inter"; font.pixelSize: 12; font.weight: Font.Medium; color: flow.invInk; visible: parent.width > 70 }
                                    MouseArea {
                                        anchors.fill: parent; anchors.leftMargin: 10; anchors.rightMargin: 10; cursorShape: pe.dMove ? Qt.SizeAllCursor : Qt.ArrowCursor
                                        property real sx: 0; property int spre: 0
                                        onPressed: function (m) { sx = mapToItem(rbar, m.x, 0).x; spre = pe.dPre }
                                        onPositionChanged: function (m) { if (pressed && pe.dMove) pe.setPre(spre + Math.round((mapToItem(rbar, m.x, 0).x - sx) / rbar.width * pe.regionMiB)) }
                                    }
                                    Rectangle { x: 0; width: 10; height: parent.height; radius: 5; color: Qt.rgba(0, 0, 0, 0.25); visible: pe.dMove
                                        MouseArea { anchors.fill: parent; anchors.margins: -3; cursorShape: Qt.SizeHorCursor
                                            onPositionChanged: function (m) { if (pressed) pe.setLeft(Math.round((mapToItem(rbar, m.x, 0).x) / rbar.width * pe.regionMiB)) } } }
                                    Rectangle { x: parent.width - 10; width: 10; height: parent.height; radius: 5; color: Qt.rgba(0, 0, 0, 0.25)
                                        MouseArea { anchors.fill: parent; anchors.margins: -3; cursorShape: Qt.SizeHorCursor
                                            onPositionChanged: function (m) { if (pressed) pe.setSize(Math.round((mapToItem(rbar, m.x, 0).x) / rbar.width * pe.regionMiB) - pe.dPre) } } }
                                }
                            }
                            Row {
                                spacing: 14
                                Column { spacing: 4; Text { text: "Free space preceding (MiB)"; font.family: "Inter"; font.pixelSize: 11; color: flow.soft }
                                         NumField { value: pe.dPre; enabled: pe.dMove; opacity: pe.dMove ? 1 : 0.5; onCommit: function (v) { pe.setPre(v) } } }
                                Column { spacing: 4; Text { text: "New size (MiB)"; font.family: "Inter"; font.pixelSize: 11; color: flow.soft }
                                         NumField { value: pe.dSize; onCommit: function (v) { pe.setSize(v) } } }
                                Column { spacing: 4; Text { text: "Free space following (MiB)"; font.family: "Inter"; font.pixelSize: 11; color: flow.soft }
                                         NumField { value: pe.dPost; onCommit: function (v) { pe.setPost(v) } } }
                            }
                            Text { text: "Aligned to 1 MiB.  Minimum " + PM.sizeText(pe.dMin * flow.mibB) + ", maximum " + PM.sizeText(Math.min(pe.dMax, pe.regionMiB) * flow.mibB) + ".  Drag the ends or the block."
                                   font.family: "Inter"; font.pixelSize: 11; color: flow.soft; width: parent.width; wrapMode: Text.WordWrap }
                        }

                        // create as (new only)
                        Row {
                            spacing: 6; visible: pe.dKind === "new"
                            Text { text: "Create as"; width: 80; font.family: "Inter"; font.pixelSize: 13; color: flow.soft; anchors.verticalCenter: parent.verticalCenter }
                            Repeater { model: pe.dKinds; Chip { label: modelData === "primary" ? "Primary" : modelData === "extended" ? "Extended" : "Logical"; on: pe.dPKind === modelData; onClicked: pe.dPKind = modelData } }
                        }

                        // filesystem (new / format)
                        Column {
                            width: parent.width; spacing: 6
                            visible: (pe.dKind === "new" && pe.dPKind !== "extended" && pe.dMp !== "swap" && pe.dMp !== "/boot/efi" && pe.dMp !== "bios_grub") || pe.dKind === "format"
                            Text { text: "File system"; font.family: "Inter"; font.pixelSize: 13; color: flow.soft }
                            Flow {
                                width: parent.width; spacing: 6
                                Repeater {
                                    model: PM.FS
                                    Chip { label: modelData.name; visible: pe.dKind === "new" || modelData.id !== ""; on: pe.dFs === modelData.id; onClicked: pe.dFs = modelData.id }
                                }
                            }
                        }
                        Field { visible: (pe.dKind === "new" && pe.dPKind !== "extended") || pe.dKind === "format" || pe.dKind === "label"
                                width: parent.width; icon: "tag"; placeholderText: "Label"; text: pe.dLabel; onTextChanged: pe.dLabel = text
                                onVisibleChanged: if (visible) Qt.callLater(function () { forceActiveFocus(); selectAll() })
                                onAccepted: if (pe.dKind === "label" || pe.dKind === "format") pe.ok() }

                        // use as (new / use)
                        Column {
                            width: parent.width; spacing: 6
                            visible: (pe.dKind === "new" && pe.dPKind !== "extended") || pe.dKind === "use"
                            Text { text: "Use as"; font.family: "Inter"; font.pixelSize: 13; color: flow.soft }
                            Flow {
                                width: parent.width; spacing: 6
                                Repeater {
                                    model: [{ v: "", t: "Unused" }, { v: "/", t: "/ (root)" }, { v: "/boot/efi", t: "EFI system" }, { v: "/boot", t: "/boot" }, { v: "/home", t: "/home" }, { v: "swap", t: "swap" }, { v: "bios_grub", t: "BIOS boot" }]
                                    Chip {
                                        label: modelData.t; on: pe.dMp === modelData.v
                                        visible: modelData.v !== "bios_grub" || (!flow.edEfi() && flow.edCur() && flow.edCur().L.table !== "msdos")
                                        onClicked: { pe.dMp = modelData.v; if (modelData.v === "/boot" || modelData.v === "/boot/efi" || modelData.v === "bios_grub" || modelData.v === "") pe.dEnc = false }
                                    }
                                }
                            }
                            Chip { icon: "lock"; label: "Encrypt (LUKS2)"; on: pe.dEnc; visible: pe.dMp === "/" || pe.dMp === "/home" || pe.dMp === "swap"; onClicked: pe.dEnc = !pe.dEnc }
                        }

                        // table
                        Row {
                            spacing: 6; visible: pe.dKind === "table"
                            Chip { label: "GPT"; on: pe.dTable === "gpt"; onClicked: pe.dTable = "gpt" }
                            Chip { label: "MBR (msdos)"; on: pe.dTable === "msdos"; onClicked: pe.dTable = "msdos" }
                        }
                        Text { visible: pe.dKind === "table"; width: parent.width; wrapMode: Text.WordWrap; font.family: "Inter"; font.pixelSize: 12; color: flow.danger
                               text: "All existing partitions on this disk are removed when the installation starts." }
                        Text { visible: pe.dKind === "format"; width: parent.width; wrapMode: Text.WordWrap; font.family: "Inter"; font.pixelSize: 12; color: flow.danger
                               text: "The data on this partition is erased when the installation starts." }

                        // flags
                        Flow {
                            width: parent.width; spacing: 6; visible: pe.dKind === "flags"
                            Repeater {
                                model: PM.FLAGS
                                Chip {
                                    readonly property var pp: flow.edPartSel()
                                    label: modelData; on: pp && pp.flags.indexOf(modelData) >= 0
                                    onClicked: pe.dErr = flow.edPush({ t: "flag", ref: pp.ref, flag: modelData, on: !on })
                                }
                            }
                        }

                        // info
                        Column {
                            width: parent.width; spacing: 4; visible: pe.dKind === "info"
                            readonly property var ip: flow.edPartSel()
                            Repeater {
                                model: parent.ip ? [["Partition", parent.ip.path || parent.ip.name], ["Type", parent.ip.kind], ["File system", parent.ip.kind === "extended" ? "extended" : PM.fsName(parent.ip.fs)],
                                                    ["Label", parent.ip.label], ["Start", PM.sizeText(parent.ip.start)], ["End", PM.sizeText(parent.ip.start + parent.ip.size)], ["Size", PM.sizeText(parent.ip.size)],
                                                    ["Used", parent.ip.used == null ? "unknown" : PM.sizeText(parent.ip.used)], ["Smallest possible", parent.ip.min == null ? "unknown" : PM.sizeText(parent.ip.min)],
                                                    ["System", parent.ip.os && parent.ip.os.name ? parent.ip.os.name : "—"], ["Flags", parent.ip.flags.join(", ") || "—"]] : []
                                Row { spacing: 10
                                      Text { width: 130; text: modelData[0]; font.family: "Inter"; font.pixelSize: 12; color: flow.soft }
                                      Text { text: modelData[1]; font.family: "Inter"; font.pixelSize: 12; color: flow.ink } }
                            }
                        }

                        Text { visible: pe.dErr !== ""; width: parent.width; wrapMode: Text.WordWrap; text: pe.dErr; font.family: "Inter"; font.pixelSize: 12; color: flow.danger }

                        Row {
                            spacing: 8; anchors.right: parent.right
                            Chip { label: pe.dKind === "flags" || pe.dKind === "info" ? "Close" : "Cancel"; onClicked: pe.close() }
                            Chip { visible: pe.dKind !== "flags" && pe.dKind !== "info"; on: true; icon: "check"
                                   label: pe.dKind === "new" ? "Add" : pe.dKind === "paste" ? "Paste" : "OK"; onClicked: pe.ok() }
                        }
                    }
                }
            }
        }
    }

    onMethodChanged: if (method !== "manual") edOpen = false

    // Heading per page (same style as the language page title)
    Icon {
        id: headIcon
        visible: headText.text !== ""
        name: ({ "type": "laptop", "network": "wifi", "software": "package", "disk": "hard-drive", "options": "sliders-horizontal",
                 "keyboard": "keyboard", "timezone": "globe", "account": "user", "summary": "shield-check", "progress": "download",
                 "region": "flag", "appearance": "type", "quickstart": "smartphone", "cellular": "signal", "privacy": "shield-check",
                 "biometrics": flow.bioKind === "fingerprint" ? "fingerprint" : "scan-face", "updates": "refresh-cw", "ai": "sparkles",
                 "screentime": "hourglass", "theme": "sun" })[flow.pageId] || ""
        size: 22; color: flow.ink
        x: headText.x - width - 10
        y: headText.y + (headText.height - height) / 2
    }
    Heading {
        id: headText
        text: ({
            "type": flow.tx("How do you want to set up?"),
            "network": flow.tx("Network"),
            "software": flow.tx("Software"),
            "disk": flow.tx("Where to install"),
            "options": flow.method === "erase" ? flow.tx("Erase disk") : (flow.method === "alongside" ? flow.tx("Install alongside") : flow.tx("Manual partitioning")),
            "keyboard": flow.tx("Keyboard layout"),
            "timezone": flow.tx("Timezone"),
            "account": flow.kind === "oem" ? flow.tx("Create your account") : flow.tx("Your account"),
            "summary": flow.tx("Ready to install"),
            "progress": flow.tx("Installing"),
            "region": flow.tx("Country or region"),
            "appearance": flow.tx("Appearance"),
            "quickstart": flow.tx("Quick start"),
            "cellular": flow.tx("Cellular"),
            "privacy": flow.tx("Data & privacy"),
            "biometrics": flow.tx("Sign-in"),
            "updates": flow.tx("Keep VamoraOS up to date"),
            "ai": flow.tx("Vano and VamoraAI"),
            "screentime": flow.tx("Screen Time"),
            "theme": flow.tx("Light or dark"),
            "done": ""
        })[flow.pageId] || ""
    }
}
