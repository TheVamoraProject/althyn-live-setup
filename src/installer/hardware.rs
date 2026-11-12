//! Hardware detection for the installer: CPU, RAM, GPU, network adapters and
//! firmware. Everything reads /proc, /sys and `lspci`; parsers are pure so
//! they can be tested with captured text.

use super::sys::{mem_total_bytes, Facts};
use serde::Serialize;
use std::path::Path;

#[derive(Serialize, Debug, Clone, PartialEq, Eq, Default)]
pub struct Cpu {
    pub model: String,
    /// "intel", "amd" or "other"
    pub vendor: String,
    pub threads: usize,
    pub arch: String,
}

#[derive(Serialize, Debug, Clone, PartialEq, Eq, Default)]
pub struct Gpu {
    pub name: String,
    /// "nvidia", "amd", "intel" or "other"
    pub vendor: String,
}

#[derive(Serialize, Debug, Clone, PartialEq, Eq, Default)]
pub struct NetAdapter {
    pub name: String,
    /// "ethernet" or "wifi"
    pub kind: String,
    pub mac: String,
    pub state: String,
    pub driver: String,
}

#[derive(Serialize, Debug, Clone, PartialEq, Eq, Default)]
pub struct Firmware {
    /// "uefi" or "bios"
    pub kind: String,
    pub secure_boot: Option<bool>,
    /// 32 or 64 (UEFI word size)
    pub efi_bits: Option<u32>,
    pub vendor: String,
    pub product: String,
    pub virtual_machine: bool,
}

#[derive(Serialize, Debug, Clone, Default)]
pub struct Hardware {
    pub cpu: Cpu,
    pub ram: u64,
    pub gpus: Vec<Gpu>,
    pub network: Vec<NetAdapter>,
    pub firmware: Firmware,
}

fn vendor_of(s: &str) -> &'static str {
    let l = s.to_ascii_lowercase();
    if l.contains("nvidia") || l.contains("10de") {
        "nvidia"
    } else if l.contains("amd") || l.contains("advanced micro") || l.contains("ati ") || l.contains("radeon") || l.contains("1002") {
        "amd"
    } else if l.contains("intel") || l.contains("8086") {
        "intel"
    } else {
        "other"
    }
}

pub fn parse_cpuinfo(text: &str) -> Cpu {
    let mut model = String::new();
    let mut vendor = String::new();
    let mut threads = 0;
    for l in text.lines() {
        let Some((k, v)) = l.split_once(':') else { continue };
        match k.trim() {
            "model name" if model.is_empty() => model = v.trim().to_string(),
            "vendor_id" if vendor.is_empty() => vendor = v.trim().to_string(),
            "processor" => threads += 1,
            // arm64 has no "model name"
            "Hardware" | "Model" if model.is_empty() => model = v.trim().to_string(),
            _ => {}
        }
    }
    let vendor = match vendor.as_str() {
        "GenuineIntel" => "intel",
        "AuthenticAMD" | "HygonGenuine" => "amd",
        _ => "other",
    };
    Cpu { model, vendor: vendor.into(), threads, arch: std::env::consts::ARCH.into() }
}

/// `lspci -mm -nn` lines of display controllers.
pub fn parse_lspci(text: &str) -> Vec<Gpu> {
    let mut out = Vec::new();
    for l in text.lines() {
        // 00:02.0 "VGA compatible controller [0300]" "Intel Corporation [8086]" "UHD Graphics 620 [5917]" ...
        let parts: Vec<&str> = l.split('"').collect();
        if parts.len() < 6 {
            continue;
        }
        let class = parts[1];
        if !(class.contains("VGA compatible") || class.contains("3D controller") || class.contains("Display controller")) {
            continue;
        }
        let strip = |s: &str| s.rsplit_once(" [").map(|(a, _)| a).unwrap_or(s).trim().to_string();
        let vendor = strip(parts[3]);
        let device = strip(parts[5]);
        out.push(Gpu { name: format!("{vendor} {device}"), vendor: vendor_of(parts[3]).into() });
    }
    out
}

fn gpus_from_sys() -> Vec<Gpu> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir("/sys/class/drm") {
        let mut names: Vec<_> = rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("card") && !n.contains('-')).collect();
        names.sort();
        for n in names {
            let v = std::fs::read_to_string(format!("/sys/class/drm/{n}/device/vendor")).unwrap_or_default();
            let v = v.trim();
            out.push(Gpu { name: format!("GPU {v}"), vendor: vendor_of(v).into() });
        }
    }
    out
}

pub fn secure_boot_from_efivar(bytes: &[u8]) -> Option<bool> {
    // 4 bytes of attributes, then the value.
    bytes.get(4).map(|b| *b == 1)
}

fn read(p: &str) -> String {
    std::fs::read_to_string(p).map(|s| s.trim().to_string()).unwrap_or_default()
}

fn network_adapters() -> Vec<NetAdapter> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir("/sys/class/net") else { return out };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let base = format!("/sys/class/net/{name}");
        // Real hardware only: virtual links have no `device`.
        if name == "lo" || !Path::new(&format!("{base}/device")).exists() {
            continue;
        }
        let wifi = Path::new(&format!("{base}/wireless")).exists() || Path::new(&format!("{base}/phy80211")).exists();
        let driver = std::fs::read_link(format!("{base}/device/driver")).ok().and_then(|p| p.file_name().map(|f| f.to_string_lossy().into_owned())).unwrap_or_default();
        out.push(NetAdapter { name, kind: if wifi { "wifi" } else { "ethernet" }.into(), mac: read(&format!("{base}/address")), state: read(&format!("{base}/operstate")), driver });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn firmware(facts: &Facts) -> Firmware {
    let sb = std::fs::read("/sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c").ok().and_then(|b| secure_boot_from_efivar(&b));
    let bits = read("/sys/firmware/efi/fw_platform_size").parse::<u32>().ok();
    let vendor = read("/sys/class/dmi/id/sys_vendor");
    let product = read("/sys/class/dmi/id/product_name");
    let vm = ["QEMU", "KVM", "VMware", "VirtualBox", "innotek", "Microsoft Corporation", "Xen", "Bochs", "Parallels", "Amazon EC2", "Google"]
        .iter()
        .any(|k| vendor.contains(k) || product.contains(k) || (*k == "Microsoft Corporation" && product.contains("Virtual")));
    Firmware { kind: if facts.efi { "uefi" } else { "bios" }.into(), secure_boot: sb, efi_bits: bits, vendor, product, virtual_machine: vm }
}

pub fn detect(facts: &Facts) -> Hardware {
    let mut gpus = std::process::Command::new("lspci")
        .args(["-mm", "-nn"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| parse_lspci(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default();
    if gpus.is_empty() {
        gpus = gpus_from_sys();
    }
    Hardware {
        cpu: parse_cpuinfo(&std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default()),
        ram: mem_total_bytes(),
        gpus,
        network: network_adapters(),
        firmware: firmware(facts),
    }
}

/// Hardware-specific packages worth installing (all optional; the installer
/// skips what the image or offline repo does not have).
pub fn recommended_packages(hw: &Hardware) -> Vec<String> {
    let mut v = Vec::new();
    match hw.cpu.vendor.as_str() {
        "intel" => v.push("intel-microcode".to_string()),
        "amd" => v.push("amd64-microcode".to_string()),
        _ => {}
    }
    if hw.network.iter().any(|n| n.kind == "wifi") {
        v.push("wpasupplicant".into());
    }
    if hw.firmware.virtual_machine {
        v.push("spice-vdagent".into());
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpuinfo() {
        let t = "processor\t: 0\nvendor_id\t: GenuineIntel\nmodel name\t: Intel(R) Core(TM) i5-8250U\nprocessor\t: 1\nvendor_id\t: GenuineIntel\nmodel name\t: Intel(R) Core(TM) i5-8250U\n";
        let c = parse_cpuinfo(t);
        assert_eq!(c.vendor, "intel");
        assert_eq!(c.threads, 2);
        assert!(c.model.contains("i5-8250U"));
        assert_eq!(parse_cpuinfo("vendor_id: AuthenticAMD\nprocessor: 0\n").vendor, "amd");
    }

    #[test]
    fn lspci() {
        let t = "00:02.0 \"VGA compatible controller [0300]\" \"Intel Corporation [8086]\" \"UHD Graphics 620 [5917]\" -r07 \"Lenovo [17aa]\" \"x [2255]\"\n\
                 01:00.0 \"3D controller [0302]\" \"NVIDIA Corporation [10de]\" \"GP108M [GeForce MX150] [1d12]\" -ra1 \"Lenovo [17aa]\" \"x [2255]\"\n\
                 00:14.0 \"USB controller [0c03]\" \"Intel Corporation [8086]\" \"x [9d2f]\" -r21 \"a [1]\" \"b [2]\"\n";
        let g = parse_lspci(t);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].vendor, "intel");
        assert_eq!(g[1].vendor, "nvidia");
        assert!(g[1].name.contains("NVIDIA"));
    }

    #[test]
    fn secure_boot_var() {
        assert_eq!(secure_boot_from_efivar(&[6, 0, 0, 0, 1]), Some(true));
        assert_eq!(secure_boot_from_efivar(&[6, 0, 0, 0, 0]), Some(false));
        assert_eq!(secure_boot_from_efivar(&[]), None);
    }

    #[test]
    fn recommendations() {
        let hw = Hardware { cpu: Cpu { vendor: "amd".into(), ..Default::default() }, network: vec![NetAdapter { kind: "wifi".into(), ..Default::default() }], ..Default::default() };
        assert_eq!(recommended_packages(&hw), vec!["amd64-microcode", "wpasupplicant"]);
    }

    #[test]
    fn live_detection_does_not_panic() {
        let f = Facts { efi: false, arch: "x86_64".into(), ram_bytes: 1 };
        let hw = detect(&f);
        assert!(hw.ram > 0);
    }
}
