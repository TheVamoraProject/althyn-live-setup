//! JSON endpoints for the UI (run through the root helper): disk probing and
//! plan preview. Keeps all partitioning logic in Rust; QML only shows results.

use super::config::{InstallConfig, Partitioning};
use super::disks;
use super::hardware;
use super::jobs::make_plan_full;
use super::packages;
use super::validate;
use super::layout;
use super::sys::{self, Facts, Runner};
use super::Res;
use serde_json::json;

fn env_loop() -> bool {
    std::env::var("ALTHYN_ALLOW_LOOP").map(|v| v == "1").unwrap_or(false)
}

/// Disks + system facts for the partitioning pages.
pub fn probe_json(rn: &Runner) -> Res<String> {
    let facts = Facts::detect();
    let mut disks = disks::list_disks(rn, env_loop(), true, None)?;
    super::osdetect::annotate(&mut disks);
    let ram = layout::installed_ram(facts.ram_bytes);
    let out = json!({
        "ok": true,
        "system": {
            "efi": facts.efi,
            "arch": facts.arch,
            "ram": ram,
            "mode": sys::boot_mode(),
            "min_root": layout::MIN_ROOT,
            "esp_size": layout::ESP_SIZE,
            "swap_preview": layout::swap_size(ram, u64::MAX / 4, false),
        },
        "disks": disks,
        "hardware": hardware::detect(&facts),
        "package_groups": packages::groups_json(),
    });
    Ok(out.to_string())
}

/// Validate a config and return the plan summary (or the reason it cannot work).
pub fn plan_json(rn: &Runner, cfg_json: &str) -> String {
    let r: Res<serde_json::Value> = (|| {
        let cfg: InstallConfig = serde_json::from_str(cfg_json).map_err(|e| format!("bad configuration: {e}"))?;
        // Partition choice only needs partitioning fields; user/etc. are checked at install time.
        let mut errs = cfg.validate().err().unwrap_or_default();
        errs.retain(|e| !e.contains("account") && !e.contains("username") && !e.contains("password") && !e.contains("full name"));
        if !errs.is_empty() {
            return Err(errs.join("; "));
        }
        let facts = Facts::detect();
        let (plan, disks) = make_plan_full(rn, &cfg, &facts)?;
        let hw = hardware::detect(&facts);
        let rep = validate::preflight(&cfg, &facts, &plan, &disks, &hw);
        if !rep.errors.is_empty() {
            return Err(rep.errors.join("; "));
        }
        let wipes = match &cfg.partitioning {
            Partitioning::Erase { .. } => true,
            Partitioning::Manual { .. } => {
                plan.new_table.is_some()
                    || !plan.delete.is_empty()
                    || plan.entries.iter().any(|e| e.format && matches!(e.src, crate::installer::layout::Src::Existing(_)))
            }
            _ => false,
        };
        let erase_text = match &cfg.partitioning {
            Partitioning::Erase { disk } => format!("I understand that all data on {disk} will be erased"),
            _ => "I understand that the partitions marked Delete, Format or Erase above will lose all their data".to_string(),
        };
        Ok(json!({ "ok": true, "erases_disk": wipes, "erase_text": erase_text, "plan": plan, "warnings": rep.warnings, "encrypted": plan.encrypted }))
    })();
    match r {
        Ok(v) => v.to_string(),
        Err(e) => json!({ "ok": false, "error": e }).to_string(),
    }
}
