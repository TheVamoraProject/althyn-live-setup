//! `althyn-setup`
//!
//! * no arguments: the Qt welcome + installer UI (needs the `ui` feature);
//! * `--probe`, `--plan`, `--run-install`, `--oem-finish`: root-helper modes used by
//!   the UI (JSON in on stdin, JSON lines out on stdout). They need no Qt.

use althyn_live_setup::installer::config::{InstallConfig, OemFinishConfig};
use althyn_live_setup::installer::events::Emitter;
use althyn_live_setup::installer::sys::Runner;
use althyn_live_setup::installer::{jobs, network, oem, probe};
use std::io::Read;
use std::sync::Arc;

#[cfg(feature = "ui")]
mod tasks;
#[cfg(feature = "ui")]
mod welcome_bridge;

const USAGE: &str = "althyn-setup [--install | --probe | --plan | --run-install | --oem-finish] [--dry-run]

  (no arguments)   start the setup UI (welcome pages first)
  --install        start the setup UI directly on the installer page
  --probe          print disks and system facts as JSON (run as root for shrink limits)
  --plan           read an install config (JSON) on stdin, print the partition plan
  --run-install    read an install config (JSON) on stdin and install; progress as JSON lines
  --oem-finish     read OEM first-boot settings (JSON) on stdin and apply them
  --net-status     print Ethernet/Wi-Fi status and connectivity as JSON
  --wifi-list      scan and print Wi-Fi networks as JSON
  --wifi-connect   read {\"ssid\",\"psk\"} (JSON) on stdin and join that network
  --cleanup        release mounts and encrypted mappings left by a failed install
  --dry-run        with --run-install/--oem-finish: log every command, change nothing
";

fn read_stdin() -> String {
    let mut s = String::new();
    let _ = std::io::stdin().read_to_string(&mut s);
    s
}

/// Returns an exit code when a helper mode ran.
fn helper_cli(args: &[String]) -> Option<i32> {
    let has = |f: &str| args.iter().any(|a| a == f);
    let dry = has("--dry-run");
    if has("--help") || has("-h") {
        print!("{USAGE}");
        return Some(0);
    }
    if has("--probe") {
        let rn = Runner::new(true, Arc::new(Emitter::new(Box::new(std::io::sink()))));
        return Some(match probe::probe_json(&rn) {
            Ok(j) => {
                println!("{j}");
                0
            }
            Err(e) => {
                println!("{}", serde_json::json!({ "ok": false, "error": e }));
                1
            }
        });
    }
    if has("--net-status") {
        println!("{}", network::status_json());
        return Some(0);
    }
    if has("--wifi-list") {
        println!("{}", network::wifi_list_json());
        return Some(0);
    }
    if has("--wifi-connect") {
        println!("{}", network::wifi_connect_json(&read_stdin()));
        return Some(0);
    }
    if has("--cleanup") {
        let rn = Runner::new(dry, Arc::new(Emitter::stdout()));
        let n = jobs::cleanup_stale(&rn);
        println!("{}", serde_json::json!({ "ok": true, "released": n }));
        return Some(0);
    }
    if has("--plan") {
        let rn = Runner::new(true, Arc::new(Emitter::new(Box::new(std::io::sink()))));
        println!("{}", probe::plan_json(&rn, &read_stdin()));
        return Some(0);
    }
    if has("--run-install") {
        let em = Arc::new(Emitter::stdout());
        em.set_log_file(jobs::LOG_PATH);
        let cfg: InstallConfig = match serde_json::from_str(&read_stdin()) {
            Ok(c) => c,
            Err(e) => {
                em.emit(&althyn_live_setup::installer::events::Event::Error { message: format!("bad configuration: {e}") });
                return Some(2);
            }
        };
        return Some(match jobs::run_install(cfg, dry, em.clone()) {
            Ok(()) => 0,
            Err(_) => 1, // the error event was already emitted
        });
    }
    if has("--oem-finish") {
        let em = Arc::new(Emitter::stdout());
        em.set_log_file("/var/log/althyn-oem-setup.log");
        let cfg: OemFinishConfig = match serde_json::from_str(&read_stdin()) {
            Ok(c) => c,
            Err(e) => {
                em.emit(&althyn_live_setup::installer::events::Event::Error { message: format!("bad configuration: {e}") });
                return Some(2);
            }
        };
        return Some(if oem::run_oem_finish(cfg, dry, em).is_ok() { 0 } else { 1 });
    }
    None
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = helper_cli(&args) {
        std::process::exit(code);
    }
    #[cfg(feature = "ui")]
    ui_main();
    #[cfg(not(feature = "ui"))]
    {
        eprint!("{USAGE}");
        eprintln!("\nThis build has no UI (built without the `ui` feature).");
        std::process::exit(2);
    }
}

#[cfg(feature = "ui")]
fn ui_main() {
    use cxx_qt_lib::{QGuiApplication, QQmlApplicationEngine, QUrl};
    // The live welcome/installer only belongs to the live medium and to the
    // OEM first boot (which is detected by /etc/althyn/oem-pending). On a
    // normally installed system the binary stays around (the session runner
    // still calls it on a user's first login), so exit before creating any
    // window: the installed desktop should start straight away.
    if althyn_live_setup::installer::sys::boot_mode() == "installed" {
        eprintln!("althyn-setup: installed system, live setup skipped");
        return;
    }
    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();

    if let Some(engine) = engine.as_mut() {
        engine.load(&QUrl::from("qrc:/WelcomeScreen.qml"));
    }

    if let Some(app) = app.as_mut() {
        app.exec();
    }
}
