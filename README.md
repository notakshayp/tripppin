<picture>
  <source media="(prefers-color-scheme: dark)" srcset="brand/readme/dark.jpg">
  <img src="brand/readme/light.jpg" alt="Tripppin: the power mark drawn on grid paper beside the words “Say it.”, a readout (system, model, asks) and a field that reads “why is the wi-fi so slow?”">
</picture>

<h1 align="center">tripppin</h1>

<p align="center">
  <b>An operating system you talk to.</b>
</p>

<p align="center">
  <a href="https://trippp.in">trippp.in</a> ·
  <a href="https://trippp.in/install">install</a> ·
  <a href="docs/PLAN.md">plan</a> ·
  <a href="https://github.com/notakshayp/tripppin-web">website</a>
</p>

<p align="center">
  <a href="https://github.com/notakshayp/tripppin/actions/workflows/ci.yml"><img src="https://github.com/notakshayp/tripppin/actions/workflows/ci.yml/badge.svg" alt="ci"></a>
  <a href="https://github.com/notakshayp/tripppin/actions/workflows/iso.yml"><img src="https://github.com/notakshayp/tripppin/actions/workflows/iso.yml/badge.svg" alt="iso"></a>
</p>

---

## What it is

Say what you want. It works out the steps, shows you each one, and stops to ask before anything risky. Then it finishes the job.

| | |
|---|---|
| `SYSTEM` | A Linux distribution built on Alpine |
| `DESKTOP` | Hyprland, with our own shell: bar, dock, Ask, Files, Apps, Settings, web widgets |
| `MODEL` | Runs on your computer, sized to it. Or bring a cloud key |
| `ASKS` | Before installing, deleting, overwriting, services, settings |
| `WRITTEN IN` | Rust, everything we write |
| `DOWNLOAD` | 757 MB for PC, 713 MB for ARM |

It's a side project that got out of hand. We're building it in the open, one evening at a time.

## Why it looks like this

<img src="brand/readme/allow.jpg" alt="The Allow step: the ring two thirds drawn with an orange spark, the word “Allow.” and two keys, Allow and Keep as is" width="100%">

We love [Teenage Engineering](https://teenage.engineering). Their instruments feel like tools: every control is labelled, nothing is there to decorate, and there's still a sense of play. Tripppin borrows that, plus the look of technical drawings and printed manuals.

- **Grid paper and hairlines.** Sharp corners, no glass, no gradients.
- **One signal colour.** Orange means it needs you. Green is the AI, and the spark in the logo.
- **Labels you can read.** Mono labels in capitals, set out like a readout.
- **Big, tight type** for the one thing that matters on each screen.
- **Motion that's precise.** Short and eased, never bouncy. Things draw themselves; nothing wobbles.

The lock screen came first and set the standard for everything else, the website included.

## Work log

**20 Nov:** Day one. A tiny Alpine, one full-screen text interface, and the logo: a power symbol with a spark where its line would be.

**25 Nov:** Tried a restyled KDE Plasma. It was still someone else's desktop.

**26 Nov:** Back to text. The whole OS as one terminal app, mouse and all.

**3 Dec:** The AI learns to finish things: it makes a plan, keeps a notebook, researches when it doesn't know, opens apps and asks before anything risky.

**4 Dec:** Went graphical. Hyprland, our own shell and apps in the Industrial look, light and dark. The AI now reads what each model can do, so small models get more help and big ones get more room. The website was redrawn as a blueprint.

More in [`docs/PLAN.md`](docs/PLAN.md).

## Try it

ISOs for x86_64 and aarch64 (the ARM one runs natively in UTM on Apple Silicon) are at [trippp.in](https://trippp.in) and on the [`nightly`](https://github.com/notakshayp/tripppin/releases/tag/nightly) pre-release. Write one to a USB stick and boot it. It starts straight into the desktop (user `trip`, password `tripppin`), and **Install** puts it on the disk. Checksums are in `SHA256SUMS-<arch>`, signed with [`cosign.pub`](cosign.pub). Details: [trippp.in/install](https://trippp.in/install) and [`alpine/README.md`](alpine/README.md).

## Layout

```
crates/
  hwdetect/   reads memory, CPU and GPUs; picks the model tier
  trip/       the agent, models, store and the `trip` command (ask, do, model, store, dictate, hw, logo)
  desktop/    `tripppin-desktop`: the shell, Ask, Files, Apps, Settings, installer, lock
  widgets/    web widgets (HTML/JS) in layer-shell hosts
models/
  catalog.toml   which model each hardware tier gets
alpine/
  packages/      our APKBUILDs (tripppin-base, trip, llama.cpp, whisper.cpp, firmware)
  mkimage/       the ISO profile and its initial /etc
  build-packages.sh, build-iso.sh, install.sh, qemu.sh
.github/workflows/
  ci.yml      fmt, clippy, tests on x86_64 and arm64; licences and advisories
  iso.yml     builds the x86_64 and aarch64 ISOs, signs them, nightly release + R2
brand/        the logo (static, theme-aware, animated), avatars, README images
docs/         plan and research notes
site/         plan pages (static HTML)
```

## Develop

Needs Rust (stable, 1.89 or newer).

```bash
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
cargo run -p trip -- logo        # works anywhere
cargo run -p trip -- hw          # Linux only; macOS prints an error
```

On macOS you can still lint the Linux-only code:

```bash
rustup target add x86_64-unknown-linux-gnu
cargo clippy --workspace --all-targets --target x86_64-unknown-linux-gnu -- -D warnings
```

## Build the OS

Needs podman. Packages, then the ISO, then boot it:

```bash
alpine/build-packages.sh aarch64
alpine/build-iso.sh aarch64
alpine/qemu.sh iso
```

CI builds both architectures on every push to `main` that touches `alpine/`, `crates/` or `models/`, and publishes them.

## Brand

| File | Use |
|---|---|
| [`brand/logo.svg`](brand/logo.svg) | The mark in ink, for light backgrounds |
| [`brand/logo-themed.svg`](brand/logo-themed.svg) | Switches between light and dark with the viewer's theme |
| [`brand/logo-animated.svg`](brand/logo-animated.svg) | The intro: the spark first, then the ring draws itself |
| [`brand/social/`](brand/social) | Avatars and banners |
| [`brand/readme/`](brand/readme) | The images on this page, taken from trippp.in |

The power symbol with a spark where its line would be: switch it on, and there's intelligence inside. One colour (ink or paper) with a green spark. Don't outline it, add effects or separate the spark from the ring. Every raster (social images, app icon, wallpapers, boot splash, terminal frames) comes from `scripts/brand-assets.sh`.

## Rules

- Everything we write is Rust. Use a proven library when it's the best implementation; don't glue whole apps together.
- Keep code Apache-2.0 compatible. Don't link GPL libraries; call GPL tools as separate processes.
- Pin everything: base image digests, toolchains, model files. Updates arrive as PRs.
- Every PR keeps `ci.yml` green: fmt, clippy `-D warnings`, tests and `cargo deny`.
- Update `docs/PLAN.md` in the same PR as the work it tracks.

## Licence

Apache-2.0. See [`LICENSE`](LICENSE).
