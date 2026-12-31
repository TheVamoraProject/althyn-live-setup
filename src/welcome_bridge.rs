/// CXX-Qt bridge — exposes WelcomeController to QML under com.vamora.welcome.

#[cxx_qt::bridge]
pub mod qobject {

    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[namespace = "althyn_setup"]
        type WelcomeController = super::WelcomeControllerRust;

        #[qinvokable] fn request_exit(self: Pin<&mut WelcomeController>);
        #[qinvokable] fn finish_setup(self: Pin<&mut WelcomeController>);
        #[qinvokable] fn os_name(self: &WelcomeController) -> QString;
        #[qinvokable] fn launch_installer(self: Pin<&mut WelcomeController>);
        /// True when the process was started with this command-line flag (e.g. `--install`).
        #[qinvokable] fn has_flag(self: &WelcomeController, flag: QString) -> bool;
        #[qinvokable] fn system_locale(self: &WelcomeController) -> QString;

        /// Returns the full locale code for the current system, e.g. "en_US.UTF-8".
        /// Reads /etc/locale.conf first (systemd), then $LANG, then falls back to
        /// "en_US.UTF-8".  Used by QML to pre-select the language list entry.
        #[qinvokable] fn locale_code(self: &WelcomeController) -> QString;

        /// Runs `vamorasys settings get <key>` (same call the Settings app and the
        /// status bar use). Returns the trimmed value, or "" when VamoraSys is
        /// missing or the key is unset. Used for appearance.theme / accent_color.
        #[qinvokable] fn get_setting(self: &WelcomeController, key: QString) -> QString;

        /// Applies a locale code such as "fr_FR.UTF-8" system-wide:
        ///   1. Tries `localectl set-locale LANG=<code>` (systemd).
        ///   2. Falls back to writing /etc/locale.conf directly.
        ///   3. Sets LANG in the current process environment so subsequent
        ///      Qt locale calls pick it up immediately.
        #[qinvokable] fn apply_locale(self: Pin<&mut WelcomeController>, locale: QString);

        /// "live" (booted from the install medium), "oem" (first boot after an OEM
        /// install) or "installed".
        #[qinvokable] fn boot_mode(self: &WelcomeController) -> QString;

        /// Start a background helper task: kind = probe | plan | install | oem_finish.
        /// `stdin` is the JSON input (install config etc.).
        #[qinvokable] fn start_task(self: Pin<&mut WelcomeController>, kind: QString, stdin: QString);

        /// Drain a task's output: {"running":bool,"exit":int|null,"lines":[json strings]}.
        #[qinvokable] fn poll_task(self: &WelcomeController, kind: QString) -> QString;

        #[qinvokable] fn timezones_json(self: &WelcomeController) -> QString;
        #[qinvokable] fn keyboards_json(self: &WelcomeController) -> QString;
        #[qinvokable] fn oem_info_json(self: &WelcomeController) -> QString;
        #[qinvokable] fn countries_json(self: &WelcomeController) -> QString;
        #[qinvokable] fn device_info_json(self: &WelcomeController) -> QString;
        #[qinvokable] fn apply_keyboard(self: &WelcomeController, layout: QString, variant: QString);
        /// `vamorasys settings set key value` as the current user (live preview of theme/scale).
        #[qinvokable] fn set_setting(self: &WelcomeController, key: QString, value: QString) -> bool;
        #[qinvokable] fn reboot_system(self: Pin<&mut WelcomeController>);
        #[qinvokable] fn shutdown_system(self: Pin<&mut WelcomeController>);

        #[qinvokable] fn battery_percent(self: &WelcomeController) -> i32;
        #[qinvokable] fn battery_charging(self: &WelcomeController) -> bool;
    }
}

use core::pin::Pin;
use cxx_qt_lib::QString;

#[derive(Default)]
pub struct WelcomeControllerRust;

impl qobject::WelcomeController {
    pub fn request_exit(self: Pin<&mut Self>) { std::process::exit(0); }

    pub fn finish_setup(self: Pin<&mut Self>) { std::process::exit(0); }

    pub fn os_name(&self) -> QString {
        let content = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
        for field in &["PRETTY_NAME", "NAME"] {
            for line in content.lines() {
                if let Some(val) = line.strip_prefix(&format!("{}=", field)) {
                    let clean = val.trim_matches('"').trim_matches('\'').trim();
                    if !clean.is_empty() { return QString::from(clean); }
                }
            }
        }
        QString::from("VamoraOS")
    }

    /// The installer is built into this app; QML shows the install pages.
    /// Kept as a no-op for compatibility with older QML.
    pub fn launch_installer(self: Pin<&mut Self>) {}

    pub fn has_flag(&self, flag: QString) -> bool {
        let f = flag.to_string();
        std::env::args().skip(1).any(|a| a == f)
    }

    pub fn boot_mode(&self) -> QString {
        QString::from(althyn_live_setup::installer::sys::boot_mode())
    }

    pub fn start_task(self: Pin<&mut Self>, kind: QString, stdin: QString) {
        crate::tasks::start(&kind.to_string(), stdin.to_string());
    }

    pub fn poll_task(&self, kind: QString) -> QString {
        QString::from(&crate::tasks::poll(&kind.to_string()))
    }

    pub fn timezones_json(&self) -> QString {
        QString::from(&crate::tasks::timezones_json())
    }

    pub fn keyboards_json(&self) -> QString {
        QString::from(&crate::tasks::keyboards_json())
    }

    pub fn countries_json(&self) -> QString {
        QString::from(&crate::tasks::countries_json())
    }

    pub fn device_info_json(&self) -> QString {
        QString::from(&crate::tasks::device_info_json())
    }

    pub fn apply_keyboard(&self, layout: QString, variant: QString) {
        crate::tasks::apply_keyboard(&layout.to_string(), &variant.to_string())
    }

    pub fn set_setting(&self, key: QString, value: QString) -> bool {
        crate::tasks::set_setting(&key.to_string(), &value.to_string())
    }

    pub fn oem_info_json(&self) -> QString {
        QString::from(&crate::tasks::oem_info_json())
    }

    pub fn reboot_system(self: Pin<&mut Self>) {
        crate::tasks::reboot();
    }

    pub fn shutdown_system(self: Pin<&mut Self>) {
        crate::tasks::shutdown();
    }

    pub fn system_locale(&self) -> QString {
        let raw = std::env::var("LANG")
            .or_else(|_| std::env::var("LC_ALL"))
            .unwrap_or_else(|_| "en_US.UTF-8".to_string());
        let lang = raw.split('_').next().unwrap_or("en").to_string();
        QString::from(&lang)
    }

    pub fn get_setting(&self, key: QString) -> QString {
        let key = key.to_string();
        // keys are dotted identifiers; refuse anything else
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_') {
            return QString::from("");
        }
        match std::process::Command::new("vamorasys").args(["settings", "get", &key]).output() {
            Ok(o) if o.status.success() => QString::from(String::from_utf8_lossy(&o.stdout).trim()),
            _ => QString::from(""),
        }
    }

    pub fn locale_code(&self) -> QString {
        // Prefer /etc/locale.conf (written by localectl / live-installer)
        if let Ok(content) = std::fs::read_to_string("/etc/locale.conf") {
            for line in content.lines() {
                if let Some(val) = line.strip_prefix("LANG=") {
                    let clean = val.trim().trim_matches('"');
                    if !clean.is_empty() { return QString::from(clean); }
                }
            }
        }
        // Fall back to the process environment
        let raw = std::env::var("LANG")
            .or_else(|_| std::env::var("LC_ALL"))
            .unwrap_or_else(|_| "en_US.UTF-8".to_string());
        QString::from(&raw)
    }

    pub fn apply_locale(self: Pin<&mut Self>, locale: QString) {
        let code = locale.to_string();

        // 1. Try localectl (systemd-based distros, needs root or polkit)
        let ok = std::process::Command::new("localectl")
            .args(["set-locale", &format!("LANG={}", code)])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);

        // 2. Fallback: write /etc/locale.conf directly
        if !ok {
            let _ = std::fs::write("/etc/locale.conf", format!("LANG={}\n", code));
        }

        // 3. Also update this process so Qt picks it up for any subsequent
        //    locale-sensitive calls (date formatting, etc.)
        // SAFETY: single-threaded at this point in the setup flow.
        unsafe {
            #[allow(deprecated)]
            std::env::set_var("LANG", &code);
        }
    }

    pub fn battery_percent(&self) -> i32 {
        match find_battery_dir() {
            Some(dir) => std::fs::read_to_string(dir.join("capacity"))
                .ok()
                .and_then(|s| s.trim().parse::<i32>().ok())
                .map(|v| v.clamp(0, 100))
                .unwrap_or(-1),
            None => -1,
        }
    }

    pub fn battery_charging(&self) -> bool {
        match find_battery_dir() {
            Some(dir) => std::fs::read_to_string(dir.join("status"))
                .map(|s| { let s = s.trim().to_lowercase(); s == "charging" || s == "full" })
                .unwrap_or(false),
            None => false,
        }
    }
}

fn find_battery_dir() -> Option<std::path::PathBuf> {
    let entries = std::fs::read_dir("/sys/class/power_supply").ok()?;
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with("BAT") {
            return Some(entry.path());
        }
    }
    None
}
