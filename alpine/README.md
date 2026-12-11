# Tripppin on Alpine

Tripppin is a minimal Alpine Linux system whose desktop is Hyprland with the Tripppin shell (top bar, dock, Ask, Files, Apps, Settings and web widgets). If the desktop can't start, or you pick "classic", a plain sway session with one full-screen terminal takes over.

Priorities, in order: speed on low-power devices, small image, a strong AI harness.

## What is in the image

| Part | Choice | Why |
|---|---|---|
| Base | Alpine 3.24.4 (musl, OpenRC, busybox), pinned by container digest and aports commit | smallest sane base; boots in seconds |
| Kernel | `linux-lts` 6.18 | long-term support, small, supports 2025 laptops; `linux-stable` (7.x) is one line away in `mkimage/mkimg.tripppin.sh` if a new machine needs it |
| Compositor | `sway`, stripped config (`packages/tripppin-base/sway.conf`) | `cage` runs one app only; sway gives Super+Tab switching with no bars, borders or titles |
| Terminal | `foot` | fast, Wayland-native, truecolor, sixel, SGR mouse; the font and colours are ours |
| Font | JetBrains Mono, DejaVu Sans Mono as fallback (braille, symbols) | a few MB in total |
| Seat/session | `seatd` (no elogind, no PAM session stack) | lightest thing sway needs |
| Network | `iwd` (Wi-Fi) + `dhcpcd` + `openresolv`, `chrony` | no NetworkManager |
| Audio | `pipewire` + `wireplumber` + `pipewire-pulse` | speakers, mic for dictation, Bluetooth audio via `bluez` |
| GPU | `mesa` Vulkan: intel (x86 only), radv, virtio, lavapipe; dri gallium | |
| Firmware | subset: amdgpu, i915, xe, intel (iwlwifi, SOF audio), ath10k/11k/12k, rtlwifi, rtw88/89, mediatek, brcm, qca, rtl_bt | not the whole linux-firmware |
| AI | `llama.cpp` (Vulkan, runtime CPU dispatch), `whisper.cpp` (CPU), `trip` | built from pinned tags; models are downloaded on first boot by `trip` from `models/catalog.toml` |
| Extras | `doas`, `openssh` (off by default), `tzdata`, `ca-certificates`, `curl`, `btrfs-progs`, `brightnessctl` | |

Session: autologin on tty1 (busybox `getty -l`) logs in the user `trip`; `/etc/profile.d/tripppin.sh` runs `/usr/libexec/tripppin/session`, which starts Hyprland and the Tripppin shell. Three quick failures in a row (or `~/.config/tripppin/session` containing `classic`) start `sway` instead: one full-screen `foot` terminal that says why the desktop isn't running.

Fallback (sway) keys: `Super+Tab` next window, `Super+Q` close, `Super+Enter` another terminal. Local sway overrides go in `/etc/tripppin/sway.d/*.conf`.

Default login on the live ISO: user `trip`, password `tripppin`. On an installed system the primary user is whoever the installer created (`/etc/tripppin/user`); `doas` asks for that user's password. The one exception is `/usr/bin/trip-root` (wheel, no password), which only installs or removes packages by name, updates, starts/stops a fixed list of services, and restarts or powers off; the desktop uses it for Apps, Updates and the AI's package and service tools.

## Build

Needs podman with a rootful connection (`PODMAN_CONNECTION`, default `tripppin-build-root`). On an Apple Silicon Mac the podman machine is arm64, so aarch64 builds natively; x86_64 builds run under emulation (slow), CI builds x86_64 natively.

```sh
alpine/build-packages.sh aarch64      # tripppin-base, trip, llama-cpp-vulkan, whisper-cpp -> alpine/out/repo/aarch64
alpine/build-iso.sh aarch64           # hybrid UEFI ISO -> alpine/out/iso/aarch64/
```

`build-packages.sh` accepts package names to rebuild just those (`alpine/build-packages.sh aarch64 tripppin-base`). The first build of `trip` and llama.cpp takes a while (about 10 and 25 minutes on an M-series podman VM); the cargo registry is cached in a podman volume.

Pins: the builder container is `alpine@sha256:1829...` (3.24.4) and aports is checked out at the `v3.24.4` release commit (`alpine/build/Containerfile`). llama.cpp `v1.0.0` and whisper.cpp `v1.9.6` are pinned by sha512 in their APKBUILDs. Upstream reference: `alpine-standard-3.24.4-aarch64.iso` sha256 `c0e2e9a8...` (we do not use it, only mkimage).

### Signing

The apk repository and the ISO's modloop are signed. Locally `build-packages.sh` generates a throwaway RSA key in `alpine/out/keys/` (git-ignored; never commit a private key). In CI set `ABUILD_PRIVKEY=/path/to/key` from a secret; the matching public key is installed as `/etc/apk/keys/tripppin.rsa.pub` on the image. `alpine/keys/` is reserved for the real public key once it exists.

## Test in QEMU (Apple Silicon)

```sh
brew install qemu
alpine/qemu.sh iso          # VNC on localhost:5901, monitor socket alpine/out/qemu-mon.sock, serial in alpine/out/serial.log
echo "screendump /tmp/shot.ppm" | nc -U alpine/out/qemu-mon.sock
```

## Install to disk

Boot the USB stick (UEFI). The desktop opens the installer full screen (`tripppin-desktop installer`); closing it lets you try the system first. The wizard (mouse and keyboard):

1. disk: internal disks only (never the stick you booted from, nothing under 8 GB), with model, size and what is on it; the largest is pre-selected
2. Wi-Fi: optional, skipped when already online; the network is kept on the installed system
3. region: time zone and keyboard, pre-guessed from your connection when online, searchable lists; the keyboard applies at once
4. you: name, user name (from the name), password with strength and match, computer name
5. confirm: one red pane, "Everything on <disk> will be erased", then `[ erase and install ]`
6. progress (steps tick, eighth-block bar; cannot be cancelled once the disk is written) and done ("take out the USB stick", `[ restart ]`)

The backend is `/usr/bin/trip-install` (`alpine/packages/tripppin-base/install.sh`), non-interactive:

```sh
doas trip-install --disk /dev/vda --user ann --name "Ann Lee" --hostname tripppin \
    --keyboard us --timezone UTC --wifi --password-stdin     # password: first line of stdin
```

It prints `STEP <partition|format|system|bootloader|account>`, `PROGRESS <0-100>`, `INFO`, `ERROR`, `DONE`; tool output goes to `/tmp/trip-install.log`. It refuses non-UEFI boots, disks under 8 GB, the disk holding the live medium and disks with anything mounted. The password only travels over the pipe into `chpasswd` inside the chroot; it refuses the live password `tripppin` (except with `--test-login`, used only by the unattended test install) and fails unless root ends up locked. It makes an EFI partition and a btrfs partition (`@`, `@snapshots`), installs the packages from the stick (without internet; it falls back to the network for anything missing), sets up GRUB, creates your user (wheel, doas) and removes the live `trip` user. `/etc/tripppin/user` names the primary user; the console autologins that user into `trip home`. Only the live image's apkovl adds `/etc/doas.d/zz-live-installer.conf` (`permit nopass trip as root cmd /usr/bin/trip-install`, plus reboot and poweroff); the installed system has no such rule.

## Channels, updates and rollback

`/etc/tripppin/channel` holds one word: `stable`, `beta` or `nightly` (default `nightly`; an ISO writes the channel it was built for). `doas trip-update --channel beta` switches (and updates); `trip-update --channel` prints it. R2 layout: nightly keeps the original paths (`repo/v3.24/tripppin`, `latest/`, `latest.json`); beta and stable live under `repo/<channel>/v3.24/tripppin`, `<channel>/latest/`, `<channel>/latest.json`. `iso.yml` publishes nightly from `main`, beta from tags `vX.Y.Z-beta.N` / `-rc.N`, stable from tags `vX.Y.Z`.

On a btrfs install (every new install) `trip-update` takes a snapshot `/.snapshots/pre-update-<time>` before `apk upgrade`, keeps the last three, and regenerates the boot menu: each snapshot gets an entry "Tripppin (before update <time>)" (`/etc/grub.d/41_tripppin_snapshots`). Pick one to start the old system; `doas trip-update --restore pre-update-<time>` makes it permanent (the system you were running is kept as `@broken-<time>`). Installs made on ext4 keep working and update without snapshots.

## Checks and image variants

- `alpine/smoke.sh boot ISO ARCH` boots the ISO in QEMU (kernel taken from the ISO, so the command line carries `tripppin.smoke`) and waits for `SMOKE-PASS` from `/usr/libexec/tripppin/smoke`: trip-runtime, seatd and dbus up, the doas rules the shell uses, `trip hw`, and Hyprland, `tripppin-desktop shell` and `widgets` alive and not spinning. `iso.yml` runs it on the x86_64 ISO before anything is published.
- `alpine/smoke.sh install ISO ARCH OUT.qcow2` runs the installer unattended (`tripppin.autoinstall=/dev/vda`, user `trip`, password `tripppin`) and writes the qcow2.
- `alpine/shot-smoke.sh` builds the desktop on Alpine (musl) and runs `tripppin-desktop {ask,files,apps,settings} --shot` under headless sway at 1280x720 and 1920x1080 (the `musl` job in `ci.yml`).
- Variants, built only on tags and manual runs: `TRIPPPIN_VARIANT=full alpine/build-iso.sh ARCH` makes the offline ISO (starter model from `models/catalog.toml` tier `cpu-16`, about 3.2 GB, plus playerctl and power-profiles-daemon; the installer copies the model and installs the apps without a network); `disk` jobs publish `tripppin-<arch>.qcow2` and `.raw.xz`.
- ARM64 boards: the aarch64 ISO and disk image carry the Mesa Vulkan drivers for Raspberry Pi (`mesa-vulkan-broadcom`) and Rockchip/Mali (`mesa-vulkan-panfrost`). They boot on Pi 4/5 and RK3588 boards that have UEFI firmware (pftf/RPi UEFI, edk2-rk3588); a board-specific kernel image is not built.
- NVIDIA: the proprietary CUDA driver is glibc-only and cannot run on Alpine (musl), so there is no CUDA package. `mesa-vulkan-nouveau` (NVK) is on the x86_64 images, and `llama-cpp-vulkan` uses it.

## Measured (aarch64, QEMU with HVF, 4 GB RAM, 4 cores)

| What | Result |
|---|---|
| ISO size | 604 MiB (target was about 500). About 265 MB of it is the kernel modloop, 128 MB the `linux-lts` apk the installer needs, 91 MB the trimmed firmware, 24 MB llama.cpp. Next cuts: drop firmware families, ship the kernel once. |
| Installed size | 601 MB used on btrfs with zstd compression (746 MiB of packages, 238 packages) |
| Boot to the home terminal | about 14 s from QEMU start on the live ISO (including about 3 s of UEFI), about 12 s from the installed disk |
| RAM at the home terminal | 88 MB used of 3.9 GB (sway, foot, seatd, dbus, iwd, bluez, dhcpcd, chrony) |

Checked on screen (screenshots in the build notes): UEFI boot, OpenRC services, autologin on tty1, sway starts, foot full screen in JetBrains Mono, `trip` falls back to a shell (`trip home` does not exist yet), a second window opens full screen, Super+Tab and Super+Esc switch, `llama-server --version` runs with runtime CPU variants and the Vulkan backend library present, `iwctl`, `bluetoothctl`, pipewire present, `trip-install` installs to a blank disk and the installed system boots to the same terminal. Vulkan shows no device in QEMU (no llvmpipe on purpose, see below); wlroots falls back to pixman there.

Notes: no `mesa-dri-gallium` or lavapipe (they pull in llvm, 65 MB); wlroots uses Vulkan (anv, radv) on real GPUs and pixman in VMs. A full-screen window blocks sway focus changes, so the bindings drop full screen, move focus, and restore it. `/boot/efi` is in fstab but vfat is not loaded early on the installed system, so the mount can be skipped; load `vfat` in `/etc/modules`.

## Layout

```
alpine/
  build/Containerfile        pinned builder (alpine + abuild + aports mkimage)
  build-packages.sh          abuild the packages in the builder
  build-iso.sh               mkimage the ISO
  mkimage/                   mkimg.tripppin.sh profile and genapkovl (the live /etc)
  packages/                  APKBUILDs: tripppin-base, trip, llama-cpp-vulkan, whisper-cpp
  install.sh                 disk installer (UEFI, btrfs)
  qemu.sh                    QEMU/HVF runner for the Mac
```

## Not done yet

- A login screen inside the TUI.
- Real signing key and a hosted apk repository (`pkgs.trippp.in`); CI jobs.
- x86_64 build verified in CI (the aarch64 build is what has been run here).
- Retiring the Fedora/Plasma image (`os/`, `crates/ui`).
