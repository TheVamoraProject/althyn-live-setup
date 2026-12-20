# althyn-live-setup

Althyn's live setup app with a **built-in system installer** (replaces the old
separate `/opt/vamora/installer` binary). Standalone Cargo project; the binary is
still called `althyn-setup`, so the session runner works unchanged.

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

UI collects one JSON config ("GlobalStorage"); a root helper (`althyn-setup --run-install`,
started with `sudo -n`, falling back to `pkexec`) runs an ordered job queue and streams
JSON-line progress that the UI polls:

partition → format → mount → unpackfs (rsync from the mounted live squashfs, with progress)
→ machine-id → fstab (UUIDs) → locale + timezone → keyboard → users | oem-prepare
→ live-cleanup (purge live-boot/live-config) → initramfs (explicit RESUME) → bootloader
(grub-install, os-prober enabled when other systems exist) → umount.

Everything runs in a chroot of the new system; failures unmount everything.

Launching the UI:

    althyn-setup             # welcome pages, then the installer
    althyn-setup --install   # open the installer page directly

"Install alongside" probes every partition (partition type, filesystem, and a short
read-only mount for `Windows/System32`, `/etc/os-release`, `EFI/` vendor folders), shows
the systems found on a disk bar, and lets you drag the boundary to take space from a
shrinkable partition (ext2/3/4, NTFS) or from free space. macOS, BitLocker, btrfs/xfs and
hibernated Windows are shown but explain why they cannot be shrunk.

Helper modes (no Qt needed; build with `--no-default-features`):

    althyn-setup --probe                  # disks + facts as JSON
    echo '{...}' | althyn-setup --plan    # validate + show the partition plan
    echo '{...}' | althyn-setup --run-install [--dry-run]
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

    cargo test --no-default-features      # planner, parsers, config, job helpers
    cargo build                           # full app (Qt 6.5+, cxx-qt)

Env switches for tests: `ALTHYN_FORCE_FIRMWARE=efi|bios`, `ALTHYN_ALLOW_LOOP=1` (list loop
devices), `ALTHYN_ALLOW_NONLIVE=1`, `ALTHYN_SETUP_MODE=live|oem|installed`,
`ALTHYN_SETUP_DRY=1` (UI runs the helper with `--dry-run`).

Verified on a loop-device disk with a stub root image: BIOS erase, OEM, alongside (ext4 shrink),
manual, and a UEFI dry run. **Not verified on real hardware / a real Debian image.**

## Known limits

* Manual mode is a GParted-style editor (see below). Changes are queued and written when the installation
  starts, not immediately like GParted's Apply. Moving/resizing: ext2/3/4, NTFS, btrfs (shrink+grow), xfs (grow only),
  swap, unformatted; FAT/exFAT/f2fs/jfs cannot be resized (they can be moved, copied, formatted). Extended/logical
  partitions can be resized but not moved. Copy needs a free area at least as large as the source.
* Alongside shrinks ext2/3/4 and NTFS only, primary partitions only on MBR; NTFS must be clean
  (no hibernation/fast-startup state).
* Display-manager autologin config (gdm3/lightdm/sddm) is written per their docs but untested here.
* No encryption, no btrfs subvolumes, no secure-boot handling beyond what `grub-install` does.

## v0.3 additions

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

## Partition editor (manual mode)

`Manual` opens a window with GParted's layout in the VamUI style: device chips, toolbar (New, Delete, Resize/Move,
Copy, Paste, Format to, Label, Flags, Check, Use as, New table, Undo, Clear all), graphical disk bar (extended
partitions contain their logicals, unallocated areas hatched), partition table (Partition / File System / Mount Point /
Label / Size / Used / Unused / Flags), right-click menu, Resize/Move dialog with draggable ends and the three
"free space preceding / new size / free space following" fields, and a pending-operations list with undo.
Logic: `src/qml/PartModel.js` (replays the operation list, validates, emits the `manual` config);
`layout.rs` validates again and `jobs.rs` executes (shrink -> move -> grow -> create -> copy -> label/flags -> mkfs).
Used/Unused need `tune2fs`/`ntfsresize` (or a mounted filesystem); other filesystems show a dash.

## Translations

`src/qml/I18n.js` holds the installer/OEM-setup strings for 28 languages (same list as the welcome
screen). Keys are the English strings used in `InstallerFlow.qml` (`flow.T("...")`, `flow.F("... {0}", x)`);
a missing string falls back to English. Arabic, Hebrew and Persian mirror the layout (RTL).
Not translated (still English): the manual partition editor, shrink-reason notes, and text that
comes from the Rust helper (plan summary, warnings, errors). "Try" leaves the setup app immediately.

The installer pages (and the OEM first-boot setup) use almost the whole window instead of the small welcome card.
After an OEM install made from the live session (seller, not end customer) the final page shows a small
"Shut down instead" link under the restart button.

## OEM first-boot flow

After the hello and language pages: country/region, keyboard, timezone (only when the country has several),
appearance (text and icon size, previews live through `display.scale`), quick start (phones/tablets, placeholder),
Wi-Fi (skippable), cellular/eSIM (phones, placeholder), data and privacy, account, face/fingerprint unlock (only when
Howdy + a camera or an fprintd reader exists), automatic overnight updates, Vano/VamoraAI, Screen Time, light or dark
(previews live), then the finish step. Phone/tablet comes from `vamorasys device get form_factor`
(`ALTHYN_FORM_FACTOR=phone` forces it for testing).

The choices are written for the new user at the end with `vamorasys settings set`: `display.scale`, `appearance.theme`,
`region.country`, `updates.auto_install`, `ai.vano_enabled`, `ai.key_enabled`, `screentime.enabled`,
`security.biometrics`, `privacy.notice_reviewed`. **These keys need the patched VamoraSys** (`database.rs` gains
the `region`, `updates`, `ai`, `screentime`, `security` and `privacy` tables); without it the writes are ignored.
Automatic updates also write `/etc/apt/apt.conf.d/20auto-upgrades`. Howdy enrolment runs once at the end; fingerprints
are added later in Settings.
