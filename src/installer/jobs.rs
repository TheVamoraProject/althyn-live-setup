//! The install job queue (Calamares' "exec" phase). Jobs run in order as root:
//!
//!  partition -> [encrypt] -> format -> mount -> unpackfs -> machine-id -> fstab
//!  (+crypttab) -> locale -> keyboard -> users (or oem-prepare) -> network ->
//!  packages -> live-cleanup -> initramfs -> bootloader -> verify -> umount
//!
//! The shared "apply" helpers (locale, keyboard, user creation, autologin...)
//! take a [`Target`] so the OEM first-boot finish can reuse them on the
//! running system (target "/").

use super::config::{FsType, InstallConfig, InstallType, Keyboard, UserConfig, xkb_layout_list};
use super::disks::{self, partition_path};
use super::hardware;
use super::network;
use super::packages;
use super::validate;
use super::verify;
use super::events::{Emitter, Event};
use super::layout::{self, BootTarget, Plan, Src};
use super::sys::{self, Facts, Runner, Target, ini_set};
use super::Res;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const OEM_USER: &str = "althyn-oem";
/// Desktop entries and the old installer that only make sense in the live
/// session: the installed system should not offer to install VamoraOS again.
pub const LIVE_ONLY_FILES: &[&str] = &[
    "/etc/skel/Desktop/install.desktop",
    "/etc/skel/Desktop/.favorites/install.desktop",
    "/etc/skel/.VamoraSys/althyn/dock/contents/app.vamora.install.desktop",
    "/usr/local/share/applications/install.desktop",
    "/usr/share/applications/install.desktop",
    "/usr/local/bin/vaminstall",
];
pub const LIVE_PACKAGES: &[&str] = &[
    "live-boot", "live-boot-initramfs-tools", "live-boot-doc", "live-config", "live-config-systemd",
    "live-config-sysvinit", "live-config-doc", "live-tools", "live-task-localisation",
];

/// Fallback /etc/default/grub for images that ship neither it nor
/// /usr/share/grub/default/grub. `splash` is required for the Plymouth boot
/// animation to appear on the installed system.
pub const DEFAULT_GRUB: &str = "\
GRUB_DEFAULT=0
GRUB_TIMEOUT=5
GRUB_DISTRIBUTOR=\"VamoraOS\"
GRUB_CMDLINE_LINUX_DEFAULT=\"quiet splash\"
GRUB_CMDLINE_LINUX=\"\"
GRUB_BACKGROUND=\"/etc/VamoraSys/wallpapers/lock-sky.jpg\"
GRUB_DISABLE_OS_PROBER=true
";
/// Size in bytes of a block device or file.
fn sys_size(path: &str) -> u64 {
    use std::io::Seek;
    std::fs::File::open(path).and_then(|mut f| f.seek(std::io::SeekFrom::End(0))).unwrap_or(0)
}

const USER_GROUPS: &[&str] = &[
    "sudo", "audio", "video", "plugdev", "netdev", "cdrom", "dip", "bluetooth", "lpadmin", "scanner", "input", "render",
];

// ───────────────────────── pure helpers (unit-tested) ─────────────────────────

/// Uncomment (or append) `locale charset` in /etc/locale.gen content.
pub fn enable_locale(content: &str, locale: &str) -> String {
    let (name, cs) = match locale.split_once('.') {
        Some((n, c)) => (n.to_string(), if c.eq_ignore_ascii_case("utf8") || c.eq_ignore_ascii_case("utf-8") { "UTF-8".to_string() } else { c.to_string() }),
        None => (locale.to_string(), "UTF-8".to_string()),
    };
    let want = format!("{name}.{cs} {cs}");
    let mut found = false;
    let mut out: Vec<String> = Vec::new();
    for l in content.lines() {
        let t = l.trim_start_matches('#').trim();
        if t == want {
            if !found {
                out.push(want.clone());
                found = true;
            }
        } else {
            out.push(l.to_string());
        }
    }
    if !found {
        out.push(want);
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

/// Set `KEY=value` (shell-style, unquoted value) in /etc/default/grub content.
pub fn set_shell_var(content: &str, key: &str, value: &str) -> String {
    let mut done = false;
    let mut out: Vec<String> = Vec::new();
    for l in content.lines() {
        let t = l.trim_start_matches('#').trim_start();
        if t.starts_with(&format!("{key}=")) {
            if !done {
                out.push(format!("{key}={value}"));
                done = true;
            }
            continue;
        }
        out.push(l.to_string());
    }
    if !done {
        out.push(format!("{key}={value}"));
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

pub fn keyboard_file(kb: &Keyboard) -> String {
    format!(
        "# KEYBOARD CONFIGURATION FILE\n# Written by the Althyn installer.\nXKBMODEL=\"{}\"\nXKBLAYOUT=\"{}\"\nXKBVARIANT=\"{}\"\nXKBOPTIONS=\"{}\"\n\nBACKSPACE=\"guess\"\n",
        kb.model, kb.layout, kb.variant, kb.options
    )
}

pub fn hosts_file(hostname: &str) -> String {
    format!("127.0.0.1\tlocalhost\n127.0.1.1\t{hostname}\n\n# The following lines are desirable for IPv6 capable hosts\n::1\tlocalhost ip6-localhost ip6-loopback\nff02::1\tip6-allnodes\nff02::2\tip6-allrouters\n")
}

/// Parse rsync `--info=progress2` output: "  1,234,567  42%  10.00MB/s ..." -> 42.0
pub fn parse_rsync_percent(line: &str) -> Option<f32> {
    let tok = line.split_whitespace().find(|t| t.ends_with('%'))?;
    tok.trim_end_matches('%').parse::<f32>().ok()
}

/// fstab line for one mount.
pub fn fstab_line(uuid: &str, mountpoint: &str, fstype: &str, root: bool) -> String {
    let (opts, dump_pass) = match (mountpoint, fstype) {
        ("none", _) => ("sw".to_string(), "0\t0"),
        ("/boot/efi", _) => ("umask=0077".to_string(), "0\t1"),
        ("/", "ext4") | ("/", "ext3") | ("/", "ext2") => ("defaults,errors=remount-ro".to_string(), "0\t1"),
        (_, "ext4") | (_, "ext3") | (_, "ext2") => ("defaults".to_string(), if root { "0\t1" } else { "0\t2" }),
        (_, "btrfs") => ("defaults,noatime,compress=zstd:1".to_string(), "0\t0"),
        _ => ("defaults".to_string(), "0\t0"),
    };
    format!("UUID={uuid}\t{mountpoint}\t{fstype}\t{opts}\t{dump_pass}")
}

// ───────────────────────── shared apply helpers ─────────────────────────

pub fn apply_locale(rn: &Runner, t: &Target, locale: &str) -> Res<()> {
    let gen_path = "/etc/locale.gen";
    let mut c = t.read(gen_path);
    c = enable_locale(&c, locale);
    c = enable_locale(&c, "en_US.UTF-8");
    t.write(rn, gen_path, &c, 0o644)?;
    t.write(rn, "/etc/default/locale", &format!("LANG={locale}\n"), 0o644)?;
    if t.has_program("locale-gen") || rn.dry_run {
        t.exec(rn, "locale-gen", &[])?;
    } else {
        rn.log("  locale-gen is not installed in the target; locales not generated");
    }
    Ok(())
}

pub fn apply_timezone(rn: &Runner, t: &Target, tz: &str) -> Res<()> {
    let zone = if t.exists(&format!("/usr/share/zoneinfo/{tz}")) || rn.dry_run { tz } else { "UTC" };
    if zone != tz {
        rn.log(format!("  timezone {tz} not found in the target, using UTC"));
    }
    if rn.dry_run {
        rn.log(format!("[dry-run] ln -sf /usr/share/zoneinfo/{zone} /etc/localtime"));
    } else {
        let lt = t.path("/etc/localtime");
        let _ = std::fs::remove_file(&lt);
        if let Some(p) = lt.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        std::os::unix::fs::symlink(format!("/usr/share/zoneinfo/{zone}"), &lt).map_err(|e| format!("symlink /etc/localtime: {e}"))?;
    }
    t.write(rn, "/etc/timezone", &format!("{zone}\n"), 0o644)?;
    // Hardware clock in UTC.
    t.write(rn, "/etc/adjtime", "0.0 0 0.0\n0\nUTC\n", 0o644)?;
    Ok(())
}

/// Drop one app tile (`id`) from a Vamora homescreen `layout.json`.
pub fn remove_layout_tile(path: impl AsRef<Path>, id: &str) -> std::io::Result<()> {
    let path = path.as_ref();
    let mut v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path)?).map_err(std::io::Error::other)?;
    let pages = v.get_mut("pages").and_then(|p| p.as_array_mut());
    let Some(pages) = pages else { return Ok(()) };
    for pg in pages {
        if let Some(items) = pg.get_mut("items").and_then(|i| i.as_array_mut()) {
            items.retain(|it| it.get("id").and_then(|x| x.as_str()) != Some(id));
        }
    }
    std::fs::write(path, serde_json::to_string(&v).map_err(std::io::Error::other)?)
}

/// Patch Debian's GRUB scripts in the target so the menu entry says just
/// "VamoraOS" (10_linux normally appends " GNU/Linux" to GRUB_DISTRIBUTOR)
/// and the desktop-base colors are kept when GRUB_BACKGROUND is set.
pub fn patch_grub_scripts(t: &Target, rn: &Runner) -> Res<()> {
    const PATCHES: &[(&str, &str, &str)] = &[
        ("/etc/grub.d/10_linux", "Ubuntu|*GNU/Linux)", "Ubuntu|VamoraOS|*GNU/Linux)"),
        ("/etc/grub.d/20_linux_xen", "OS=\"${GRUB_DISTRIBUTOR} GNU/Linux\"", "OS=\"${GRUB_DISTRIBUTOR}\""),
        (
            "/etc/grub.d/05_debian_theme",
            "set_background_image \"${GRUB_BACKGROUND}\" || set_default_theme",
            "set_background_image \"${GRUB_BACKGROUND}\" \"${COLOR_NORMAL}\" \"${COLOR_HIGHLIGHT}\" || set_default_theme",
        ),
    ];
    for (path, old, new) in PATCHES {
        if !t.exists(path) {
            continue;
        }
        let content = t.read(path);
        if content.contains(old) && !content.contains(new) {
            t.write(rn, path, &content.replace(old, new), 0o755)?;
        }
    }
    Ok(())
}

pub fn apply_keyboard(rn: &Runner, t: &Target, kb: &Keyboard) -> Res<()> {
    t.write(rn, "/etc/default/keyboard", &keyboard_file(kb), 0o644)?;
    // VamoraSys is what Althyn reads. As root this writes the system default.
    if t.has_program("vamorasys") {
        for (k, v) in keyboard_settings(kb) {
            t.exec_soft(rn, "env", &["HOME=/root", "vamorasys", "settings", "set", k, &v]);
        }
    }
    Ok(())
}

/// Empty variant/options are written too: they must replace older values.
fn keyboard_settings(kb: &Keyboard) -> [(&'static str, String); 5] {
    [
        ("keyboard.layout", kb.layout.clone()),
        ("keyboard.layouts", xkb_layout_list(&kb.layout)),
        ("keyboard.variant", kb.variant.clone()),
        ("keyboard.options", kb.options.clone()),
        ("keyboard.model", kb.model.clone()),
    ]
}

pub fn apply_hostname(rn: &Runner, t: &Target, hostname: &str) -> Res<()> {
    t.write(rn, "/etc/hostname", &format!("{hostname}\n"), 0o644)?;
    t.write(rn, "/etc/hosts", &hosts_file(hostname), 0o644)
}

fn existing_groups(t: &Target) -> Vec<String> {
    let g = t.read("/etc/group");
    USER_GROUPS
        .iter()
        .filter(|name| g.lines().any(|l| l.split(':').next() == Some(**name)))
        .map(|s| s.to_string())
        .collect()
}

/// useradd + password + first-run marker (+ per-user VamoraSys keyboard setting).
pub fn create_user(rn: &Runner, t: &Target, u: &UserConfig, kb: &Keyboard, with_first_run_marker: bool) -> Res<()> {
    let groups = if rn.dry_run { USER_GROUPS.iter().map(|s| s.to_string()).collect() } else { existing_groups(t) };
    let g = groups.join(",");
    let mut args: Vec<&str> = vec!["-m", "-s", "/bin/bash"];
    let comment = if u.full_name.is_empty() { u.username.clone() } else { u.full_name.clone() };
    args.extend(["-c", &comment]);
    if !g.is_empty() {
        args.extend(["-G", &g]);
    }
    args.push(&u.username);
    t.exec(rn, "useradd", &args)?;
    t.exec_stdin(rn, "chpasswd", &[], &format!("{}:{}\n", u.username, u.password))?;
    if with_first_run_marker {
        // The session runner shows the first-run setup unless this marker exists.
        let dir = format!("/home/{}/.VamoraSys/althyn/runner", u.username);
        if rn.dry_run {
            rn.log(format!("[dry-run] mkdir -p {dir}; touch {dir}/first-run-done"));
        } else {
            std::fs::create_dir_all(t.path(&dir)).map_err(|e| format!("mkdir {dir}: {e}"))?;
            std::fs::write(t.path(&format!("{dir}/first-run-done")), "").map_err(|e| format!("marker: {e}"))?;
        }
        let owner = format!("{}:", u.username);
        let top = format!("/home/{}/.VamoraSys", u.username);
        t.exec(rn, "chown", &["-R", &owner, &top])?;
    }
    if t.has_program("vamorasys") {
        // runuser keeps root's HOME, so set it or the user never gets the values.
        let home = format!("HOME=/home/{}", u.username);
        for (k, v) in keyboard_settings(kb) {
            t.exec_soft(rn, "runuser", &["-u", &u.username, "--", "env", &home, "vamorasys", "settings", "set", k, &v]);
        }
    }
    Ok(())
}

/// Configure (or, with `user = None`, disable) display-manager autologin.
pub fn set_autologin(rn: &Runner, t: &Target, user: Option<&str>, session: &str) -> Res<()> {
    let gdm = t.has_program("gdm3") || t.exists("/etc/gdm3");
    let lightdm = t.has_program("lightdm");
    let sddm = t.has_program("sddm");
    if !(gdm || lightdm || sddm) && !rn.dry_run {
        rn.log("  warning: no known display manager (gdm3/lightdm/sddm) in the target; autologin not configured");
        return Ok(());
    }
    if gdm || (rn.dry_run && !lightdm && !sddm) {
        // The VamoraOS image sets autologin in /etc/gdm3/custom.conf AND in
        // /etc/gdm3/daemon.conf.d/*.conf (for the live user "user"); every file
        // that mentions it must be changed or the old value wins.
        let mut files: Vec<String> = vec![];
        for f in ["/etc/gdm3/daemon.conf", "/etc/gdm3/custom.conf"] {
            if t.exists(f) {
                files.push(f.to_string());
            }
        }
        if let Ok(rd) = std::fs::read_dir(t.path("/etc/gdm3/daemon.conf.d")) {
            let mut v: Vec<String> = rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".conf")).map(|n| format!("/etc/gdm3/daemon.conf.d/{n}")).collect();
            v.sort();
            files.extend(v);
        }
        if files.is_empty() {
            files.push("/etc/gdm3/custom.conf".to_string());
        }
        let primary = if files.iter().any(|f| f == "/etc/gdm3/daemon.conf") { "/etc/gdm3/daemon.conf".to_string() } else { files.iter().find(|f| f.as_str() == "/etc/gdm3/custom.conf").cloned().unwrap_or_else(|| files[0].clone()) };
        for path in &files {
            let cur = t.read(path);
            if *path != primary && !cur.contains("AutomaticLogin") {
                continue;
            }
            let mut c = ini_set(&cur, "daemon", "AutomaticLoginEnable", if user.is_some() { "true" } else { "false" });
            if let Some(u) = user {
                c = ini_set(&c, "daemon", "AutomaticLogin", u);
            } else if cur.contains("AutomaticLogin=") {
                c = ini_set(&c, "daemon", "AutomaticLogin", "");
            }
            t.write(rn, path, &c, 0o644)?;
        }
        if let Some(u) = user {
            t.write(rn, &format!("/var/lib/AccountsService/users/{u}"), &format!("[User]\nSession={session}\nXSession={session}\nSystemAccount=false\n"), 0o600)?;
        }
    }
    if lightdm {
        let path = "/etc/lightdm/lightdm.conf.d/50-althyn-autologin.conf";
        match user {
            Some(u) => t.write(rn, path, &format!("[Seat:*]\nautologin-user={u}\nautologin-session={session}\n"), 0o644)?,
            None => {
                if !rn.dry_run {
                    let _ = std::fs::remove_file(t.path(path));
                }
            }
        }
    }
    if sddm {
        let path = "/etc/sddm.conf.d/50-althyn-autologin.conf";
        match user {
            Some(u) => t.write(rn, path, &format!("[Autologin]\nUser={u}\nSession={session}.desktop\n"), 0o644)?,
            None => {
                if !rn.dry_run {
                    let _ = std::fs::remove_file(t.path(path));
                }
            }
        }
    }
    Ok(())
}

// ───────────────────────── the installer ─────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Job {
    Partition,
    Encrypt,
    Format,
    Mount,
    Unpack,
    MachineId,
    Fstab,
    Locale,
    Keyboard,
    Users,
    OemPrepare,
    Network,
    Packages,
    LiveCleanup,
    Initramfs,
    Bootloader,
    Verify,
    Finish,
}

impl Job {
    fn name(&self) -> &'static str {
        match self {
            Job::Partition => "Partitioning disk",
            Job::Encrypt => "Encrypting partitions",
            Job::Format => "Creating filesystems",
            Job::Mount => "Mounting partitions",
            Job::Unpack => "Copying system files",
            Job::MachineId => "Preparing machine identity",
            Job::Fstab => "Writing fstab",
            Job::Locale => "Setting language and timezone",
            Job::Keyboard => "Setting keyboard layout",
            Job::Users => "Creating user account",
            Job::OemPrepare => "Preparing first-boot setup",
            Job::Network => "Saving network settings",
            Job::Packages => "Installing additional packages",
            Job::LiveCleanup => "Removing live-session components",
            Job::Initramfs => "Building initramfs",
            Job::Bootloader => "Installing bootloader",
            Job::Verify => "Verifying the installed system",
            Job::Finish => "Finishing up",
        }
    }
    fn weight(&self) -> f32 {
        match self {
            Job::Partition => 3.0,
            Job::Encrypt => 4.0,
            Job::Format => 3.0,
            Job::Mount => 1.0,
            Job::Unpack => 55.0,
            Job::MachineId => 1.0,
            Job::Fstab => 1.0,
            Job::Locale => 3.0,
            Job::Keyboard => 1.0,
            Job::Users => 2.0,
            Job::OemPrepare => 2.0,
            Job::Network => 1.0,
            Job::Packages => 8.0,
            Job::LiveCleanup => 3.0,
            Job::Initramfs => 12.0,
            Job::Bootloader => 10.0,
            Job::Verify => 3.0,
            Job::Finish => 3.0,
        }
    }
}

pub struct Install {
    cfg: InstallConfig,
    facts: Facts,
    rn: Runner,
    em: Arc<Emitter>,
    plan: Plan,
    target: Target,
    /// Device node for each `plan.create` entry.
    devices: Vec<String>,
    /// Existing partition path -> current device node (paths shift after table edits).
    remap: std::collections::HashMap<String, String>,
    mounted: Vec<PathBuf>,
    squash_mount: Option<PathBuf>,
    binds: Vec<PathBuf>,
    base_dir: PathBuf,
    /// LUKS mappers opened by this run (closed on cleanup).
    opened: Vec<String>,
    /// Set as soon as anything on a disk has been written.
    disk_modified: bool,
    // progress
    total_weight: f32,
    done_weight: f32,
    cur_weight: f32,
}

fn jobs_for(cfg: &InstallConfig) -> Vec<Job> {
    if env_flag("ALTHYN_ONLY_PARTITION") {
        // test hook: only change the disk (partition + format), install nothing
        return vec![Job::Partition, Job::Format];
    }
    let mut v = vec![Job::Partition];
    if cfg.encryption.enabled {
        v.push(Job::Encrypt);
    }
    v.extend([Job::Format, Job::Mount, Job::Unpack, Job::MachineId, Job::Fstab, Job::Locale, Job::Keyboard]);
    v.push(if cfg.install_type == InstallType::Oem { Job::OemPrepare } else { Job::Users });
    v.extend([Job::Network, Job::Packages, Job::LiveCleanup, Job::Initramfs, Job::Bootloader, Job::Verify, Job::Finish]);
    v
}

/// Environment override for tests: allow loop devices / non-live hosts.
fn env_flag(name: &str) -> bool {
    std::env::var(name).map(|v| v == "1").unwrap_or(false)
}

/// Compute a partitioning plan for `cfg` against the real disks.
pub fn make_plan(rn: &Runner, cfg: &InstallConfig, facts: &Facts) -> Res<Plan> {
    make_plan_full(rn, cfg, facts).map(|(p, _)| p)
}

/// Plan plus the disks it was computed from (for validation).
pub fn make_plan_full(rn: &Runner, cfg: &InstallConfig, facts: &Facts) -> Res<(Plan, Vec<disks::Disk>)> {
    use super::config::Partitioning;
    let want_min = match &cfg.partitioning {
        Partitioning::Alongside { partition: Some(_), .. } => true,
        Partitioning::Manual { edit: Some(e), .. } => !e.resize.is_empty(),
        _ => false,
    };
    let disks = disks::list_disks(rn, env_flag("ALTHYN_ALLOW_LOOP"), want_min, None)?;
    let opts = layout::PlanOpts { swap: cfg.swap.clone(), root_fs: cfg.root_fs, home: cfg.home.clone(), encrypt: cfg.encryption.enabled };
    let plan = layout::plan_with(&cfg.partitioning, &opts, &disks, facts)?;
    Ok((plan, disks))
}

impl Install {
    pub fn new(cfg: InstallConfig, facts: Facts, rn: Runner, em: Arc<Emitter>, plan: Plan) -> Self {
        let base = PathBuf::from(format!("/tmp/althyn-install-{}", std::process::id()));
        let jobs = jobs_for(&cfg);
        let total: f32 = jobs.iter().map(|j| j.weight()).sum();
        Install {
            target: Target::new(base.join("root")),
            base_dir: base,
            opened: vec![],
            disk_modified: false,
            cfg,
            facts,
            rn,
            em,
            plan,
            devices: vec![],
            remap: Default::default(),
            mounted: vec![],
            squash_mount: None,
            binds: vec![],
            total_weight: total,
            done_weight: 0.0,
            cur_weight: 0.0,
        }
    }

    fn progress(&self, frac_of_job: f32) {
        let p = (self.done_weight + self.cur_weight * frac_of_job.clamp(0.0, 1.0)) / self.total_weight * 100.0;
        self.em.emit(&Event::Progress { percent: p.min(100.0) });
    }

    /// Run the whole queue. Always unmounts, even on error.
    pub fn run(mut self) -> Res<()> {
        let jobs = jobs_for(&self.cfg);
        let total = jobs.len();
        let mut result: Res<()> = Ok(());
        for (i, job) in jobs.iter().enumerate() {
            self.cur_weight = job.weight();
            self.em.emit(&Event::Step { index: i + 1, total, name: job.name().into(), percent: self.done_weight / self.total_weight * 100.0 });
            if let Err(e) = self.run_job(*job) {
                let msg = format!("{}: {}", job.name(), e);
                self.em.emit(&Event::Error { message: msg.clone() });
                let (stage, hint) = failure_hint(*job, self.disk_modified);
                self.em.emit(&Event::Failure { stage, disk_modified: self.disk_modified, hint });
                result = Err(msg);
                break;
            }
            self.done_weight += job.weight();
        }
        if result.is_err() {
            self.rn.log("Cleaning up after failure...");
            self.unmount_all();
        }
        if result.is_ok() {
            self.em.emit(&Event::Progress { percent: 100.0 });
            self.em.emit(&Event::Done { reboot_recommended: true });
        }
        result
    }

    fn run_job(&mut self, job: Job) -> Res<()> {
        match job {
            Job::Partition => self.partition(),
            Job::Encrypt => self.encrypt(),
            Job::Format => self.format(),
            Job::Mount => self.mount(),
            Job::Unpack => self.unpack(),
            Job::MachineId => self.machine_id(),
            Job::Fstab => self.fstab(),
            Job::Locale => {
                self.bind_chroot()?;
                apply_locale(&self.rn, &self.target, &self.cfg.locale)?;
                apply_timezone(&self.rn, &self.target, &self.cfg.timezone)
            }
            Job::Keyboard => apply_keyboard(&self.rn, &self.target, &self.cfg.keyboard),
            Job::Users => self.users(),
            Job::OemPrepare => self.oem_prepare(),
            Job::Network => self.network(),
            Job::Packages => self.packages(),
            Job::LiveCleanup => self.live_cleanup(),
            Job::Initramfs => self.initramfs(),
            Job::Bootloader => self.bootloader(),
            Job::Verify => self.verify(),
            Job::Finish => self.finish(),
        }
    }

    // ── partition ────────────────────────────────────────────────────────────

    fn ensure_unused(&self, disk: &str) -> Res<()> {
        let ds = disks::list_disks(&self.rn, env_flag("ALTHYN_ALLOW_LOOP"), false, Some(disk))?;
        let d = ds.first().ok_or_else(|| format!("disk {disk} disappeared"))?;
        if d.is_live_medium {
            return Err(format!("{disk} is the live medium"));
        }
        if d.in_use {
            return Err(format!("{disk} has mounted partitions or active swap"));
        }
        Ok(())
    }

    fn partition(&mut self) -> Res<()> {
        let plan = self.plan.clone();
        if let Some(disk) = &plan.disk {
            let ds = disks::list_disks(&self.rn, env_flag("ALTHYN_ALLOW_LOOP"), false, Some(disk))?;
            let d = ds.first().ok_or_else(|| format!("disk {disk} not found"))?.clone();
            self.ensure_unused(disk)?;
            self.disk_modified = true;
            let ls = d.logical_sector;
            let table = plan.new_table.clone().or(d.table.clone()).unwrap_or_else(|| "gpt".into());
            let before: Vec<u64> = d.partitions.iter().map(|p| p.start).collect();

            if let Some(label) = &plan.new_table {
                for p in &d.partitions {
                    self.rn.run_soft("wipefs", &["-a", &p.path]);
                }
                self.rn.run_soft("wipefs", &["-a", disk]);
                let label = if label == "msdos" { "dos" } else { label.as_str() };
                let script = layout::sfdisk_script(Some(label), &table, &plan.create, ls, self.facts.efi);
                self.rn.run_stdin("sfdisk", &["--wipe", "always", "--wipe-partitions", "always", disk], &script)?;
            } else {
                self.edit_existing(disk, ls)?;
                let script = layout::sfdisk_script(None, &table, &plan.create, ls, self.facts.efi);
                self.rn.run_stdin("sfdisk", &["--append", "--wipe", "always", "--wipe-partitions", "always", disk], &script)?;
            }
            self.rn.run_soft("udevadm", &["settle"]);
            self.rn.run_soft("partprobe", &[disk]);
            self.rn.run_soft("udevadm", &["settle"]);
            self.devices = self.resolve_devices(disk, &before)?;
            if !self.rn.dry_run && plan.new_table.is_none() {
                for k in &plan.extra.kept {
                    if let Ok((path, _)) = self.pnum(disk, k.start) {
                        self.remap.insert(k.path.clone(), path);
                    }
                }
            }
            self.edit_finish(disk)?;
        }
        self.progress(1.0);
        Ok(())
    }


    // ── partition editor operations ─────────────────────────────────────────

    /// Device path and number of the partition that starts at `start` (re-read from the
    /// disk every time: MBR logical partitions renumber when others are deleted).
    fn pnum(&self, disk: &str, start: u64) -> Res<(String, u32)> {
        if self.rn.dry_run {
            return Ok((format!("{disk}?"), 0));
        }
        for attempt in 0..12 {
            let ds = disks::list_disks(&self.rn, env_flag("ALTHYN_ALLOW_LOOP"), false, Some(disk))?;
            if let Some(p) = ds.first().and_then(|d| d.partitions.iter().find(|p| p.start == start)) {
                return Ok((p.path.clone(), p.number));
            }
            if attempt < 11 {
                std::thread::sleep(std::time::Duration::from_millis(300));
                self.rn.run_soft("partprobe", &[disk]);
                self.rn.run_soft("udevadm", &["settle"]);
            }
        }
        Err(format!("the partition at {} MiB is missing on {disk}", start >> 20))
    }

    fn reread(&self, disk: &str) {
        self.rn.run_soft("udevadm", &["settle"]);
        self.rn.run_soft("partprobe", &[disk]);
        self.rn.run_soft("udevadm", &["settle"]);
    }

    fn set_table(&self, disk: &str, num: u32, start: u64, size: u64, ls: u64) -> Res<()> {
        let script = format!("start={}, size={}\n", start / ls, size / ls);
        self.rn.run_stdin("sfdisk", &["--no-reread", "--no-tell-kernel", "-N", &num.to_string(), disk], &script)?;
        self.reread(disk);
        Ok(())
    }

    /// Mount read-write on a private directory, run `f`, always unmount.
    fn with_mount(&self, dev: &str, f: impl FnOnce(&str) -> Res<()>) -> Res<()> {
        let dir = self.base_dir.join("mnt-edit");
        if !self.rn.dry_run {
            std::fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
        }
        let d = dir.to_string_lossy().to_string();
        self.rn.run("mount", &[dev, &d])?;
        let r = f(&d);
        self.rn.run_soft("umount", &[&d]);
        r
    }

    fn fs_check(&self, dev: &str, fs: &str) -> Res<()> {
        let rn = &self.rn;
        match fs {
            "ext2" | "ext3" | "ext4" => {
                rn.query_any("e2fsck", &["-f", "-y", dev])?;
            }
            "ntfs" => {
                rn.run_soft("ntfsfix", &["-d", dev]);
            }
            "vfat" | "fat16" | "fat32" => {
                rn.query_any("fsck.vfat", &["-a", dev])?;
            }
            "btrfs" => {
                rn.run_soft("btrfs", &["check", "--readonly", dev]);
            }
            "xfs" => {
                rn.run_soft("xfs_repair", &["-n", dev]);
            }
            "exfat" => {
                rn.run_soft("fsck.exfat", &["-p", dev]);
            }
            _ => rn.log(format!("no checker for '{fs}' on {dev}; skipped")),
        }
        Ok(())
    }

    /// Make the filesystem smaller than `new_size` (the partition is shrunk afterwards).
    fn fs_shrink(&self, dev: &str, fs: &str, new_size: u64) -> Res<()> {
        let rn = &self.rn;
        let target = new_size.saturating_sub(8 << 20);
        match fs {
            "ext2" | "ext3" | "ext4" => {
                if !rn.dry_run {
                    rn.query_any("e2fsck", &["-f", "-y", dev])?;
                    let (ok, _, _) = rn.query_any("e2fsck", &["-f", "-n", dev])?;
                    if !ok {
                        return Err(format!("{dev} still has filesystem errors after e2fsck"));
                    }
                }
                rn.run("resize2fs", &[dev, &format!("{}K", target / 1024)])
            }
            "ntfs" => {
                rn.run("ntfsresize", &["--force", "--no-action", "--no-progress-bar", "-s", &target.to_string(), dev])?;
                rn.run("ntfsresize", &["--force", "--no-progress-bar", "-s", &target.to_string(), dev])
            }
            "btrfs" => self.with_mount(dev, |m| rn.run("btrfs", &["filesystem", "resize", &target.to_string(), m])),
            "" | "swap" => Ok(()),
            other => Err(format!("cannot shrink {other}")),
        }
    }

    /// Make the filesystem fill its (already resized) partition.
    fn fs_fill(&self, dev: &str, fs: &str) -> Res<()> {
        let rn = &self.rn;
        match fs {
            "ext2" | "ext3" | "ext4" => {
                rn.query_any("e2fsck", &["-f", "-y", dev])?;
                rn.run("resize2fs", &[dev])
            }
            "ntfs" => rn.run("ntfsresize", &["--force", "--no-progress-bar", dev]),
            "btrfs" => self.with_mount(dev, |m| rn.run("btrfs", &["filesystem", "resize", "max", m])),
            "xfs" => self.with_mount(dev, |m| rn.run("xfs_growfs", &[m])),
            "swap" => rn.run("mkswap", &["-f", dev]),
            _ => Ok(()),
        }
    }

    /// Byte copy between two device nodes (or two places on one), safe for overlapping ranges.
    fn copy_bytes(&self, src: &str, src_off: u64, dst: &str, dst_off: u64, len: u64) -> Res<()> {
        use std::os::unix::fs::FileExt;
        self.rn.log(format!("copy {} MiB: {src}+{} MiB -> {dst}+{} MiB", len >> 20, src_off >> 20, dst_off >> 20));
        if self.rn.dry_run || len == 0 {
            return Ok(());
        }
        let r = std::fs::File::open(src).map_err(|e| format!("open {src}: {e}"))?;
        let w = std::fs::OpenOptions::new().write(true).open(dst).map_err(|e| format!("open {dst}: {e}"))?;
        const CH: u64 = 8 << 20;
        let mut buf = vec![0u8; CH as usize];
        let backwards = src == dst && dst_off > src_off;
        let chunks = len.div_ceil(CH);
        for i in 0..chunks {
            let k = if backwards { chunks - 1 - i } else { i };
            let off = k * CH;
            let n = CH.min(len - off) as usize;
            r.read_exact_at(&mut buf[..n], src_off + off).map_err(|e| format!("read {src}: {e}"))?;
            w.write_all_at(&buf[..n], dst_off + off).map_err(|e| format!("write {dst}: {e}"))?;
            if i % 16 == 0 {
                self.progress(0.4 + 0.2 * (i as f32 / chunks as f32));
            }
        }
        w.sync_all().map_err(|e| format!("sync {dst}: {e}"))?;
        self.rn.run_soft("blockdev", &["--flushbufs", src]);
        self.rn.run_soft("blockdev", &["--flushbufs", dst]);
        Ok(())
    }

    fn set_label(&self, dev: &str, fs: &str, label: &str) -> Res<()> {
        let rn = &self.rn;
        match fs {
            "ext2" | "ext3" | "ext4" => rn.run("e2label", &[dev, label]),
            "ntfs" => rn.run("ntfslabel", &[dev, label]),
            "vfat" | "fat16" | "fat32" => rn.run("fatlabel", &[dev, label]),
            "btrfs" => rn.run("btrfs", &["filesystem", "label", dev, label]),
            "xfs" => rn.run("xfs_admin", &["-L", label, dev]),
            "swap" => rn.run("swaplabel", &["-L", label, dev]),
            "exfat" => rn.run("exfatlabel", &[dev, label]),
            "jfs" => rn.run("jfs_tune", &["-L", label, dev]),
            other => Err(format!("cannot change the label of a '{other}' filesystem")),
        }
    }

    fn new_uuid(&self, dev: &str, fs: &str) {
        let rn = &self.rn;
        match fs {
            "ext2" | "ext3" | "ext4" => {
                rn.run_soft("e2fsck", &["-f", "-y", dev]);
                rn.run_soft("tune2fs", &["-U", "random", dev]);
            }
            "xfs" => {
                rn.run_soft("xfs_admin", &["-U", "generate", dev]);
            }
            "btrfs" => {
                rn.run_soft("btrfstune", &["-u", dev]);
            }
            "ntfs" => {
                rn.run_soft("ntfslabel", &["--new-serial", dev]);
            }
            "swap" => {
                rn.run_soft("mkswap", &["-f", dev]);
            }
            _ => {}
        }
    }

    /// Delete, check, shrink, move, grow existing partitions (in that order).
    fn edit_existing(&mut self, disk: &str, ls: u64) -> Res<()> {
        let plan = self.plan.clone();
        let mut dels = plan.delete.clone();
        dels.sort_by_key(|p| std::cmp::Reverse(p.start)); // logical partitions before their extended one
        for pr in &dels {
            let (path, num) = self.pnum(disk, pr.start)?;
            self.rn.run_soft("wipefs", &["-a", &path]);
            self.rn.run("sfdisk", &["--delete", disk, &num.to_string()])?;
            self.reread(disk);
        }
        for c in &plan.extra.checks {
            let (path, _) = self.pnum(disk, c.start)?;
            let fs = self.rn.query("blkid", &["-s", "TYPE", "-o", "value", &path]).unwrap_or_default();
            self.fs_check(&path, fs.trim())?;
        }
        if let Some(sh) = &plan.shrink {
            self.shrink(disk, sh, ls)?;
        }
        let ops = plan.extra.resize.clone();
        // A: shrink in place (filesystem first, then the table entry)
        for r in ops.iter().filter(|r| r.new_size < r.old_size) {
            let (path, num) = self.pnum(disk, r.partition.start)?;
            self.fs_shrink(&path, &r.fstype, r.new_size)?;
            self.set_table(disk, num, r.partition.start, r.new_size, ls)?;
            if !matches!(r.fstype.as_str(), "btrfs" | "swap" | "") {
                self.fs_fill(&path, &r.fstype)?;
            } else if r.fstype == "btrfs" {
                self.fs_fill(&path, "btrfs")?;
            } else if r.fstype == "swap" {
                self.fs_fill(&path, "swap")?;
            }
        }
        // B: moves. Left-movers from the left, right-movers from the right, so the
        // destination is always free when the data is copied.
        let mut left: Vec<_> = ops.iter().filter(|r| r.new_start < r.partition.start).collect();
        left.sort_by_key(|r| r.new_start);
        let mut right: Vec<_> = ops.iter().filter(|r| r.new_start > r.partition.start).collect();
        right.sort_by_key(|r| std::cmp::Reverse(r.new_start));
        for r in left.into_iter().chain(right) {
            let cur = r.old_size.min(r.new_size);
            self.copy_bytes(disk, r.partition.start, disk, r.new_start, cur)?;
            let (_, num) = self.pnum(disk, r.partition.start)?;
            self.set_table(disk, num, r.new_start, cur, ls)?;
        }
        // C: grow (table entry first, then the filesystem)
        for r in ops.iter().filter(|r| r.new_size > r.old_size) {
            let (path, num) = self.pnum(disk, r.new_start)?;
            self.set_table(disk, num, r.new_start, r.new_size, ls)?;
            let path = if self.rn.dry_run { path } else { self.pnum(disk, r.new_start)?.0 };
            self.fs_fill(&path, &r.fstype)?;
        }
        Ok(())
    }

    /// After the new partitions exist: pasted copies, labels, flags.
    fn edit_finish(&mut self, disk: &str) -> Res<()> {
        let plan = self.plan.clone();
        for (i, np) in plan.create.iter().enumerate() {
            if let Some(src) = &np.copy_of {
                let (spath, _) = self.pnum(disk, src.start)?;
                let dst = self.devices.get(i).cloned().unwrap_or_default();
                let len = sys_size(&spath);
                self.copy_bytes(&spath, 0, &dst, 0, len)?;
                self.reread(disk);
                let fs = self.rn.query("blkid", &["-s", "TYPE", "-o", "value", &dst]).unwrap_or_default();
                let fs = fs.trim().to_string();
                if np.size > len {
                    self.fs_fill(&dst, &fs)?;
                }
                self.new_uuid(&dst, &fs);
            }
            if let Some(l) = &np.label {
                if np.copy_of.is_some() && !l.is_empty() {
                    let dst = self.devices.get(i).cloned().unwrap_or_default();
                    let fs = self.rn.query("blkid", &["-s", "TYPE", "-o", "value", &dst]).unwrap_or_default();
                    self.set_label(&dst, fs.trim(), l)?;
                }
            }
            for f in &np.flags {
                let (_, num) = self.pnum(disk, np.start)?;
                self.rn.run("parted", &["-s", disk, "set", &num.to_string(), f, "on"])?;
            }
        }
        for l in &plan.extra.labels {
            if let Src::Existing(p) = &l.target {
                let dev = self.remap.get(p).cloned().unwrap_or_else(|| p.clone());
                self.set_label(&dev, &l.fstype, &l.label)?;
            }
        }
        for f in &plan.extra.flags {
            if let Src::Existing(p) = &f.target {
                let start = plan.extra.kept.iter().find(|k| &k.path == p).map(|k| k.start).unwrap_or(0);
                let (_, num) = self.pnum(disk, start)?;
                self.rn.run("parted", &["-s", disk, "set", &num.to_string(), &f.flag, if f.on { "on" } else { "off" }])?;
            }
        }
        self.reread(disk);
        Ok(())
    }

    fn shrink(&self, disk: &str, sh: &layout::Shrink, ls: u64) -> Res<()> {
        let rn = &self.rn;
        let fs_target = sh.new_size.saturating_sub(8 << 20);
        match sh.fstype.as_str() {
            "ext2" | "ext3" | "ext4" => {
                if !rn.dry_run {
                    let (_, _, _) = rn.query_any("e2fsck", &["-f", "-y", &sh.partition])?; // exit 1 = errors corrected
                    let (ok, _, _) = rn.query_any("e2fsck", &["-f", "-n", &sh.partition])?;
                    if !ok {
                        return Err(format!("{} still has filesystem errors after e2fsck", sh.partition));
                    }
                }
                rn.run("resize2fs", &[&sh.partition, &format!("{}K", fs_target / 1024)])?;
            }
            "ntfs" => {
                rn.run("ntfsresize", &["--force", "--no-action", "--no-progress-bar", "-s", &fs_target.to_string(), &sh.partition])?;
                rn.run("ntfsresize", &["--force", "--no-progress-bar", "-s", &fs_target.to_string(), &sh.partition])?;
            }
            other => return Err(format!("cannot shrink {other}")),
        }
        let script = format!("start={}, size={}\n", sh.start / ls, sh.new_size / ls);
        rn.run_stdin("sfdisk", &["--no-reread", "--no-tell-kernel", "-N", &sh.number.to_string(), disk], &script)?;
        rn.run_soft("udevadm", &["settle"]);
        rn.run_soft("partprobe", &[disk]);
        if matches!(sh.fstype.as_str(), "ext2" | "ext3" | "ext4") {
            // Grow the filesystem back to fill the (slightly larger) partition.
            rn.run("resize2fs", &[&sh.partition])?;
        }
        if sh.fstype == "ntfs" {
            // Grow NTFS to exactly the new partition size so its backup boot sector
            // sits in the partition's last sector; otherwise Windows runs a repair.
            rn.run("ntfsresize", &["--force", "--no-progress-bar", &sh.partition])?;
        }
        Ok(())
    }

    /// Map every planned partition to its device node by start offset.
    fn resolve_devices(&self, disk: &str, before: &[u64]) -> Res<Vec<String>> {
        if self.rn.dry_run {
            let mut n = before.len() as u32;
            return Ok(self
                .plan
                .create
                .iter()
                .map(|_| {
                    n += 1;
                    partition_path(disk, n)
                })
                .collect());
        }
        // The kernel may need a moment to publish the new nodes.
        for attempt in 0..10 {
            let ds = disks::list_disks(&self.rn, env_flag("ALTHYN_ALLOW_LOOP"), false, Some(disk))?;
            let d = ds.first().ok_or("disk vanished after partitioning")?;
            let mut out = Vec::new();
            for np in &self.plan.create {
                match d.partitions.iter().find(|p| p.start == np.start) {
                    Some(p) => out.push(p.path.clone()),
                    None => break,
                }
            }
            if out.len() == self.plan.create.len() {
                return Ok(out);
            }
            if attempt < 9 {
                std::thread::sleep(std::time::Duration::from_millis(500));
                self.rn.run_soft("partprobe", &[disk]);
                self.rn.run_soft("udevadm", &["settle"]);
            }
        }
        Err("new partitions did not show up after partitioning".into())
    }

    /// Device that carries the filesystem: the LUKS mapper for encrypted entries.
    fn fs_device(&self, e: &layout::Entry) -> String {
        match &e.crypt {
            Some(name) => format!("/dev/mapper/{name}"),
            None => self.device_of(&e.src),
        }
    }

    fn key_path(&self, name: &str) -> PathBuf {
        self.base_dir.join("keys").join(format!("{name}.key"))
    }

    // ── encrypt ──────────────────────────────────────────────────────────────

    fn encrypt(&mut self) -> Res<()> {
        let entries = self.plan.entries.clone();
        let todo: Vec<&layout::Entry> = entries.iter().filter(|e| e.crypt.is_some()).collect();
        if !self.rn.dry_run {
            let dir = self.base_dir.join("keys");
            std::fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        let n = todo.len().max(1) as f32;
        for (i, e) in todo.iter().enumerate() {
            let name = e.crypt.clone().unwrap();
            let raw = self.device_of(&e.src);
            self.rn.run_soft("wipefs", &["-a", &raw]);
            if e.mountpoint.as_deref() == Some("/") {
                // The one passphrase protects the root container.
                let pass = self.cfg.encryption.passphrase.clone();
                self.rn.run_stdin("cryptsetup", &["luksFormat", "--type", "luks2", "--batch-mode", "--key-file=-", &raw], &pass)?;
                self.rn.run_stdin("cryptsetup", &["open", "--key-file=-", &raw, &name], &pass)?;
            } else {
                let kp = self.key_path(&name);
                if !self.rn.dry_run {
                    write_keyfile(&kp)?;
                }
                let k = kp.to_string_lossy().into_owned();
                self.rn.run("cryptsetup", &["luksFormat", "--type", "luks2", "--batch-mode", "--key-file", &k, &raw])?;
                self.rn.run("cryptsetup", &["open", "--key-file", &k, &raw, &name])?;
            }
            self.opened.push(name);
            self.progress((i + 1) as f32 / n);
        }
        Ok(())
    }

    fn device_of(&self, src: &Src) -> String {
        match src {
            Src::New(i) => self.devices.get(*i).cloned().unwrap_or_default(),
            Src::Existing(d) => self.remap.get(d).cloned().unwrap_or_else(|| d.clone()),
        }
    }

    // ── format ───────────────────────────────────────────────────────────────

    fn format(&mut self) -> Res<()> {
        let entries = self.plan.entries.clone();
        let todo: Vec<_> = entries.iter().filter(|e| e.format).collect();
        if !todo.is_empty() {
            self.disk_modified = true;
        }
        let n = todo.len().max(1) as f32;
        for (i, e) in todo.iter().enumerate() {
            let dev = self.fs_device(e);
            let fs = e.fs.unwrap_or(FsType::Ext4);
            let default_label = match (e.mountpoint.as_deref(), fs) {
                (Some("/boot/efi"), _) => "EFI",
                (_, FsType::Swap) => "swap",
                (Some("/"), _) => "Althyn",
                (Some("/home"), _) => "home",
                (Some("/boot"), _) => "boot",
                _ => "data",
            };
            let label = e.label.as_deref().filter(|l| !l.is_empty()).unwrap_or(default_label);
            if matches!(e.src, Src::Existing(_)) || e.crypt.is_some() {
                self.rn.run_soft("wipefs", &["-a", &dev]);
            }
            let (prog, args) = fs.mkfs(&dev, label);
            let a: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            self.rn.run(&prog, &a)?;
            self.progress((i + 1) as f32 / n);
        }
        self.rn.run_soft("udevadm", &["settle"]);
        Ok(())
    }

    // ── mount ────────────────────────────────────────────────────────────────

    fn mount(&mut self) -> Res<()> {
        if !self.rn.dry_run {
            std::fs::create_dir_all(&self.target.root).map_err(|e| format!("mkdir {}: {e}", self.target.root.display()))?;
        }
        let mut mounts: Vec<(String, String, Option<FsType>, String)> = self
            .plan
            .entries
            .iter()
            .filter_map(|e| match e.mountpoint.as_deref() {
                Some(m) if m != "swap" => Some((m.to_string(), self.fs_device(e), e.fs, e.existing_fstype.clone())),
                _ => None,
            })
            .collect();
        mounts.sort_by_key(|(m, ..)| if m == "/" { 0 } else { m.split('/').filter(|c| !c.is_empty()).count() });
        for (mp, dev, _fs, _ex) in mounts {
            let dest = self.target.path(&mp);
            if !self.rn.dry_run {
                std::fs::create_dir_all(&dest).map_err(|e| format!("mkdir {}: {e}", dest.display()))?;
            }
            let d = dest.to_string_lossy().into_owned();
            if mp == "/boot/efi" {
                self.rn.run("mount", &["-o", "umask=0077", &dev, &d])?;
            } else {
                self.rn.run("mount", &[&dev, &d])?;
            }
            self.mounted.push(dest);
        }
        Ok(())
    }

    // ── unpackfs ─────────────────────────────────────────────────────────────

    fn find_source(&mut self) -> Res<PathBuf> {
        // ALTHYN_SOURCE: test/demo override of the system image (squashfs file or directory).
        if let Some(s) = self.cfg.source.clone().or_else(|| std::env::var("ALTHYN_SOURCE").ok()) {
            return self.source_from_path(Path::new(&s));
        }
        for d in ["/run/live/rootfs", "/usr/lib/live/mount/rootfs", "/lib/live/mount/rootfs"] {
            if let Ok(rd) = std::fs::read_dir(d) {
                let mut names: Vec<_> = rd.flatten().map(|e| e.path()).collect();
                names.sort();
                if let Some(p) = names.iter().find(|p| p.file_name().map(|n| n == "filesystem.squashfs").unwrap_or(false)).or(names.first()) {
                    self.rn.log(format!("  using the already mounted live image {}", p.display()));
                    return Ok(p.clone());
                }
            }
        }
        for f in [
            "/run/live/medium/live/filesystem.squashfs",
            "/usr/lib/live/mount/medium/live/filesystem.squashfs",
            "/lib/live/mount/medium/live/filesystem.squashfs",
            "/cdrom/live/filesystem.squashfs",
        ] {
            if Path::new(f).is_file() {
                return self.source_from_path(Path::new(f));
            }
        }
        Err("cannot find the system image (filesystem.squashfs); is this a live session?".into())
    }

    fn source_from_path(&mut self, p: &Path) -> Res<PathBuf> {
        if p.is_dir() {
            return Ok(p.to_path_buf());
        }
        if p.is_file() {
            let mp = self.base_dir.join("squashfs");
            if !self.rn.dry_run {
                std::fs::create_dir_all(&mp).map_err(|e| format!("mkdir {}: {e}", mp.display()))?;
            }
            let m = mp.to_string_lossy().into_owned();
            self.rn.run("mount", &["-t", "squashfs", "-o", "ro,loop", &p.to_string_lossy(), &m])?;
            self.squash_mount = Some(mp.clone());
            return Ok(mp);
        }
        Err(format!("system image {} not found", p.display()))
    }

    fn unpack(&mut self) -> Res<()> {
        let src = self.find_source()?;
        let mut s = src.to_string_lossy().into_owned();
        if !s.ends_with('/') {
            s.push('/');
        }
        let mut d = self.target.root.to_string_lossy().into_owned();
        if !d.ends_with('/') {
            d.push('/');
        }
        let args = vec![
            "-aHAXS", "--numeric-ids", "--no-inc-recursive", "--info=progress2",
            "--exclude=/proc/*", "--exclude=/sys/*", "--exclude=/dev/*", "--exclude=/run/*", "--exclude=/tmp/*",
            "--exclude=/lost+found", "--exclude=/etc/fstab", "--exclude=/etc/machine-id", "--exclude=/swapfile",
            &s, &d,
        ];
        let weight_frac = |p: f32| p / 100.0;
        let me: &Install = self;
        me.rn.run_streaming("rsync", &args, |line| {
            if let Some(p) = parse_rsync_percent(line) {
                me.progress(weight_frac(p));
            }
        })?;
        // Empty mount points the rsync excluded.
        if !self.rn.dry_run {
            for dir in ["proc", "sys", "dev", "run", "tmp", "mnt", "media"] {
                let p = self.target.path(&format!("/{dir}"));
                std::fs::create_dir_all(&p).map_err(|e| format!("mkdir {}: {e}", p.display()))?;
            }
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(self.target.path("/tmp"), std::fs::Permissions::from_mode(0o1777));
            if !self.target.exists("/usr") || !self.target.exists("/etc") {
                return Err("the copied system looks empty (no /usr or /etc)".into());
            }
            // Is everything the installer relies on (kernel, GRUB, Althyn, VamoraSys...) really there?
            let rep = validate::check_image(&self.target.root, &self.cfg, &self.plan, &self.facts);
            for w in &rep.warnings {
                if !w.contains("components list") {
                    self.em.emit(&Event::Warn { message: w.clone() });
                }
            }
            if !rep.errors.is_empty() {
                return Err(format!("the system image is incomplete: {}", rep.errors.join("; ")));
            }
        }
        if let Some(mp) = self.squash_mount.take() {
            self.rn.run_soft("umount", &[&mp.to_string_lossy()]);
        }
        Ok(())
    }

    // ── chroot environment ───────────────────────────────────────────────────

    fn bind_chroot(&mut self) -> Res<()> {
        if !self.binds.is_empty() {
            return Ok(());
        }
        let mut list: Vec<(&str, String)> = vec![("/dev", "/dev".into()), ("/dev/pts", "/dev/pts".into()), ("/proc", "/proc".into()), ("/sys", "/sys".into()), ("/run", "/run".into())];
        if self.facts.efi && Path::new("/sys/firmware/efi/efivars").exists() {
            list.push(("/sys/firmware/efi/efivars", "/sys/firmware/efi/efivars".into()));
        }
        for (src, rel) in list {
            let dest = self.target.path(&rel);
            if !self.rn.dry_run {
                std::fs::create_dir_all(&dest).map_err(|e| format!("mkdir {}: {e}", dest.display()))?;
            }
            self.rn.run("mount", &["--bind", src, &dest.to_string_lossy()])?;
            self.binds.push(dest);
        }
        Ok(())
    }

    // ── small jobs ───────────────────────────────────────────────────────────

    fn machine_id(&mut self) -> Res<()> {
        let t = self.target.clone();
        // Empty machine-id: systemd generates a fresh one on first boot.
        t.write(&self.rn, "/etc/machine-id", "", 0o644)?;
        if !self.rn.dry_run {
            let _ = std::fs::remove_file(t.path("/var/lib/dbus/machine-id"));
            let _ = std::fs::create_dir_all(t.path("/var/lib/dbus"));
            let _ = std::os::unix::fs::symlink("/etc/machine-id", t.path("/var/lib/dbus/machine-id"));
            // New SSH host keys for every install (generated on first boot if sshd is present).
            if let Ok(rd) = std::fs::read_dir(t.path("/etc/ssh")) {
                for e in rd.flatten() {
                    if e.file_name().to_string_lossy().starts_with("ssh_host_") {
                        let _ = std::fs::remove_file(e.path());
                    }
                }
            }
        }
        Ok(())
    }

    fn uuid_of(&self, dev: &str) -> String {
        if self.rn.dry_run {
            return "DRY-RUN-UUID".into();
        }
        self.rn.query("blkid", &["-s", "UUID", "-o", "value", dev]).map(|s| s.trim().to_string()).unwrap_or_default()
    }

    fn fstab(&mut self) -> Res<()> {
        let mut lines = vec![
            "# /etc/fstab: static file system information.".to_string(),
            "# Written by the Althyn installer. Use 'blkid' to print the universally unique identifier for a device.".to_string(),
            "# <file system>\t<mount point>\t<type>\t<options>\t<dump>\t<pass>".to_string(),
        ];
        let mut ents: Vec<_> = self.plan.entries.iter().filter(|e| e.mountpoint.is_some()).collect();
        ents.sort_by_key(|e| match e.mountpoint.as_deref() {
            Some("/") => (0, 0),
            Some("swap") => (2, 0),
            Some(m) => (1, m.matches('/').count()),
            None => (3, 0),
        });
        for e in ents {
            let dev = self.fs_device(e);
            let uuid = self.uuid_of(&dev);
            if uuid.is_empty() {
                return Err(format!("cannot read the UUID of {dev}"));
            }
            let mp = e.mountpoint.as_deref().unwrap();
            let fstype = match e.fs {
                Some(f) => f.name().to_string(),
                None if e.existing_fstype.is_empty() => "auto".into(),
                None if e.existing_fstype.starts_with("ntfs") => "auto".into(),
                None => e.existing_fstype.clone(),
            };
            if mp == "swap" {
                lines.push(fstab_line(&uuid, "none", "swap", false));
            } else {
                lines.push(fstab_line(&uuid, mp, &fstype, mp == "/"));
            }
        }
        let mut c = lines.join("\n");
        c.push('\n');
        self.target.write(&self.rn, "/etc/fstab", &c, 0o644)?;
        self.crypttab()
    }

    /// /etc/crypttab + key files for the containers that are not the root.
    fn crypttab(&mut self) -> Res<()> {
        let crypts: Vec<layout::Entry> = self.plan.entries.iter().filter(|e| e.crypt.is_some()).cloned().collect();
        if crypts.is_empty() {
            return Ok(());
        }
        let mut lines = vec!["# <target name>\t<source device>\t<key file>\t<options>".to_string()];
        for e in &crypts {
            let name = e.crypt.clone().unwrap();
            let raw = self.device_of(&e.src);
            let uuid = self.uuid_of(&raw);
            if uuid.is_empty() {
                return Err(format!("cannot read the LUKS UUID of {raw}"));
            }
            let key = if e.mountpoint.as_deref() == Some("/") {
                "none".to_string()
            } else {
                let kt = format!("/etc/luks-keys/{name}.key");
                if !self.rn.dry_run {
                    let dir = self.target.path("/etc/luks-keys");
                    std::fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
                    std::fs::copy(self.key_path(&name), self.target.path(&kt)).map_err(|e| format!("copy key file: {e}"))?;
                    let _ = std::fs::set_permissions(self.target.path(&kt), std::fs::Permissions::from_mode(0o400));
                }
                kt
            };
            lines.push(format!("{name}\tUUID={uuid}\t{key}\tluks,discard"));
        }
        let mut c = lines.join("\n");
        c.push('\n');
        self.target.write(&self.rn, "/etc/crypttab", &c, 0o600)
    }

    fn users(&mut self) -> Res<()> {
        let u = self.cfg.user.clone().ok_or("no user account in the configuration")?;
        apply_hostname(&self.rn, &self.target, &self.cfg.hostname)?;
        create_user(&self.rn, &self.target, &u, &self.cfg.keyboard, true)?;
        // Debian style: root login is disabled, the user administers through sudo.
        self.target.exec_soft(&self.rn, "passwd", &["-l", "root"]);
        if u.autologin {
            set_autologin(&self.rn, &self.target, Some(&u.username), &self.cfg.session)?;
        }
        Ok(())
    }

    fn oem_prepare(&mut self) -> Res<()> {
        let t = self.target.clone();
        apply_hostname(&self.rn, &t, &self.cfg.hostname)?;
        let groups = if self.rn.dry_run { USER_GROUPS.iter().map(|s| s.to_string()).collect() } else { existing_groups(&t) };
        let g = groups.join(",");
        let mut args: Vec<&str> = vec!["-m", "-s", "/bin/bash", "-c", "Althyn first-boot setup"];
        if !g.is_empty() {
            args.extend(["-G", &g]);
        }
        args.push(OEM_USER);
        t.exec(&self.rn, "useradd", &args)?;
        t.exec_soft(&self.rn, "passwd", &["-l", OEM_USER]);
        t.exec_soft(&self.rn, "passwd", &["-l", "root"]);
        t.write(&self.rn, "/etc/sudoers.d/90-althyn-oem", &format!("{OEM_USER} ALL=(ALL) NOPASSWD: ALL\n"), 0o440)?;
        let info = serde_json::json!({ "session": self.cfg.session, "locale": self.cfg.locale, "timezone": self.cfg.timezone, "hostname": self.cfg.hostname });
        t.write(&self.rn, sys::OEM_MARKER, &format!("{info}\n"), 0o644)?;
        set_autologin(&self.rn, &t, Some(OEM_USER), &self.cfg.session)
    }

    fn network(&mut self) -> Res<()> {
        if self.cfg.network.persist_connections {
            let n = network::persist_connections(&self.rn, &self.target)?;
            self.rn.log(format!("  copied {n} saved network connection(s)"));
        }
        Ok(())
    }

    fn packages(&mut self) -> Res<()> {
        let wanted = packages::expand(&self.cfg.packages)?;
        let hw = hardware::detect(&self.facts);
        let auto = packages::automatic(&self.cfg, &hw);
        if wanted.is_empty() && auto.is_empty() {
            self.progress(1.0);
            return Ok(());
        }
        self.bind_chroot()?;
        let out = packages::install_packages(&self.rn, &self.em, &self.target, &self.cfg, &wanted, &auto)?;
        self.rn.log(format!("  packages installed: {}", if out.installed.is_empty() { "none".into() } else { out.installed.join(" ") }));
        packages::apply_advanced(&self.rn, &self.target, &self.cfg)
    }

    fn verify(&mut self) -> Res<()> {
        if self.rn.dry_run {
            self.rn.log("[dry-run] skipping verification of the installed system");
            return Ok(());
        }
        let mut ids: Vec<String> = vec![];
        if let Some(e) = self.plan.entries.iter().find(|e| e.mountpoint.as_deref() == Some("/")) {
            let dev = self.fs_device(e);
            ids.push(self.uuid_of(&dev));
            ids.push(dev);
        }
        let rep = verify::verify_target(&self.rn, &self.target, &self.cfg, &self.plan, &ids);
        for w in &rep.warnings {
            self.em.emit(&Event::Warn { message: w.clone() });
        }
        if rep.errors.is_empty() {
            self.rn.log("verification: the installed system looks bootable");
            Ok(())
        } else {
            Err(format!("the installed system failed verification: {}", rep.errors.join("; ")))
        }
    }

    fn live_cleanup(&mut self) -> Res<()> {
        let t = self.target.clone();
        if t.has_program("dpkg-query") || self.rn.dry_run {
            let mut args = vec!["-W", "-f=${Package} ${Status}\\n"];
            args.extend(LIVE_PACKAGES.iter());
            let out = if self.rn.dry_run {
                String::new()
            } else {
                let mut a: Vec<String> = vec![t.root.to_string_lossy().into_owned(), "dpkg-query".into()];
                a.extend(args.iter().map(|s| s.to_string()));
                let a: Vec<&str> = a.iter().map(|s| s.as_str()).collect();
                // dpkg-query exits 1 when some names are unknown; we only want stdout.
                self.rn.query_any("chroot", &a).map(|(_, o, _)| o).unwrap_or_default()
            };
            let installed: Vec<String> = out
                .lines()
                .filter(|l| l.contains("install ok installed"))
                .filter_map(|l| l.split_whitespace().next().map(|s| s.to_string()))
                .collect();
            if !installed.is_empty() {
                let mut a: Vec<&str> = vec!["--purge", "--force-depends"];
                a.extend(installed.iter().map(|s| s.as_str()));
                t.exec_soft(&self.rn, "dpkg", &a);
            } else if self.rn.dry_run {
                self.rn.log(format!("[dry-run] dpkg --purge {}", LIVE_PACKAGES.join(" ")));
            }
        }
        if !self.rn.dry_run {
            for f in ["/etc/sudoers.d/live"] {
                let _ = std::fs::remove_file(t.path(f));
            }
            // Live-only installer launchers and the old installer binary. The
            // setup app itself stays: the OEM first boot still runs it.
            for f in LIVE_ONLY_FILES {
                let _ = std::fs::remove_file(t.path(f));
            }
            for skel in ["/etc/skel/.VamoraSys/althyn/homescreen/layout.json"] {
                let _ = remove_layout_tile(t.path(skel), "install.desktop");
            }
            // Homes created earlier by the users/oem-prepare jobs (copied from
            // /etc/skel before the entries above were removed).
            if let Ok(rd) = std::fs::read_dir(t.path("/home")) {
                for home in rd.flatten() {
                    for rel in [
                        "Desktop/install.desktop",
                        "Desktop/.favorites/install.desktop",
                        ".VamoraSys/althyn/dock/contents/app.vamora.install.desktop",
                    ] {
                        let _ = std::fs::remove_file(home.path().join(rel));
                    }
                    let _ = remove_layout_tile(home.path().join(".VamoraSys/althyn/homescreen/layout.json"), "install.desktop");
                }
            }
            let _ = std::fs::remove_dir_all(t.path("/etc/live"));
        } else {
            self.rn.log(format!("[dry-run] remove {}", LIVE_ONLY_FILES.join(" ")));
        }
        Ok(())
    }

    fn initramfs(&mut self) -> Res<()> {
        self.bind_chroot()?;
        let t = self.target.clone();
        // Explicit resume device: inside a chroot /proc/swaps would be the live system's.
        // (Encrypted swap is opened late with a key file, so it cannot be the resume device.)
        let swap = self.plan.entries.iter().find(|e| e.mountpoint.as_deref() == Some("swap") && e.crypt.is_none()).map(|e| self.device_of(&e.src));
        let resume = match swap {
            Some(dev) => format!("RESUME=UUID={}\n", self.uuid_of(&dev)),
            None => "RESUME=none\n".into(),
        };
        t.write(&self.rn, "/etc/initramfs-tools/conf.d/resume", &resume, 0o644)?;
        self.progress(0.1);
        t.exec(&self.rn, "update-initramfs", &["-u", "-k", "all"])
    }

    fn bootloader(&mut self) -> Res<()> {
        self.bind_chroot()?;
        let t = self.target.clone();
        let rn = self.rn.clone();
        if !t.has_program("grub-install") && !rn.dry_run {
            return Err("GRUB is not installed in the system image (add grub-efi-amd64 / grub-efi-arm64 and grub-pc to the live image)".into());
        }
        // /etc/default/grub is normally created by the Debian installer, which a
        // live image never runs. Without it `update-grub` writes a kernel line
        // with no `quiet splash`, so the installed system boots to a text
        // console instead of the Plymouth boot animation. Create it from the
        // packaged template when missing, and make sure `splash` is requested
        // whenever Plymouth is installed.
        let gd = "/etc/default/grub";
        let mut c = if t.exists(gd) {
            t.read(gd)
        } else if t.exists("/usr/share/grub/default/grub") {
            t.read("/usr/share/grub/default/grub")
        } else {
            DEFAULT_GRUB.to_string()
        };
        let plymouth = t.exists("/usr/bin/plymouth") || t.exists("/usr/share/plymouth/themes/vamora/vamora.plymouth");
        let splash_disabled = c.contains("nosplash")
            || c.contains("plymouth.enable=0")
            || self.cfg.advanced.kernel_params.contains("nosplash")
            || self.cfg.advanced.kernel_params.contains("plymouth.enable=0");
        if plymouth && !splash_disabled {
            c = packages::append_cmdline(&c, "quiet splash");
        }
        if self.plan.other_os {
            c = set_shell_var(&c, "GRUB_DISABLE_OS_PROBER", "false");
        }
        // Brand the installed menu: `GRUB_DISTRIBUTOR` names the entry and a
        // set `GRUB_BACKGROUND` replaces desktop-base's Debian wallpaper.
        c = set_shell_var(&c, "GRUB_DISTRIBUTOR", "\"VamoraOS\"");
        let has_background = c.lines().any(|l| {
            let t = l.trim_start();
            !t.starts_with('#') && t.starts_with("GRUB_BACKGROUND=")
        });
        if !has_background && t.exists("/etc/VamoraSys/wallpapers/lock-sky.jpg") {
            c = set_shell_var(&c, "GRUB_BACKGROUND", "\"/etc/VamoraSys/wallpapers/lock-sky.jpg\"");
        }
        patch_grub_scripts(&t, &rn)?;
        if !self.cfg.advanced.kernel_params.trim().is_empty() {
            c = packages::append_cmdline(&c, &self.cfg.advanced.kernel_params);
        }
        if let Some(to) = self.cfg.advanced.grub_timeout {
            c = set_shell_var(&c, "GRUB_TIMEOUT", &to.to_string());
        }
        t.write(&rn, gd, &c, 0o644)?;
        match self.plan.boot.clone() {
            BootTarget::Efi => {
                let target = self.facts.grub_efi_target()?;
                if !t.exists(&format!("/usr/lib/grub/{target}")) && !rn.dry_run {
                    return Err(format!("the image lacks GRUB's {target} modules (install grub-efi-* packages)"));
                }
                let nvram = Path::new("/sys/firmware/efi/efivars").exists();
                if nvram {
                    // Our own stale entries (earlier installs) must not pile up in the firmware menu.
                    verify::remove_own_boot_entries(&rn);
                }
                let tflag = format!("--target={target}");
                let mut a = vec![tflag.as_str(), "--efi-directory=/boot/efi", "--bootloader-id=Althyn", "--recheck"];
                if !nvram {
                    a.push("--no-nvram");
                }
                let primary_ok = t.exec(&rn, "grub-install", &a).map(|_| true).unwrap_or_else(|e| {
                    rn.log(format!("  grub-install (NVRAM entry) failed: {e}"));
                    false
                });
                // Fallback path \EFI\BOOT\BOOT*.EFI. Never clobbered when other systems exist, unless the entry failed.
                if !primary_ok || !self.plan.other_os {
                    t.exec(&rn, "grub-install", &[&tflag, "--efi-directory=/boot/efi", "--removable", "--recheck"])?;
                }
            }
            BootTarget::Bios { disk } => {
                if !t.exists("/usr/lib/grub/i386-pc") && !rn.dry_run {
                    return Err("the image lacks GRUB's i386-pc modules (install grub-pc-bin)".into());
                }
                t.exec(&rn, "grub-install", &["--target=i386-pc", "--recheck", &disk])?;
            }
        }
        self.progress(0.7);
        t.exec(&rn, "update-grub", &[])
    }

    fn finish(&mut self) -> Res<()> {
        if !self.rn.dry_run {
            let dest = self.target.path("/var/log/installer");
            let _ = std::fs::create_dir_all(&dest);
            let _ = std::fs::copy(LOG_PATH, dest.join("althyn-installer.log"));
        }
        self.unmount_all();
        Ok(())
    }

    fn unmount_all(&mut self) {
        self.rn.run_soft("sync", &[]);
        let mut all: Vec<PathBuf> = Vec::new();
        all.extend(self.binds.drain(..).rev());
        if let Some(sq) = self.squash_mount.take() {
            all.push(sq);
        }
        all.extend(self.mounted.drain(..).rev());
        for m in all {
            let s = m.to_string_lossy().into_owned();
            if !self.rn.run_soft("umount", &[&s]) {
                self.rn.run_soft("umount", &["-l", &s]);
            }
        }
        for name in self.opened.drain(..).rev() {
            self.rn.run_soft("cryptsetup", &["close", &name]);
        }
        if !self.rn.dry_run {
            let _ = std::fs::remove_dir_all(self.base_dir.join("keys"));
            let _ = std::fs::remove_dir(self.target.root.clone());
            let _ = std::fs::remove_dir(self.base_dir.join("squashfs"));
            let _ = std::fs::remove_dir(&self.base_dir);
        }
    }
}

/// 512 random bytes, readable by the owner only.
fn write_keyfile(path: &Path) -> Res<()> {
    use std::io::{Read, Write};
    use std::os::unix::fs::OpenOptionsExt;
    let mut buf = [0u8; 512];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut buf)).map_err(|e| format!("random: {e}"))?;
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o400).open(path).map_err(|e| format!("key file {}: {e}", path.display()))?;
    f.write_all(&buf).map_err(|e| format!("key file: {e}"))
}

/// What state the machine is in after `job` failed, and what the person can do.
fn failure_hint(job: Job, disk_modified: bool) -> (String, String) {
    let stage = job.name().to_string();
    let hint = match job {
        _ if !disk_modified => "Nothing on your disks was changed. Fix the problem (see the log) and try again.".to_string(),
        Job::Partition | Job::Encrypt | Job::Format => format!(
            "The target disk was partly modified; disks you did not select were not touched. Go back and run the installation again, it starts from a clean state. Log: {LOG_PATH}"
        ),
        _ => format!(
            "The new system was only partly installed and everything was unmounted and closed again. Go back and try again; the target partitions are recreated. Log: {LOG_PATH}"
        ),
    };
    (stage, hint)
}

/// Release leftovers of an earlier install attempt that crashed or was killed:
/// mounts under /tmp/althyn-install-*, open `althyn-*` LUKS mappers, their
/// directories. Safe to run at any time (and at the start of every install).
pub fn cleanup_stale(rn: &Runner) -> usize {
    let mut n = 0;
    let mounts = std::fs::read_to_string("/proc/mounts").unwrap_or_default();
    let mut targets: Vec<String> = mounts
        .lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        .filter(|m| m.starts_with("/tmp/althyn-install-"))
        .map(|m| m.replace("\\040", " "))
        .collect();
    // deepest first
    targets.sort_by_key(|m| std::cmp::Reverse(m.matches('/').count()));
    for m in targets {
        if !rn.run_soft("umount", &[&m]) {
            rn.run_soft("umount", &["-l", &m]);
        }
        n += 1;
    }
    if let Ok(rd) = std::fs::read_dir("/dev/mapper") {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("althyn-") && rn.run_soft("cryptsetup", &["close", &name]) {
                n += 1;
            }
        }
    }
    if let Ok(rd) = std::fs::read_dir("/tmp") {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with("althyn-install-") {
                let _ = std::fs::remove_dir_all(e.path()); // only removes empty mount dirs + key files; mounts are gone
            }
        }
    }
    n
}

pub const LOG_PATH: &str = "/tmp/althyn-installer.log";

/// Entry point used by the `--run-install` helper mode. Emits an error event for
/// every failure (pre-flight or job), so callers need not.
pub fn run_install(cfg: InstallConfig, dry_run: bool, em: Arc<Emitter>) -> Res<()> {
    let rn = Runner::new(dry_run, em.clone());
    let pre = (|| -> Res<(Facts, Plan)> {
        cfg.validate().map_err(|e| e.join("; "))?;
        let facts = Facts::detect();
        if !dry_run {
            if !sys::is_live_session() && !env_flag("ALTHYN_ALLOW_NONLIVE") {
                return Err("refusing to install: this is not a live session".into());
            }
            if !is_root() {
                return Err("the installer must run as root".into());
            }
        }
        if !dry_run {
            let n = cleanup_stale(&rn);
            if n > 0 {
                rn.log(format!("released {n} leftover mount(s)/mapping(s) of an earlier attempt"));
            }
        }
        let (plan, disks) = make_plan_full(&rn, &cfg, &facts)?;
        for l in &plan.summary {
            rn.log(format!("plan: {l}"));
        }
        let hw = hardware::detect(&facts);
        let rep = validate::preflight(&cfg, &facts, &plan, &disks, &hw);
        for w in &rep.warnings {
            em.emit(&Event::Warn { message: w.clone() });
        }
        if !rep.errors.is_empty() {
            return Err(rep.errors.join("; "));
        }
        Ok((facts, plan))
    })();
    match pre {
        Ok((facts, plan)) => Install::new(cfg, facts, rn, em, plan).run(),
        Err(e) => {
            em.emit(&Event::Error { message: e.clone() });
            em.emit(&Event::Failure {
                stage: "Checking the installation".into(),
                disk_modified: false,
                hint: "Nothing on your disks was changed. Fix the problem and try again.".into(),
            });
            Err(e)
        }
    }
}

pub fn is_root() -> bool {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("Uid:")).map(|l| l.split_whitespace().nth(2) == Some("0")))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_gen_edit() {
        let c = "# en_US.UTF-8 UTF-8\n# fr_FR.UTF-8 UTF-8\n#fr_FR ISO-8859-1\n";
        let r = enable_locale(c, "fr_FR.UTF-8");
        assert!(r.contains("\nfr_FR.UTF-8 UTF-8\n"));
        assert!(r.contains("# en_US.UTF-8 UTF-8"));
        assert!(r.contains("#fr_FR ISO-8859-1"));
        let r = enable_locale("", "de_DE.utf8");
        assert_eq!(r, "de_DE.UTF-8 UTF-8\n");
        // idempotent
        assert_eq!(enable_locale(&r, "de_DE.UTF-8"), r);
    }

    #[test]
    fn grub_var() {
        let c = "GRUB_TIMEOUT=5\n#GRUB_DISABLE_OS_PROBER=true\n";
        assert_eq!(set_shell_var(c, "GRUB_DISABLE_OS_PROBER", "false"), "GRUB_TIMEOUT=5\nGRUB_DISABLE_OS_PROBER=false\n");
        assert!(set_shell_var("A=1\n", "B", "2").ends_with("B=2\n"));
    }

    #[test]
    fn grub_branding_scripts_are_patched() {
        let root = std::env::temp_dir().join(format!("althyn-grub-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("etc/grub.d")).unwrap();
        std::fs::write(root.join("etc/grub.d/10_linux"), "case ${GRUB_DISTRIBUTOR} in\n    Ubuntu|*GNU/Linux)\n").unwrap();
        std::fs::write(root.join("etc/grub.d/20_linux_xen"), "  OS=\"${GRUB_DISTRIBUTOR} GNU/Linux\"\n").unwrap();
        std::fs::write(root.join("etc/grub.d/05_debian_theme"), "\tset_background_image \"${GRUB_BACKGROUND}\" || set_default_theme\n").unwrap();
        let rn = Runner::new(false, Arc::new(Emitter::new(Box::new(std::io::sink()))));
        let t = Target::new(&root);
        patch_grub_scripts(&t, &rn).unwrap();
        let a = std::fs::read_to_string(root.join("etc/grub.d/10_linux")).unwrap();
        assert!(a.contains("Ubuntu|VamoraOS|*GNU/Linux)"), "{a}");
        let b = std::fs::read_to_string(root.join("etc/grub.d/20_linux_xen")).unwrap();
        assert!(b.contains("OS=\"${GRUB_DISTRIBUTOR}\""), "{b}");
        let c = std::fs::read_to_string(root.join("etc/grub.d/05_debian_theme")).unwrap();
        assert!(c.contains("\"${COLOR_NORMAL}\" \"${COLOR_HIGHLIGHT}\""), "{c}");
        // Idempotent.
        patch_grub_scripts(&t, &rn).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("etc/grub.d/10_linux")).unwrap(), a);
        assert_eq!(std::fs::read_to_string(root.join("etc/grub.d/05_debian_theme")).unwrap(), c);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rsync_progress() {
        assert_eq!(parse_rsync_percent("  1,234,567,890  42%   85.11MB/s    0:00:13 (xfr#10, to-chk=0/100)"), Some(42.0));
        assert_eq!(parse_rsync_percent("sending incremental file list"), None);
        assert_eq!(parse_rsync_percent("          0   0%    0.00kB/s    0:00:00"), Some(0.0));
    }

    #[test]
    fn fstab_lines() {
        assert_eq!(fstab_line("U1", "/", "ext4", true), "UUID=U1\t/\text4\tdefaults,errors=remount-ro\t0\t1");
        assert_eq!(fstab_line("U2", "/boot/efi", "vfat", false), "UUID=U2\t/boot/efi\tvfat\tumask=0077\t0\t1");
        assert_eq!(fstab_line("U3", "none", "swap", false), "UUID=U3\tnone\tswap\tsw\t0\t0");
        assert_eq!(fstab_line("U4", "/home", "ext4", false), "UUID=U4\t/home\text4\tdefaults\t0\t2");
        assert_eq!(fstab_line("U5", "/data", "btrfs", false), "UUID=U5\t/data\tbtrfs\tdefaults,noatime,compress=zstd:1\t0\t0");
    }

    #[test]
    fn keyboard_and_hosts() {
        let k = keyboard_file(&Keyboard { layout: "fr".into(), variant: "oss".into(), model: "pc105".into(), options: "grp:alt_shift_toggle".into() });
        assert!(k.contains("XKBLAYOUT=\"fr\"") && k.contains("XKBVARIANT=\"oss\"") && k.contains("grp:alt_shift_toggle"));
        assert!(hosts_file("box").contains("127.0.1.1\tbox"));
    }

    #[test]
    fn job_lists() {
        let mut c: InstallConfig = serde_json::from_str(r#"{"partitioning":{"mode":"erase","disk":"/dev/sda"}}"#).unwrap();
        assert!(jobs_for(&c).contains(&Job::Users));
        c.install_type = InstallType::Oem;
        let j = jobs_for(&c);
        assert!(j.contains(&Job::OemPrepare) && !j.contains(&Job::Users));
        assert_eq!(j.first(), Some(&Job::Partition));
        assert_eq!(j.last(), Some(&Job::Finish));
    }

    /// The VamoraOS image keeps autologin for the live user in two GDM files.
    #[test]
    fn autologin_rewrites_every_gdm_file() {
        let root = std::env::temp_dir().join(format!("althyn-gdm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("etc/gdm3/daemon.conf.d")).unwrap();
        std::fs::create_dir_all(root.join("usr/sbin")).unwrap();
        std::fs::write(root.join("usr/sbin/gdm3"), "").unwrap();
        std::fs::write(root.join("etc/gdm3/custom.conf"), "[daemon]\nDefaultSession=vamora.desktop\n").unwrap();
        std::fs::write(root.join("etc/gdm3/daemon.conf.d/custom.conf"), "[daemon]\nAutomaticLoginEnable=true\nAutomaticLogin=user\nWaylandEnable=false\n").unwrap();
        let rn = Runner::new(false, Arc::new(Emitter::new(Box::new(std::io::sink()))));
        let t = Target::new(&root);
        set_autologin(&rn, &t, None, "vamora").unwrap();
        let d = std::fs::read_to_string(root.join("etc/gdm3/daemon.conf.d/custom.conf")).unwrap();
        assert!(d.contains("AutomaticLoginEnable=false"), "{d}");
        assert!(!d.contains("AutomaticLogin=user"), "{d}");
        assert!(d.contains("WaylandEnable=false"));
        let c = std::fs::read_to_string(root.join("etc/gdm3/custom.conf")).unwrap();
        assert!(c.contains("DefaultSession=vamora.desktop") && c.contains("AutomaticLoginEnable=false"));
        set_autologin(&rn, &t, Some("anis"), "vamora").unwrap();
        let d = std::fs::read_to_string(root.join("etc/gdm3/daemon.conf.d/custom.conf")).unwrap();
        assert!(d.contains("AutomaticLoginEnable=true") && d.contains("AutomaticLogin=anis"), "{d}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
