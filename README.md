# althyn-live-setup

Althyn's live setup app with a **built-in system installer** (replaces the old
separate `/opt/vamora/installer` binary). Standalone Cargo project; the binary is
still called `althyn-setup`, so the session runner works unchanged.

## Current status

The core installer engine is in good shape and has been validated locally with the
project's non-Qt test target. This repo is primarily the CLI/engine + Qt app
bundle; the real image overlay lives under `image-overlay/` and is used when
building the VamoraOS live image.

## Quick start

Install the Rust toolchain (stable is sufficient for the current codebase), then
run the project checks:

```bash
curl https://sh.rustup.rs -sSf | sh -s -- -y
source "$HOME/.cargo/env"
cd /path/to/althyn-live-setup
cargo test --no-default-features
```

This was verified successfully in the current environment with the current stable
Rust toolchain (`rustc 1.99.1`).

For a CLI-only build without the Qt UI:

```bash
cargo build --no-default-features
```

For the full Qt/QML app, install the Qt 6 dev packages for your distro and then:

```bash
cargo build
```

Typical Debian/Ubuntu packages needed for the Qt UI include `qt6-base-dev`,
`qt6-declarative-dev`, `qt6-tools-dev`, and `qt6-tools-dev-tools`.

## Screenshots

<p align="center">
  <img src="src/qml/assets/Preview.png" alt="Desktop welcome screen preview" width="72%">
  <img src="src/qml/assets/Mobile%20Preview.png" alt="Mobile welcome screen preview" width="24%">
</p>

## What it does

* Live session: welcome → language → terms → **Install / Try**.
  *Install* opens the installer pages (`src/qml/InstallerFlow.qml`, functional, unstyled):
  type → disk & method → keyboard → timezone → account → review → progress → restart.
* **Partitioning** (all three): erase whole disk (recommended), install alongside
  (shrink an ext2/3/4 or NTFS partition, or use free space), manual (use existing partitions).
  Erase/alongside create ESP (UEFI) or bios_grub (BIOS+GPT), root (ext4/xfs/btrfs) and a
  **swap partition sized from RAM** (Calamares rule: ≤4 GiB RAM → 2×, ≤8 GiB → 8 GiB, more → RAM;
  capped at 8 GiB and 10 % of the space unless "hibernation" is ticked; skipped if it does not fit).
* **Two install types**
  * *Normal*: the installer collects keyboard, timezone, account, hostname (+ autologin).
  * *OEM*: only partitioning is asked. The installed system has a temporary autologin user
    `althyn-oem` and `/etc/althyn/oem-pending`; on first boot the session runner starts
    `althyn-setup`, which detects OEM mode and asks language, keyboard, timezone and account,
    applies them, deletes the temporary user and reboots.

## How it works (modelled on Calamares)

UI collects one JSON config ("GlobalStorage"); a root helper (`althyn-setup --install`,
started with `sudo -n`, falling back to `pkexec`) runs an ordered job queue and streams
JSON-line progress that the UI polls:

partition → format → mount → unpackfs (rsync from the mounted live squashfs, with progress)
→ machine-id → fstab (UUIDs) → locale + timezone → keyboard → users | oem-prepare
→ live-cleanup (purge live-boot/live-config) → initramfs (explicit RESUME) → bootloader
(grub-install, os-prober enabled when other systems exist) → umount.

Everything runs in a chroot of the new system; failures unmount everything.

Helper modes (no Qt needed; build with `--no-default-features`):

    althyn-setup --probe                  # disks + facts as JSON
    echo '{...}' | althyn-setup --plan    # validate + show the partition plan
    echo '{...}' | althyn-setup --install [--dry-run]
    echo '{...}' | althyn-setup --oem-finish [--dry-run]

Config examples: see `src/installer/config.rs` (`InstallConfig`, `OemFinishConfig`).

## Image requirements (Debian 13/14 live-build)

Packages in the live image: `parted fdisk dosfstools e2fsprogs rsync squashfs-tools util-linux
grub-efi-amd64 (or -arm64) grub-pc os-prober locales ntfs-3g xfsprogs btrfs-progs sudo`,
live-boot with `filesystem.squashfs`, a display manager (gdm3, lightdm or sddm) for autologin,
and passwordless sudo for the live user (or polkit/pkexec).

## Safety

* Refuses to run unless booted from live media (`ALTHYN_ALLOW_NONLIVE=1` overrides, for tests).
* Refuses disks with mounted partitions/active swap and the live medium itself.
* Erasing needs an explicit confirmation tick in the UI.

## Testing

The project is validated with the non-Qt engine tests, which cover config parsing,
planner/layout logic, hardware probing, validation, and job helpers:

```bash
cargo test --no-default-features
```

This is the recommended baseline check for CI and local validation. It passed in
this environment.

Optional build checks:

```bash
cargo build --no-default-features      # CLI/helper only
cargo build                           # full Qt/QML app (requires Qt 6 dev tooling)
```

Env switches for tests: `ALTHYN_FORCE_FIRMWARE=efi|bios`, `ALTHYN_ALLOW_LOOP=1` (list loop
devices), `ALTHYN_ALLOW_NONLIVE=1`, `ALTHYN_SETUP_MODE=live|oem|installed`,
`ALTHYN_SETUP_DRY=1` (UI runs the helper with `--dry-run`).

The code paths above have been exercised in a loop-device test setup (BIOS erase,
OEM, alongside ext4 shrink, manual layout, and a UEFI dry run). **Not verified on
real hardware / a real Debian image.**

## Known limits

* Manual mode uses existing partitions only (no create/delete/resize inside the installer).
* Alongside shrinks ext2/3/4 and NTFS only, primary partitions only on MBR; NTFS must be clean
  (no hibernation/fast-startup state).
* Display-manager autologin config (gdm3/lightdm/sddm) is written per their docs but untested here.
* No btrfs subvolumes or secure-boot handling beyond what `grub-install` does.

## Current installer feature set

* **Layouts**: erase / alongside / manual; root ext4, btrfs or xfs; optional separate `/home` (own filesystem); swap sized from RAM; per-partition filesystem and encryption in manual mode; MBR limited to 4 primaries (swap, then /home, are dropped first).
* **Encryption** (optional): LUKS2 on root, `/home` and swap, unencrypted 1 GiB `/boot`. One passphrase unlocks root; the other containers use key files stored in the encrypted root (`/etc/crypttab`). Needs `cryptsetup` on the live system and `cryptsetup-initramfs` in the image.
* **Boot**: BIOS (MBR, or GPT + bios_grub), UEFI (ESP created or reused), stale `Althyn` firmware entries removed before `grub-install`, boot order checked, os-prober for dual boot, extra kernel parameters and menu timeout.
* **Hardware** (`--probe`): CPU, RAM, GPU, disks, network adapters, firmware type, Secure Boot, VM detection. Drives microcode/Wi-Fi package suggestions.
* **Network**: status, Wi-Fi scan/join (`nmcli`), saved connections copied to the new system, offline mode (extra packages only from a local repo: `network.repo` or `/run/live/medium/pool`, an apt repository with a `Packages` index).
* **Packages / advanced**: groups (`group:development`, ...) and free package names, microcode, SSH, firewall, kernel parameters, GRUB timeout. Missing packages become warnings, never silent.
* **Validation** (before any write): needed tools, root size vs image size, firmware/bootloader compatibility, image contents (kernel, GRUB modules, cryptsetup-initramfs, os-prober, session file), component list.
* **Component list**: put `/etc/althyn/components` in the image, one line each: `path /usr/bin/...` or `pkg <name>`. Missing entries stop the install (this is how Althyn / VamoraSys completeness is enforced).
* **Verification** (before the completion screen): kernel + initramfs, fstab UUIDs resolve, grub.cfg has a bootable entry for the root, boot code present (MBR signature / EFI files + firmware entry), crypttab + cryptsetup in initramfs, user exists, `dpkg --audit`, component list again.
* **Failures**: `error` + `failure` events with whether the disk was modified and what to do; everything is unmounted and LUKS mappings closed; `althyn-setup --cleanup` (and every new install start) releases leftovers.
* Helper modes added: `--net-status`, `--wifi-list`, `--wifi-connect`, `--cleanup`.

## Using it with the VamoraOS live-build tree

`image-overlay/` holds what the image needs (checked against github.com/TheVamoraProject/VamoraOS):

* `package-lists/installer.list.chroot` → `config/package-lists/`. The current tree installs **no** `grub-*`, `os-prober`, `efibootmgr`, `cryptsetup-initramfs`, `btrfs-progs`, `xfsprogs`, `ntfs-3g`, `rsync` or `sudo`, so an installed copy could not get a bootloader. Without this file the installer refuses to start (pre-flight error).
* `includes.chroot/etc/althyn/components` → `config/includes.chroot/etc/althyn/`. Lists the real Althyn/VamoraSys files and packages the image must contain.
* The session is `vamora` (X11, `xsessions/vamora.desktop`). The default is now `vamora`; GDM autologin is rewritten in `/etc/gdm3/custom.conf` **and** `/etc/gdm3/daemon.conf.d/*.conf`, because the image sets `AutomaticLogin=user` in both.
* `install.desktop` currently runs `vaminstall`; point it at this app instead (`vamora-welcome`).
