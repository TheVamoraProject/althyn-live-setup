import QtQuick
import QtQuick.Controls
import Qt5Compat.GraphicalEffects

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
    property string oemSession: "vamora"
    /// Emitted when "back" is pressed on the first installer page.
    signal exitBack()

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
    property string installType: "normal"      // "normal" | "oem"
    property string method: "erase"            // "erase" | "alongside" | "manual"
    property string diskPath: ""
    property bool   swapEnabled: true
    property bool   swapHibernate: false
    property string alongsideChoice: ""        // "part:/dev/sda2" | "free:12345"
    property real   alongsideGiB: 30
    property var    manualRows: []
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

    readonly property var pageIds: kind === "oem"
        ? ["keyboard", "timezone", "account", "progress", "done"]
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
            filterTz("")
        }
        if (kind === "install" && probe === null && !probing) startProbe()
    }
    onKindChanged: pageIndex = 0
    onPageIdChanged: if (pageId === "network") refreshNet()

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
    readonly property bool anyManualEncrypt: manualRows.some(function (r) { return r.encrypt })
    readonly property bool needPass: method === "manual" ? anyManualEncrypt : encryptEnabled

    function filterTz(q) {
        q = q.toLowerCase()
        tzFiltered = timezones.filter(function (t) { return q === "" || t.toLowerCase().indexOf(q) >= 0 })
    }

    function variantsFor(code) {
        for (var i = 0; i < keyboards.length; ++i)
            if (keyboards[i].code === code) return [{ code: "", name: "Default" }].concat(keyboards[i].variants)
        return [{ code: "", name: "Default" }]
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
        var d = currentDisk(), out = []
        if (!d || !d.table) return out
        var minGive = 12 * gib
        d.partitions.forEach(function (p) {
            if (p.min_size && p.mountpoints.length === 0 && p.kind === "primary" &&
                ["ext2", "ext3", "ext4", "ntfs"].indexOf(p.fstype) >= 0) {
                var keep = p.min_size + Math.max(p.min_size / 10, 512 * 1024 * 1024)
                var maxGive = Math.floor((p.size - keep) / gib) * gib
                if (maxGive >= minGive)
                    out.push({ key: "part:" + p.path, text: "Shrink " + p.path, sub: p.fstype + ", " + gibText(p.size), min: minGive, max: maxGive })
            }
        })
        d.free.forEach(function (f) {
            if (f.size >= minGive)
                out.push({ key: "free:" + f.start, text: "Use free space", sub: gibText(f.size), min: f.size, max: f.size })
        })
        return out
    }

    function selectedAlongside() {
        var o = alongsideOptions()
        for (var i = 0; i < o.length; ++i) if (o[i].key === alongsideChoice) return o[i]
        return null
    }

    function buildManualRows() {
        var rows = []
        disks().forEach(function (d) {
            if (d.is_live_medium) return
            d.partitions.forEach(function (p) {
                rows.push({ device: p.path, mountpoint: "", format: false, fs: "ext4", encrypt: false, size: p.size, fstype: p.fstype || "-", busy: p.mountpoints.length > 0 })
            })
        })
        manualRows = rows
    }

    function partitioningJson() {
        if (method === "erase") return { mode: "erase", disk: diskPath }
        if (method === "alongside") {
            var o = selectedAlongside()
            if (!o) return { mode: "alongside", disk: diskPath, size_bytes: 0 }
            var sz = o.key.indexOf("free:") === 0 ? 0 : Math.round(alongsideGiB) * gib
            return o.key.indexOf("part:") === 0
                ? { mode: "alongside", disk: diskPath, partition: o.key.substring(5), size_bytes: sz }
                : { mode: "alongside", disk: diskPath, free_start: parseInt(o.key.substring(5)), size_bytes: sz }
        }
        var entries = []
        manualRows.forEach(function (r) {
            if (r.mountpoint !== "" || r.format)
                entries.push({ device: r.device, mountpoint: r.mountpoint, format: r.format, fs: r.format && r.mountpoint !== "swap" && r.mountpoint !== "/boot/efi" ? r.fs : null, encrypt: r.encrypt })
        })
        return { mode: "manual", entries: entries }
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
            user: { full_name: fullName, username: username, password: password, autologin: autologin }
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
                buildManualRows()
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
        if (id === "disk") {
            if (method !== "manual" && diskPath === "") { planError = "Choose a disk."; return }
            planError = ""
            pageIndex++
            return
        }
        if (id === "options") {
            if (needPass && encPass.length < 8) { planError = "Encryption passphrase: at least 8 characters."; return }
            if (needPass && encPass !== encPass2) { planError = "The encryption passphrases do not match."; return }
            planning = true; planError = ""; planResult = null
            controller.start_task("plan", configJson())
            pollTimer.start()
            pendingAfterPlan = true
            return
        }
        if (id === "account") {
            if (!/^[a-z_][a-z0-9_-]{0,31}$/.test(username)) { accountError = "Username: lowercase letters, digits, - and _ only."; return }
            if (password.length === 0) { accountError = "Enter a password."; return }
            if (password !== password2) { accountError = "Passwords do not match."; return }
            if (!/^[A-Za-z0-9-]{1,63}$/.test(hostname)) { accountError = "Invalid computer name."; return }
            if (fullName.indexOf(":") >= 0 || fullName.indexOf(",") >= 0) { accountError = "Full name cannot contain ':' or ','."; return }
            accountError = ""
            if (kind === "oem") { pageIndex++; startInstall(); return }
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
        scale: ocMa.pressed ? 0.97 : 1
        Behavior on scale { NumberAnimation { duration: 90 } }
        color: sel ? flow.pickBg : ocMa.containsMouse ? flow.hoverBg : flow.tile
        border.color: sel ? flow.accent : flow.hair
        border.width: sel ? 2 : 1
        Behavior on color { ColorAnimation { duration: 140 } }
        MouseArea { id: ocMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: oc.clicked() }
        Column {
            anchors.fill: parent; anchors.margins: 24; spacing: 12
            Icon { visible: oc.icon !== ""; name: oc.icon; size: 28; color: flow.ink }
            Text { width: parent.width; text: oc.title; font.family: "Inter"; font.pixelSize: 17; font.weight: Font.SemiBold; color: flow.ink; wrapMode: Text.WordWrap }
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
                    title: "Normal installation"
                    desc: "Choose keyboard, timezone and create your account now."
                    sel: flow.installType === "normal"
                    onClicked: flow.installType = "normal"
                }
                OptionCard {
                    width: 320; height: 190
                    icon: "package"
                    title: "OEM installation"
                    desc: "Install now. The first boot asks for language, keyboard, timezone and account. For a computer you will sell or give away."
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
                text: flow.probing ? "Looking for disks…"
                    : flow.probeError !== "" ? flow.probeError
                    : flow.probe ? (flow.probe.hardware.cpu.model + " (" + flow.probe.hardware.cpu.threads + " threads)  ·  RAM " + flow.gibText(flow.probe.system.ram)
                        + (flow.probe.hardware.gpus.length ? "  ·  " + flow.probe.hardware.gpus.map(function (g) { return g.name }).join(", ") : "")
                        + "\n" + (flow.probe.system.efi ? "UEFI" : "BIOS") + (flow.probe.hardware.firmware.secure_boot ? " (Secure Boot on)" : "")
                        + "  ·  " + flow.probe.hardware.network.length + " network adapter" + (flow.probe.hardware.network.length === 1 ? "" : "s")
                        + "  ·  " + flow.usableDisks().length + " disk" + (flow.usableDisks().length === 1 ? "" : "s")) : ""
            }
            Text { id: diskHead; anchors.top: sysInfo.bottom; anchors.topMargin: 14; anchors.left: parent.left; anchors.leftMargin: 4
                   text: "Disk"; font.family: "Inter"; font.pixelSize: 11; font.weight: Font.SemiBold; font.capitalization: Font.AllUppercase; font.letterSpacing: 1.2; color: flow.soft }
            Chip { anchors.verticalCenter: diskHead.verticalCenter; anchors.right: parent.horizontal; x: parent.width / 2 - width - 16
                   label: "Rescan"; icon: "refresh-cw"; onClicked: flow.startProbe() }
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
                    onClicked: { flow.diskPath = modelData.path; flow.alongsideChoice = "" }
                }
            }
            Text { id: methodHead; anchors.top: sysInfo.bottom; anchors.topMargin: 14; x: parent.width / 2 + 16
                   text: "Method"; font.family: "Inter"; font.pixelSize: 11; font.weight: Font.SemiBold; font.capitalization: Font.AllUppercase; font.letterSpacing: 1.2; color: flow.soft }
            Column {
                anchors.top: methodHead.bottom; anchors.topMargin: 14
                x: parent.width / 2 + 12
                width: parent.width / 2 - 12
                spacing: 3
                PickRow { icon: "eraser"; title: "Erase disk"; subtitle: "recommended"; sel: flow.method === "erase"; onClicked: flow.method = "erase" }
                PickRow { icon: "columns-2"; title: "Install alongside"; subtitle: "keep other systems"; sel: flow.method === "alongside"; onClicked: flow.method = "alongside" }
                PickRow { icon: "sliders-horizontal"; title: "Manual"; subtitle: "use existing partitions"; sel: flow.method === "manual"; onClicked: flow.method = "manual" }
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
                Body { width: parent.width; text: "Everything on " + flow.diskPath + " will be erased and replaced with a boot partition, the system and swap." }
                CheckRow {
                    width: parent.width
                    label: "Create a swap partition, sized from your RAM" + (flow.probe ? " (" + flow.gibText(flow.probe.system.swap_preview) + " for this computer)" : "")
                    checked: flow.swapEnabled; onToggled: flow.swapEnabled = value
                }
                CheckRow {
                    width: parent.width
                    label: "Make swap large enough for hibernation"
                    dim: !flow.swapEnabled
                    checked: flow.swapHibernate; onToggled: flow.swapHibernate = value
                }
            }

            // alongside
            Column {
                visible: flow.method === "alongside"
                width: parent.width; spacing: 10
                Body {
                    width: parent.width
                    visible: flow.alongsideOptions().length === 0
                    text: "Nothing on this disk can be shrunk or used. It needs an unmounted ext4 or NTFS partition with free space, or at least 12 GiB unallocated."
                }
                ListView {
                    width: parent.width
                    height: Math.min(contentHeight, 140)
                    clip: true; spacing: 3
                    boundsBehavior: Flickable.StopAtBounds
                    model: flow.alongsideOptions()
                    onCountChanged: if (count > 0 && flow.alongsideChoice === "") {
                        flow.alongsideChoice = flow.alongsideOptions()[0].key
                        flow.alongsideGiB = flow.alongsideOptions()[0].min / flow.gib
                    }
                    delegate: PickRow {
                        title: modelData.text
                        subtitle: modelData.sub
                        sel: flow.alongsideChoice === modelData.key
                        onClicked: { flow.alongsideChoice = modelData.key; flow.alongsideGiB = modelData.min / flow.gib }
                    }
                }
                Item {
                    width: parent.width; height: 44
                    visible: flow.selectedAlongside() !== null && flow.selectedAlongside().min !== flow.selectedAlongside().max
                    Body { id: sliderText; anchors.left: parent.left; anchors.verticalCenter: parent.verticalCenter
                           text: "Space for the new system: " + Math.round(flow.alongsideGiB) + " GiB" }
                    Item {
                        id: slider
                        anchors.left: sliderText.right; anchors.leftMargin: 18; anchors.right: parent.right
                        anchors.verticalCenter: parent.verticalCenter
                        height: 28
                        readonly property real lo: flow.selectedAlongside() ? flow.selectedAlongside().min / flow.gib : 12
                        readonly property real hi: flow.selectedAlongside() ? flow.selectedAlongside().max / flow.gib : 12
                        readonly property real frac: hi > lo ? (flow.alongsideGiB - lo) / (hi - lo) : 0
                        Rectangle { anchors.verticalCenter: parent.verticalCenter; width: parent.width; height: 6; radius: 3; color: flow.hair }
                        Rectangle { anchors.verticalCenter: parent.verticalCenter; width: parent.width * slider.frac; height: 6; radius: 3; color: flow.accent }
                        Rectangle { x: (parent.width - width) * slider.frac; anchors.verticalCenter: parent.verticalCenter
                                    width: 22; height: 22; radius: 11; color: flow.dark ? "#f4f4f5" : "white"; border.color: flow.hair; border.width: 1 }
                        MouseArea {
                            anchors.fill: parent
                            function setFrom(mx) {
                                var f = Math.max(0, Math.min(1, mx / width))
                                flow.alongsideGiB = Math.round(slider.lo + f * (slider.hi - slider.lo))
                            }
                            onPressed: function (m) { setFrom(m.x) }
                            onPositionChanged: function (m) { if (pressed) setFrom(m.x) }
                        }
                    }
                }
                CheckRow {
                    width: parent.width
                    label: "Create a swap partition, sized from your RAM"
                    checked: flow.swapEnabled; onToggled: flow.swapEnabled = value
                }
            }

            // shared: filesystem, /home, encryption
            Column {
                width: parent.width; spacing: 10
                Row {
                    spacing: 8
                    Text { text: "Filesystem"; font.family: "Inter"; font.pixelSize: 14; color: flow.ink; anchors.verticalCenter: parent.verticalCenter; width: 90 }
                    Repeater {
                        model: flow.fsCycle
                        Chip { label: modelData; on: flow.rootFs === modelData; onClicked: flow.rootFs = modelData }
                    }
                }
                CheckRow { width: parent.width; label: "Keep /home on a separate partition (survives a reinstall)"; checked: flow.homeEnabled; onToggled: flow.homeEnabled = value }
                Row {
                    visible: flow.homeEnabled
                    spacing: 8
                    Text { text: "/home filesystem"; font.family: "Inter"; font.pixelSize: 14; color: flow.ink; anchors.verticalCenter: parent.verticalCenter; width: 130 }
                    Chip { label: "same as root"; on: flow.homeFs === ""; onClicked: flow.homeFs = "" }
                    Repeater {
                        model: flow.fsCycle
                        Chip { label: modelData; on: flow.homeFs === modelData; onClicked: flow.homeFs = modelData }
                    }
                }
                CheckRow { width: parent.width; label: "Encrypt the disk (LUKS2). You type a passphrase at every start."; checked: flow.encryptEnabled; onToggled: flow.encryptEnabled = value }
                Field { visible: flow.encryptEnabled; width: Math.min(parent.width, 420); icon: "lock"; placeholderText: "Encryption passphrase"; echoMode: TextInput.Password; onTextChanged: flow.encPass = text }
                Field { visible: flow.encryptEnabled; width: Math.min(parent.width, 420); icon: "lock"; placeholderText: "Repeat passphrase"; echoMode: TextInput.Password; onTextChanged: flow.encPass2 = text }
            }
            }
            }

            // manual
            Item {
                visible: flow.method === "manual"
                anchors.fill: parent
                Body {
                    id: manualHint
                    width: parent.width
                    font.pixelSize: 13; color: flow.soft
                    text: "Pick a mount point for each partition you want to use. The root partition (/) must be formatted. Create or resize partitions beforehand with a partition editor."
                }
                Row {
                    id: manualPass
                    visible: flow.anyManualEncrypt
                    anchors.top: manualHint.bottom; anchors.topMargin: 6
                    spacing: 8
                    Field { width: 260; icon: "lock"; placeholderText: "Encryption passphrase"; echoMode: TextInput.Password; onTextChanged: flow.encPass = text }
                    Field { width: 260; icon: "lock"; placeholderText: "Repeat passphrase"; echoMode: TextInput.Password; onTextChanged: flow.encPass2 = text }
                }
                ListView {
                    anchors.top: flow.anyManualEncrypt ? manualPass.bottom : manualHint.bottom; anchors.topMargin: 8
                    anchors.bottom: parent.bottom
                    width: parent.width
                    clip: true; spacing: 3
                    boundsBehavior: Flickable.StopAtBounds
                    ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }
                    model: flow.manualRows.length
                    delegate: Rectangle {
                        id: mrow
                        width: ListView.view.width
                        height: 50; radius: 25
                        color: "transparent"
                        border.color: flow.hair; border.width: 1
                        property var row: flow.manualRows[index]
                        readonly property var mps: ["", "/", "/boot/efi", "/boot", "/home", "swap"]
                        Icon { id: mrowIcon; name: "hard-drive"; size: 18; color: flow.soft; anchors.left: parent.left; anchors.leftMargin: 18; anchors.verticalCenter: parent.verticalCenter }
                        Text {
                            anchors.left: mrowIcon.right; anchors.leftMargin: 10
                            anchors.verticalCenter: parent.verticalCenter
                            text: mrow.row.device.replace("/dev/", "") + "  " + flow.gibText(mrow.row.size) + "  " + mrow.row.fstype + (mrow.row.busy ? "  in use" : "")
                            font.family: "Inter"; font.pixelSize: 13; color: flow.ink
                        }
                        Row {
                            anchors.right: parent.right; anchors.rightMargin: 12
                            anchors.verticalCenter: parent.verticalCenter
                            spacing: 8
                            Chip {
                                dim: mrow.row.busy
                                on: mrow.row.mountpoint !== ""
                                label: mrow.row.mountpoint === "" ? "Not used" : mrow.row.mountpoint
                                onClicked: {
                                    var r = flow.manualRows.slice()
                                    r[index].mountpoint = mrow.mps[(mrow.mps.indexOf(r[index].mountpoint) + 1) % mrow.mps.length]
                                    flow.manualRows = r
                                }
                            }
                            Chip {
                                dim: mrow.row.busy
                                on: mrow.row.format
                                label: "Format"
                                onClicked: { var r = flow.manualRows.slice(); r[index].format = !r[index].format; if (!r[index].format) r[index].encrypt = false; flow.manualRows = r }
                            }
                            Chip {
                                visible: mrow.row.format && mrow.row.mountpoint !== "" && mrow.row.mountpoint !== "swap"
                                label: mrow.row.fs
                                onClicked: { var r = flow.manualRows.slice(); r[index].fs = flow.fsCycle[(flow.fsCycle.indexOf(r[index].fs) + 1) % 3]; flow.manualRows = r }
                            }
                            Chip {
                                icon: "lock"
                                dim: mrow.row.mountpoint === "/boot" || mrow.row.mountpoint === "/boot/efi" || mrow.row.mountpoint === ""
                                visible: mrow.row.format
                                on: mrow.row.encrypt
                                label: "Encrypt"
                                onClicked: { var r = flow.manualRows.slice(); r[index].encrypt = !r[index].encrypt; flow.manualRows = r }
                            }
                        }
                    }
                }
            }

            Body {
                id: optMsg
                anchors.bottom: parent.bottom
                width: parent.width
                horizontalAlignment: Text.AlignHCenter
                visible: flow.planError !== "" || flow.planning
                color: flow.planning ? flow.soft : flow.danger
                text: flow.planning ? "Checking…" : flow.planError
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
                text: !flow.netStatus ? "Checking the network…"
                    : flow.netStatus.connectivity === "full" ? "Connected to the internet"
                    : flow.netStatus.ethernet_connected ? "Ethernet connected" : "Not connected. You can install without internet."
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
                    subtitle: modelData.security === "" ? "open" : modelData.signal + "%"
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
                text: "No Wi-Fi networks found."
            }
            Column {
                id: wifiForm
                anchors.bottom: parent.bottom
                anchors.left: parent.left
                width: parent.width / 2 - 12
                spacing: 6
                Field { width: parent.width; icon: "lock"; placeholderText: "Wi-Fi password"; echoMode: TextInput.Password; text: flow.wifiPsk; onTextChanged: flow.wifiPsk = text; visible: flow.wifiSsid !== "" }
                Row {
                    spacing: 8
                    Chip { icon: "wifi"; label: flow.wifiBusy ? "Connecting…" : "Connect"; visible: flow.wifiSsid !== ""; dim: flow.wifiBusy; onClicked: flow.connectWifi() }
                    Chip { label: "Rescan"; icon: "refresh-cw"; onClicked: flow.refreshNet() }
                }
                Body { width: parent.width; visible: flow.wifiError !== ""; text: flow.wifiError; color: flow.danger; font.pixelSize: 12 }
            }
            Column {
                x: parent.width / 2 + 16
                anchors.top: wifiHead.top
                width: parent.width / 2 - 16
                spacing: 8
                Text { text: "Installation"; font.family: "Inter"; font.pixelSize: 11; font.weight: Font.SemiBold; font.capitalization: Font.AllUppercase; font.letterSpacing: 1.2; color: flow.soft }
                CheckRow { width: parent.width; label: "Offline installation: use only what is on this medium"; checked: flow.offline; onToggled: flow.offline = value }
                CheckRow { width: parent.width; label: "Keep my Wi-Fi/Ethernet settings on the new system"; checked: flow.persistNet; onToggled: flow.persistNet = value }
                Body { width: parent.width; font.pixelSize: 12; color: flow.soft
                       text: "The system itself is always installed from this medium, no internet needed. Internet is only used for extra packages." }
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
                    Text { text: "Extra software"; font.family: "Inter"; font.pixelSize: 11; font.weight: Font.SemiBold; font.capitalization: Font.AllUppercase; font.letterSpacing: 1.2; color: flow.soft }
                    Repeater {
                        model: flow.probe ? flow.probe.package_groups : []
                        CheckRow {
                            width: swCol.width
                            label: modelData.label
                            checked: flow.pkgGroups.indexOf(modelData.id) >= 0
                            onToggled: flow.toggleGroup(modelData.id)
                        }
                    }
                    Field { width: Math.min(swCol.width, 520); icon: "package"; placeholderText: "Other packages, separated by spaces"; text: flow.extraPkgs; onTextChanged: flow.extraPkgs = text }
                    Text { topPadding: 8; text: "Advanced"; font.family: "Inter"; font.pixelSize: 11; font.weight: Font.SemiBold; font.capitalization: Font.AllUppercase; font.letterSpacing: 1.2; color: flow.soft }
                    CheckRow { width: swCol.width; label: "Install CPU microcode updates"; checked: flow.advMicrocode; onToggled: flow.advMicrocode = value }
                    CheckRow { width: swCol.width; label: "Enable the SSH server"; checked: flow.advSsh; onToggled: flow.advSsh = value }
                    CheckRow { width: swCol.width; label: "Enable the firewall"; checked: flow.advFirewall; onToggled: flow.advFirewall = value }
                    Row {
                        spacing: 8
                        Field { width: 320; icon: "terminal"; placeholderText: "Extra kernel parameters"; text: flow.kernelParams; onTextChanged: flow.kernelParams = text }
                        Field { width: 150; icon: "clock"; placeholderText: "Boot menu seconds"; text: flow.grubTimeout; inputMethodHints: Qt.ImhDigitsOnly; onTextChanged: flow.grubTimeout = text.replace(/[^0-9]/g, "") }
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
                    onClicked: { flow.kbLayout = modelData.code; flow.kbVariant = "" }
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
                    onClicked: flow.kbVariant = modelData.code
                }
            }
            Field {
                id: kbTest
                anchors.bottom: parent.bottom
                width: parent.width
                icon: "keyboard"; placeholderText: "Type here to test your keyboard"
            }
        }

        // ── timezone ────────────────────────────────────────────────────
        SubPage {
            pid: "timezone"
            Field {
                id: tzSearch
                anchors.top: parent.top
                width: parent.width
                icon: "globe"; placeholderText: "Search, for example Europe or Algiers"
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

        // ── account ─────────────────────────────────────────────────────
        SubPage {
            pid: "account"
            Column {
                anchors.top: parent.top
                width: Math.min(parent.width, 520)
                anchors.horizontalCenter: parent.horizontalCenter
                spacing: 8
                Field {
                    width: parent.width; icon: "user"; placeholderText: "Full name"; text: flow.fullName
                    onTextEdited: {
                        flow.fullName = text
                        if (!flow.userEdited) flow.username = text.toLowerCase().replace(/[^a-z0-9_-]/g, "").replace(/^[0-9-]+/, "").substring(0, 32)
                    }
                }
                Field {
                    width: parent.width; icon: "user"; placeholderText: "Username"; text: flow.username
                    onTextEdited: { flow.userEdited = true; flow.username = text }
                }
                Field { width: parent.width; icon: "lock"; placeholderText: "Password"; echoMode: TextInput.Password; onTextChanged: flow.password = text }
                Field { width: parent.width; icon: "lock"; placeholderText: "Repeat password"; echoMode: TextInput.Password; onTextChanged: flow.password2 = text }
                Field { width: parent.width; icon: "laptop"; placeholderText: "Computer name"; text: flow.hostname; onTextChanged: flow.hostname = text }
                CheckRow { width: parent.width; label: "Log in automatically"; checked: flow.autologin; onToggled: flow.autologin = value }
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
                    text: (flow.installType === "oem" ? "OEM installation: the account is created on first boot." : ("User: " + flow.username + "\nTimezone: " + flow.timezone + "\nKeyboard: " + flow.kbLayout + (flow.kbVariant ? " (" + flow.kbVariant + ")" : "")))
                          + "\nLanguage: " + flow.locale
                }
                CheckRow {
                    width: parent.width
                    visible: flow.planResult !== null && flow.planResult.erases_disk
                    label: "I understand that all data on " + flow.diskPath + " will be erased"
                    checked: flow.eraseConfirmed; onToggled: flow.eraseConfirmed = value
                }
                Body {
                    width: parent.width
                    visible: flow.planResult !== null && flow.planResult.warnings.length > 0
                    color: flow.soft; font.pixelSize: 13
                    text: flow.planResult ? flow.planResult.warnings.join("\n") : ""
                }
                Body { width: parent.width; visible: flow.fwdBlocked && flow.planResult !== null && flow.planResult.erases_disk && !flow.eraseConfirmed
                       text: "Tick the box, then press → to install."; color: flow.soft; font.pixelSize: 13 }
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
                text: flow.installError !== "" ? "Something went wrong" : (flow.stepName !== "" ? flow.stepName : "Starting…")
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
                text: flow.installError + (flow.failureHint !== "" ? "\n" + flow.failureHint : "") + "\nPress ← to go back."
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
                    text: flow.kind === "oem" ? "All set" : "Installation complete"
                    font.family: "Inter"; font.pixelSize: 34; font.weight: Font.Bold; color: flow.ink
                }
                Text {
                    anchors.horizontalCenter: parent.horizontalCenter
                    text: flow.kind === "oem" ? "The computer is restarting…" : "The installed system was verified. Remove the installation medium, then press → to restart."
                    font.family: "Inter"; font.pixelSize: 16; color: flow.soft
                }
                Text {
                    visible: flow.warnings.length > 0
                    anchors.horizontalCenter: parent.horizontalCenter
                    width: Math.min(flow.width - 120, 640)
                    horizontalAlignment: Text.AlignHCenter
                    wrapMode: Text.WordWrap
                    text: "Notes:\n" + flow.warnings.join("\n")
                    font.family: "Inter"; font.pixelSize: 12; color: flow.soft
                }
            }
        }
    }

    // Heading per page (same style as the language page title)
    Icon {
        id: headIcon
        visible: headText.text !== ""
        name: ({ "type": "laptop", "network": "wifi", "software": "package", "disk": "hard-drive", "options": "sliders-horizontal",
                 "keyboard": "keyboard", "timezone": "globe", "account": "user", "summary": "shield-check", "progress": "download" })[flow.pageId] || ""
        size: 22; color: flow.ink
        x: headText.x - width - 10
        y: headText.y + (headText.height - height) / 2
    }
    Heading {
        id: headText
        text: ({
            "type": "How do you want to set up?",
            "network": "Network",
            "software": "Software",
            "disk": "Where to install",
            "options": flow.method === "erase" ? "Erase disk" : (flow.method === "alongside" ? "Install alongside" : "Manual partitioning"),
            "keyboard": "Keyboard layout",
            "timezone": "Timezone",
            "account": flow.kind === "oem" ? "Create your account" : "Your account",
            "summary": "Ready to install",
            "progress": "Installing",
            "done": ""
        })[flow.pageId] || ""
    }
}
