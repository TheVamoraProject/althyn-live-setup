//! Everything the UI collects (Calamares' "GlobalStorage"), as one JSON-able struct.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum InstallType {
    /// The person installing chooses everything (keyboard, timezone, account...).
    #[default]
    Normal,
    /// Install only; the first boot shows a setup screen where the end user
    /// picks language, keyboard, timezone and creates the account.
    Oem,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Copy, Default)]
#[serde(rename_all = "snake_case")]
pub enum FsType {
    #[default]
    Ext4,
    Xfs,
    Btrfs,
    /// FAT32.
    Vfat,
    Swap,
    Ext2,
    Ext3,
    F2fs,
    Jfs,
    Fat16,
    Ntfs,
    Exfat,
}

impl FsType {
    pub fn name(&self) -> &'static str {
        match self {
            FsType::Ext4 => "ext4",
            FsType::Xfs => "xfs",
            FsType::Btrfs => "btrfs",
            FsType::Vfat => "vfat",
            FsType::Swap => "swap",
            FsType::Ext2 => "ext2",
            FsType::Ext3 => "ext3",
            FsType::F2fs => "f2fs",
            FsType::Jfs => "jfs",
            FsType::Fat16 => "fat16",
            FsType::Ntfs => "ntfs",
            FsType::Exfat => "exfat",
        }
    }

    /// Can hold a Linux root filesystem (POSIX permissions, symlinks).
    pub fn posix(&self) -> bool {
        matches!(self, FsType::Ext4 | FsType::Ext3 | FsType::Ext2 | FsType::Xfs | FsType::Btrfs | FsType::F2fs | FsType::Jfs)
    }

    /// (program, args) to create the filesystem on `dev`.
    pub fn mkfs(&self, dev: &str, label: &str) -> (String, Vec<String>) {
        let s = |x: &str| x.to_string();
        match self {
            FsType::Ext4 => (s("mkfs.ext4"), vec![s("-F"), s("-q"), s("-L"), s(label), s(dev)]),
            FsType::Ext3 => (s("mkfs.ext3"), vec![s("-F"), s("-q"), s("-L"), s(label), s(dev)]),
            FsType::Ext2 => (s("mkfs.ext2"), vec![s("-F"), s("-q"), s("-L"), s(label), s(dev)]),
            FsType::Xfs => (s("mkfs.xfs"), vec![s("-f"), s("-L"), s(label), s(dev)]),
            FsType::Btrfs => (s("mkfs.btrfs"), vec![s("-f"), s("-L"), s(label), s(dev)]),
            FsType::F2fs => (s("mkfs.f2fs"), vec![s("-f"), s("-l"), s(label), s(dev)]),
            FsType::Jfs => (s("mkfs.jfs"), vec![s("-q"), s("-L"), s(label), s(dev)]),
            FsType::Vfat => (s("mkfs.fat"), vec![s("-F"), s("32"), s("-n"), s(&label.chars().take(11).collect::<String>().to_uppercase()), s(dev)]),
            FsType::Fat16 => (s("mkfs.fat"), vec![s("-F"), s("16"), s("-n"), s(&label.chars().take(11).collect::<String>().to_uppercase()), s(dev)]),
            FsType::Ntfs => (s("mkfs.ntfs"), vec![s("-F"), s("-Q"), s("-L"), s(label), s(dev)]),
            FsType::Exfat => (s("mkfs.exfat"), vec![s("-L"), s(label), s(dev)]),
            FsType::Swap => (s("mkswap"), vec![s("-f"), s("-L"), s(label), s(dev)]),
        }
    }

    /// Debian package and binary that provide `mkfs`.
    pub fn tool(&self) -> (&'static str, &'static str) {
        match self {
            FsType::Ext4 => ("mkfs.ext4", "e2fsprogs"),
            FsType::Ext3 => ("mkfs.ext3", "e2fsprogs"),
            FsType::Ext2 => ("mkfs.ext2", "e2fsprogs"),
            FsType::Xfs => ("mkfs.xfs", "xfsprogs"),
            FsType::Btrfs => ("mkfs.btrfs", "btrfs-progs"),
            FsType::F2fs => ("mkfs.f2fs", "f2fs-tools"),
            FsType::Jfs => ("mkfs.jfs", "jfsutils"),
            FsType::Vfat | FsType::Fat16 => ("mkfs.fat", "dosfstools"),
            FsType::Ntfs => ("mkfs.ntfs", "ntfs-3g"),
            FsType::Exfat => ("mkfs.exfat", "exfatprogs"),
            FsType::Swap => ("mkswap", "util-linux"),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ManualEntry {
    pub device: String,
    /// "/", "/boot", "/boot/efi", "/home", ... or "swap"; empty = unused.
    pub mountpoint: String,
    #[serde(default)]
    pub format: bool,
    /// Filesystem to create when `format` is set (default ext4; ESP -> vfat).
    #[serde(default)]
    pub fs: Option<FsType>,
    /// Put this partition inside a LUKS2 container (needs `encryption.enabled`).
    #[serde(default)]
    pub encrypt: bool,
    /// Filesystem label for the new filesystem (default depends on the role).
    #[serde(default)]
    pub label: Option<String>,
}

/// A partition the manual editor creates in free space.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ManualNew {
    /// Byte offsets, 1 MiB aligned.
    pub start: u64,
    pub size: u64,
    /// "/", "/boot", "/boot/efi", "/home", "swap", "bios_grub" (GPT + BIOS only) or "" (left unformatted).
    #[serde(default)]
    pub mountpoint: String,
    #[serde(default)]
    pub fs: Option<FsType>,
    #[serde(default)]
    pub encrypt: bool,
    /// "primary" (default), "extended" (MBR) or "logical" (MBR, inside an extended partition).
    #[serde(default)]
    pub kind: String,
    /// Filesystem label.
    #[serde(default)]
    pub label: Option<String>,
    /// Copy the contents of this existing partition into the new one (GParted "paste").
    #[serde(default)]
    pub copy_of: Option<String>,
    /// Partition flags to set ("boot", "esp", "lvm", "raid", "hidden", "msftdata", ...).
    #[serde(default)]
    pub flags: Vec<String>,
}

/// Resize and/or move an existing partition (new absolute position).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ManualResize {
    pub partition: String,
    pub start: u64,
    pub size: u64,
}

/// Change the label of an existing filesystem (not formatted).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ManualLabel {
    pub partition: String,
    pub label: String,
}

/// Set or clear a partition flag on an existing partition.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ManualFlag {
    pub partition: String,
    pub flag: String,
    pub on: bool,
}

/// Partition-table changes made by the manual editor (one disk).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct ManualEdit {
    pub disk: String,
    /// Write a fresh table ("gpt" | "msdos"): every existing partition on the disk is lost.
    #[serde(default)]
    pub new_table: Option<String>,
    /// Existing partitions to delete (ignored with `new_table`).
    #[serde(default)]
    pub delete: Vec<String>,
    #[serde(default)]
    pub create: Vec<ManualNew>,
    /// Shrink, grow or move existing partitions.
    #[serde(default)]
    pub resize: Vec<ManualResize>,
    #[serde(default)]
    pub labels: Vec<ManualLabel>,
    #[serde(default)]
    pub flags: Vec<ManualFlag>,
    /// Existing partitions whose filesystem is checked/repaired.
    #[serde(default)]
    pub checks: Vec<String>,
}

/// Separate /home partition for automatic layouts (erase / alongside).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct HomeOpt {
    #[serde(default)]
    pub enabled: bool,
    /// Filesystem of /home (default: same as root).
    #[serde(default)]
    pub fs: Option<FsType>,
    /// Root size in GiB; /home gets the rest. Default: 40% of the space, 20..40 GiB.
    #[serde(default)]
    pub root_gib: Option<u64>,
}

/// Full-disk (LUKS2) encryption. `/boot` stays unencrypted; root, /home and
/// swap are encrypted. One passphrase unlocks root at boot; the other
/// containers are opened with key files stored inside the encrypted root.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Default)]
pub struct Encryption {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub passphrase: String,
}

// Never print the passphrase, even via {:?}.
impl std::fmt::Debug for Encryption {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Encryption {{ enabled: {}, passphrase: <hidden> }}", self.enabled)
    }
}

fn default_true() -> bool {
    true
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct NetworkOpts {
    /// Never touch the network: no apt, no downloads. Extra packages come from `repo` only.
    #[serde(default)]
    pub offline: bool,
    /// Copy the live session's Wi-Fi/Ethernet connections to the installed system.
    #[serde(default = "default_true")]
    pub persist_connections: bool,
    /// Local package source (directory with a Packages index or loose .deb files),
    /// default: `/run/live/medium/pool` when present.
    #[serde(default)]
    pub repo: Option<String>,
}

impl Default for NetworkOpts {
    fn default() -> Self {
        NetworkOpts { offline: false, persist_connections: true, repo: None }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Advanced {
    /// Install the CPU microcode package that matches the detected CPU.
    #[serde(default = "default_true")]
    pub microcode: bool,
    #[serde(default)]
    pub ssh: bool,
    #[serde(default)]
    pub firewall: bool,
    /// Extra kernel command-line parameters (letters, digits, `=` `.` `,` `_` `-` `:` `/` and spaces).
    #[serde(default)]
    pub kernel_params: String,
    #[serde(default)]
    pub grub_timeout: Option<u32>,
}

impl Default for Advanced {
    fn default() -> Self {
        Advanced { microcode: true, ssh: false, firewall: false, kernel_params: String::new(), grub_timeout: None }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum Partitioning {
    /// Wipe `disk` and lay out ESP/bios_grub + root + swap.
    Erase { disk: String },
    /// Keep the existing systems: shrink `partition` (or use the free region
    /// starting at `free_start`) and install into `size_bytes` of space.
    Alongside {
        disk: String,
        #[serde(default)]
        partition: Option<String>,
        #[serde(default)]
        free_start: Option<u64>,
        size_bytes: u64,
    },
    /// Use partitions that already exist.
    Manual {
        entries: Vec<ManualEntry>,
        /// Disk for GRUB on BIOS systems (default: disk of "/").
        #[serde(default)]
        bootloader_disk: Option<String>,
        /// Delete / create partitions first (visual editor).
        #[serde(default)]
        edit: Option<ManualEdit>,
    },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Keyboard {
    pub layout: String,
    #[serde(default)]
    pub variant: String,
    #[serde(default = "default_model")]
    pub model: String,
    #[serde(default)]
    pub options: String,
}

fn default_model() -> String {
    "pc105".into()
}

impl Default for Keyboard {
    fn default() -> Self {
        Keyboard { layout: "us".into(), variant: String::new(), model: default_model(), options: String::new() }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct UserConfig {
    #[serde(default)]
    pub full_name: String,
    pub username: String,
    pub password: String,
    #[serde(default)]
    pub autologin: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SwapPolicy {
    /// Create a swap partition (sized from RAM) when there is room.
    pub enabled: bool,
    /// Size for suspend-to-disk (>= RAM) instead of the capped default.
    pub hibernate: bool,
}

impl Default for SwapPolicy {
    fn default() -> Self {
        SwapPolicy { enabled: true, hibernate: false }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct InstallConfig {
    #[serde(default)]
    pub install_type: InstallType,
    pub partitioning: Partitioning,
    #[serde(default = "default_locale")]
    pub locale: String,
    #[serde(default = "default_tz")]
    pub timezone: String,
    #[serde(default)]
    pub keyboard: Keyboard,
    /// Required for `normal`, ignored for `oem`.
    #[serde(default)]
    pub user: Option<UserConfig>,
    #[serde(default = "default_hostname")]
    pub hostname: String,
    #[serde(default)]
    pub swap: SwapPolicy,
    #[serde(default)]
    pub root_fs: FsType,
    #[serde(default)]
    pub home: HomeOpt,
    #[serde(default)]
    pub encryption: Encryption,
    #[serde(default)]
    pub network: NetworkOpts,
    #[serde(default)]
    pub advanced: Advanced,
    /// Extra packages or package groups (`group:development`, `group:multimedia`, ...).
    #[serde(default)]
    pub packages: Vec<String>,
    /// Override the system image: a squashfs file or a directory (tests, custom media).
    #[serde(default)]
    pub source: Option<String>,
    /// Session used for autologin / OEM first boot (file name without `.desktop`).
    #[serde(default = "default_session")]
    pub session: String,
}

fn default_locale() -> String {
    "en_US.UTF-8".into()
}
fn default_tz() -> String {
    "UTC".into()
}
fn default_hostname() -> String {
    "althyn".into()
}
fn default_session() -> String {
    // The session VamoraOS boots by default (GDM's DefaultSession).
    "session.vamora.althyn".into()
}

/// Settings collected on an OEM first boot (applied by `--oem-finish`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct OemFinishConfig {
    pub locale: String,
    pub timezone: String,
    #[serde(default)]
    pub keyboard: Keyboard,
    pub user: UserConfig,
    #[serde(default = "default_hostname")]
    pub hostname: String,
    #[serde(default = "default_session")]
    pub session: String,
    /// ISO 3166-1 alpha-2 code chosen on the country/region page ("" = none).
    #[serde(default)]
    pub country: String,
    #[serde(default)]
    pub prefs: OemPrefs,
}

/// Personalisation picked during the OEM first-boot setup; written to VamoraSys
/// (as the new user) and a few system files when the setup finishes.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct OemPrefs {
    /// display.scale as text: "1.0" | "1.25" | "1.5" (any 0.75..=3).
    #[serde(default = "default_scale")]
    pub scale: String,
    /// "light" | "dark"
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default = "yes")]
    pub auto_updates: bool,
    #[serde(default)]
    pub vano: bool,
    #[serde(default)]
    pub ai_key: bool,
    #[serde(default)]
    pub screen_time: bool,
    /// "" | "howdy" | "fingerprint": what the user opted into.
    #[serde(default)]
    pub biometrics: String,
    #[serde(default)]
    pub privacy_reviewed: bool,
}

fn default_scale() -> String { "1.0".into() }
fn default_theme() -> String { "light".into() }
fn yes() -> bool { true }

impl Default for OemPrefs {
    fn default() -> Self {
        OemPrefs {
            scale: default_scale(),
            theme: default_theme(),
            auto_updates: true,
            vano: false,
            ai_key: false,
            screen_time: false,
            biometrics: String::new(),
            privacy_reviewed: false,
        }
    }
}

pub const RESERVED_USERNAMES: &[&str] = &[
    "root", "daemon", "bin", "sys", "sync", "games", "man", "lp", "mail", "news", "uucp", "proxy", "www-data",
    "backup", "list", "irc", "nobody", "systemd-network", "systemd-resolve", "messagebus", "sshd", "althyn-oem",
];

pub fn valid_username(u: &str) -> bool {
    let b = u.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && (b[0].is_ascii_lowercase() || b[0] == b'_')
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_' || *c == b'-')
        && !RESERVED_USERNAMES.contains(&u)
}

pub fn valid_hostname(h: &str) -> bool {
    !h.is_empty()
        && h.len() <= 63
        && !h.starts_with('-')
        && !h.ends_with('-')
        && h.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

/// `fr_FR.UTF-8` / `fr_FR` / `fr_FR.utf8` style codes only.
pub fn valid_kernel_params(s: &str) -> bool {
    s.len() <= 200 && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b' ' | b'=' | b'.' | b',' | b'_' | b'-' | b':' | b'/'))
}

/// A Debian package name, or `group:<id>`.
pub fn valid_package_spec(p: &str) -> bool {
    let body = p.strip_prefix("group:").unwrap_or(p);
    !body.is_empty()
        && body.len() <= 100
        && body.as_bytes()[0].is_ascii_alphanumeric()
        && body.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'+' | b'-' | b'.' | b'_'))
}

pub fn valid_locale(l: &str) -> bool {
    let (lang, rest) = match l.split_once('.') {
        Some((a, b)) => (a, Some(b)),
        None => (l, None),
    };
    let (ll, cc) = match lang.split_once('_') {
        Some((a, b)) => (a, Some(b)),
        None => (lang, None),
    };
    let ok_ll = (2..=3).contains(&ll.len()) && ll.bytes().all(|c| c.is_ascii_lowercase());
    let ok_cc = cc.map(|c| (2..=3).contains(&c.len()) && c.bytes().all(|x| x.is_ascii_uppercase() || x.is_ascii_digit())).unwrap_or(true);
    let ok_rest = rest.map(|r| !r.is_empty() && r.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'@')).unwrap_or(true);
    ok_ll && ok_cc && ok_rest
}

/// `keyboard.layouts` for a chosen layout: non-Latin layouts keep `us` as the
/// second one, so usernames and passwords can still be typed.
pub fn xkb_layout_list(layout: &str) -> String {
    const NON_LATIN: &[&str] = &[
        "af", "am", "ara", "bd", "bg", "by", "ge", "gr", "il", "in", "iq", "ir", "kg", "kh", "kz", "la", "lk",
        "ma", "mk", "mm", "mn", "np", "pk", "rs", "ru", "sy", "th", "ua",
    ];
    if NON_LATIN.contains(&layout) { format!("{layout},us") } else { layout.to_string() }
}

/// Safe XKB token (layout/variant/model/options): no quotes, spaces, shell chars.
pub fn valid_xkb(t: &str) -> bool {
    t.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b',' | b':' | b'(' | b')' | b'+'))
}

pub fn valid_timezone(tz: &str) -> bool {
    !tz.is_empty()
        && !tz.starts_with('/')
        && !tz.contains("..")
        && tz.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'/' | b'_' | b'-' | b'+'))
}

fn check_common(locale: &str, tz: &str, kb: &Keyboard, hostname: &str, errs: &mut Vec<String>) {
    if !valid_locale(locale) {
        errs.push(format!("invalid locale '{locale}'"));
    }
    if !valid_timezone(tz) {
        errs.push(format!("invalid timezone '{tz}'"));
    }
    if kb.layout.is_empty() || ![&kb.layout, &kb.variant, &kb.model, &kb.options].iter().all(|t| valid_xkb(t)) {
        errs.push("invalid keyboard settings".into());
    }
    if !valid_hostname(hostname) {
        errs.push(format!("invalid hostname '{hostname}'"));
    }
}

fn check_user(u: &UserConfig, errs: &mut Vec<String>) {
    if !valid_username(&u.username) {
        errs.push(format!("invalid username '{}'", u.username));
    }
    if u.password.is_empty() {
        errs.push("password is empty".into());
    }
    if u.password.contains('\n') || u.full_name.contains('\n') || u.full_name.contains(':') || u.full_name.contains(',') {
        errs.push("full name/password contain forbidden characters".into());
    }
}

impl InstallConfig {
    /// Non-partitioning validation (partitioning is validated by the layout planner).
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errs = Vec::new();
        check_common(&self.locale, &self.timezone, &self.keyboard, &self.hostname, &mut errs);
        match (&self.install_type, &self.user) {
            (InstallType::Normal, None) => errs.push("an account is required for a normal install".into()),
            (InstallType::Normal, Some(u)) => check_user(u, &mut errs),
            (InstallType::Oem, _) => {}
        }
        if !self.session.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-')) || self.session.is_empty() {
            errs.push("invalid session name".into());
        }
        if matches!(self.root_fs, FsType::Vfat | FsType::Swap) {
            errs.push("root filesystem must be ext4, xfs or btrfs".into());
        }
        if matches!(self.home.fs, Some(FsType::Vfat) | Some(FsType::Swap)) {
            errs.push("/home filesystem must be ext4, xfs or btrfs".into());
        }
        if self.encryption.enabled {
            if self.encryption.passphrase.chars().count() < 8 {
                errs.push("encryption passphrase: use at least 8 characters".into());
            }
            if self.encryption.passphrase.contains('\n') {
                errs.push("encryption passphrase cannot contain a line break".into());
            }
        }
        if let Partitioning::Manual { entries, edit, .. } = &self.partitioning {
            let new_enc = edit.as_ref().map(|e| e.create.iter().any(|c| c.encrypt)).unwrap_or(false);
            if (entries.iter().any(|e| e.encrypt) || new_enc) && !self.encryption.enabled {
                errs.push("a partition is marked for encryption but encryption is off".into());
            }
        }
        if !valid_kernel_params(&self.advanced.kernel_params) {
            errs.push("kernel parameters contain forbidden characters".into());
        }
        if self.advanced.grub_timeout.map(|t| t > 600).unwrap_or(false) {
            errs.push("bootloader timeout is too long".into());
        }
        for p in &self.packages {
            if !valid_package_spec(p) {
                errs.push(format!("invalid package name '{p}'"));
            }
        }
        if errs.is_empty() { Ok(()) } else { Err(errs) }
    }
}

impl OemFinishConfig {
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errs = Vec::new();
        check_common(&self.locale, &self.timezone, &self.keyboard, &self.hostname, &mut errs);
        check_user(&self.user, &mut errs);
        if !(self.country.is_empty() || (self.country.len() == 2 && self.country.bytes().all(|c| c.is_ascii_uppercase()))) {
            errs.push(format!("invalid country code '{}'", self.country));
        }
        match self.prefs.scale.parse::<f64>() {
            Ok(v) if (0.75..=3.0).contains(&v) => {}
            _ => errs.push(format!("invalid display scale '{}'", self.prefs.scale)),
        }
        if !matches!(self.prefs.theme.as_str(), "light" | "dark") {
            errs.push(format!("invalid theme '{}'", self.prefs.theme));
        }
        if !matches!(self.prefs.biometrics.as_str(), "" | "howdy" | "fingerprint") {
            errs.push(format!("invalid biometrics '{}'", self.prefs.biometrics));
        }
        if errs.is_empty() { Ok(()) } else { Err(errs) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oem_prefs_defaults_and_validation() {
        let j = r#"{"locale":"fr_FR.UTF-8","timezone":"Africa/Algiers","user":{"username":"anis","password":"x"}}"#;
        let c: OemFinishConfig = serde_json::from_str(j).unwrap();
        assert_eq!(c.prefs, OemPrefs::default());
        assert!(c.validate().is_ok());
        let mut bad = c.clone();
        bad.prefs.scale = "9".into();
        bad.country = "dz".into();
        bad.prefs.theme = "blue".into();
        assert_eq!(bad.validate().unwrap_err().len(), 3);
        let mut ok = c;
        ok.country = "DZ".into();
        ok.prefs.scale = "1.25".into();
        ok.prefs.biometrics = "howdy".into();
        assert!(ok.validate().is_ok());
    }

    #[test]
    fn usernames() {
        assert!(valid_username("anis"));
        assert!(valid_username("_a-b9"));
        assert!(!valid_username("Root"));
        assert!(!valid_username("root"));
        assert!(!valid_username("9abc"));
        assert!(!valid_username(""));
        assert!(!valid_username("a b"));
        assert!(!valid_username("althyn-oem"));
    }

    #[test]
    fn locales_and_tz() {
        assert!(valid_locale("fr_FR.UTF-8"));
        assert!(valid_locale("en_US"));
        assert!(!valid_locale("fr_FR.UTF-8; rm"));
        assert!(!valid_locale("EN_us.UTF-8"));
        assert!(valid_timezone("Africa/Algiers"));
        assert!(valid_timezone("America/Argentina/Buenos_Aires"));
        assert!(!valid_timezone("../etc/passwd"));
        assert!(!valid_timezone("/etc/passwd"));
    }

    #[test]
    fn config_json_roundtrip() {
        let j = r#"{"partitioning":{"mode":"erase","disk":"/dev/sda"},"user":{"username":"anis","password":"x"}}"#;
        let c: InstallConfig = serde_json::from_str(j).unwrap();
        assert_eq!(c.install_type, InstallType::Normal);
        assert_eq!(c.locale, "en_US.UTF-8");
        assert!(c.swap.enabled);
        assert!(c.validate().is_ok());
        let j2 = r#"{"partitioning":{"mode":"alongside","disk":"/dev/sda","partition":"/dev/sda3","size_bytes":53687091200}}"#;
        let c2: InstallConfig = serde_json::from_str(j2).unwrap();
        assert!(c2.validate().is_err()); // normal without user
    }

    #[test]
    fn oem_needs_no_user() {
        let j = r#"{"install_type":"oem","partitioning":{"mode":"erase","disk":"/dev/sda"}}"#;
        let c: InstallConfig = serde_json::from_str(j).unwrap();
        assert!(c.validate().is_ok());
    }
}
