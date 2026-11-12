//! OEM first-boot finish. After an `oem` install the machine boots into a
//! temporary autologin user (`althyn-oem`, passwordless sudo) and the session
//! runner starts the setup app in OEM mode. The end customer picks language,
//! keyboard, timezone and creates the real account; this module applies it to
//! the running system, removes the temporary user and restarts.

use super::config::OemFinishConfig;
use super::events::{Emitter, Event};
use super::jobs::{OEM_USER, apply_hostname, apply_keyboard, apply_locale, apply_timezone, create_user, is_root, set_autologin};
use super::sys::{OEM_MARKER, Runner, Target};
use super::Res;
use std::process::{Command, Stdio};
use std::sync::Arc;

const STEPS: [&str; 6] = [
    "Setting language and timezone",
    "Setting keyboard layout",
    "Setting computer name",
    "Creating your account",
    "Finishing setup",
    "Restarting",
];

pub fn run_oem_finish(cfg: OemFinishConfig, dry_run: bool, em: Arc<Emitter>) -> Res<()> {
    cfg.validate().map_err(|e| e.join("; "))?;
    let rn = Runner::new(dry_run, em.clone());
    if !dry_run {
        if !is_root() {
            return Err("OEM setup must run as root".into());
        }
        if !std::path::Path::new(OEM_MARKER).exists() {
            return Err("this system is not waiting for OEM setup".into());
        }
    }
    let t = Target::new("/");
    let total = STEPS.len();
    let step = |i: usize, em: &Emitter| {
        em.emit(&Event::Step { index: i + 1, total, name: STEPS[i].into(), percent: i as f32 / total as f32 * 100.0 });
    };
    let res = (|| -> Res<()> {
        step(0, &em);
        apply_locale(&rn, &t, &cfg.locale)?;
        apply_timezone(&rn, &t, &cfg.timezone)?;
        step(1, &em);
        apply_keyboard(&rn, &t, &cfg.keyboard)?;
        step(2, &em);
        apply_hostname(&rn, &t, &cfg.hostname)?;
        step(3, &em);
        create_user(&rn, &t, &cfg.user, &cfg.keyboard, true)?;
        step(4, &em);
        set_autologin(&rn, &t, if cfg.user.autologin { Some(cfg.user.username.as_str()) } else { None }, &cfg.session)?;
        if !dry_run {
            let _ = std::fs::remove_file("/etc/sudoers.d/90-althyn-oem");
            let _ = std::fs::remove_file(OEM_MARKER);
            let _ = std::fs::remove_file(format!("/var/lib/AccountsService/users/{OEM_USER}"));
        } else {
            rn.log(format!("[dry-run] remove sudoers drop-in, {OEM_MARKER}"));
        }
        step(5, &em);
        schedule_cleanup_and_reboot(&rn)
    })();
    match res {
        Ok(()) => {
            em.emit(&Event::Progress { percent: 100.0 });
            em.emit(&Event::Done { reboot_recommended: false });
            Ok(())
        }
        Err(e) => {
            em.emit(&Event::Error { message: e.clone() });
            Err(e)
        }
    }
}

/// The temporary user cannot delete itself while its session runs: hand the
/// job to a transient systemd unit that ends the session, deletes the user and reboots.
fn schedule_cleanup_and_reboot(rn: &Runner) -> Res<()> {
    let script = format!(
        "sleep 3; loginctl terminate-user {u} 2>/dev/null; sleep 2; userdel -rf {u} 2>/dev/null; rm -f /etc/sudoers.d/90-althyn-oem; systemctl reboot",
        u = OEM_USER
    );
    if rn.dry_run {
        rn.log(format!("[dry-run] systemd-run --no-block sh -c '{script}'"));
        return Ok(());
    }
    rn.log("  scheduling removal of the temporary user and a restart");
    let ok = Command::new("systemd-run")
        .args(["--no-block", "--unit=althyn-oem-cleanup", "--description=Finish Althyn OEM setup", "/bin/sh", "-c", &script])
        .stdin(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok {
        return Ok(());
    }
    Command::new("setsid")
        .args(["-f", "/bin/sh", "-c", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("cannot schedule the final restart: {e}"))
}
