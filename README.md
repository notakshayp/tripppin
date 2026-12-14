<p align="center">
  <img src="brand/readme/hero.svg" alt="The Tripppin mark drawing itself on grid paper" width="100%">
</p>

<h1 align="center">tripppin</h1>

<p align="center">
  <b>An operating system you talk to.</b>
</p>

<p align="center">
  <a href="https://trippp.in">trippp.in</a> ·
  <a href="https://trippp.in/install">install</a> ·
  <a href="docs/PLAN.md">plan</a>
</p>

---

## What it is

Tell your computer what you want, in your own words. It shows you each step, asks before anything risky, and gets it done.

A Linux with its own desktop and an AI that runs on your computer. Free and open source.

## Desktop design

The desktop uses a plain warm background, Inter type and flat icons. Light and dark themes use the same layout. Mint highlights the current action and red marks destructive actions. Existing appearance settings stay available.

- Give the main value or action the most space. Use sentence case and keep secondary details quiet.
- Leave room between widgets. Avoid nested panels, heavy borders and repeated titles.
- Show the proposed tile position during a drag. Move the window on release.
- Keep controls usable at narrow widths. Provide tooltips for icon actions.

See [the widget design guide](docs/WIDGET-DESIGN.md) for the same conventions in generated widgets.

## Try it

Download it from [trippp.in](https://trippp.in), put it on a USB stick and start your computer from it. It opens straight into the desktop, and **Install** puts it on your disk. Step by step: [trippp.in/install](https://trippp.in/install).

## For developers

<details>
<summary>Layout, building, brand and rules</summary>

### Layout

```
crates/
  hwdetect/   reads memory, CPU and GPUs; picks the model tier
  trip/       the agent, models, store and the `trip` command (ask, do, model, store, dictate, hw, logo)
  desktop/    `tripppin-desktop`: the shell, Ask, Files, Apps, Settings, installer, lock
  widgets/    web widgets (HTML/JS) in layer-shell hosts
models/
  catalog.toml   which model each hardware tier gets
alpine/
  packages/      the APKBUILDs (tripppin-base, trip, llama.cpp, whisper.cpp, firmware)
  mkimage/       the ISO profile and its initial /etc
  build-packages.sh, build-iso.sh, install.sh, qemu.sh
.github/workflows/
  ci.yml      fmt, clippy, tests on x86_64 and arm64; licences and advisories
  iso.yml     builds the x86_64 and aarch64 ISOs, signs them, nightly release + R2
brand/        the logo (static, theme-aware, animated), avatars, README drawings
docs/         plan and research notes
site/         plan pages (static HTML)
```

### Develop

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

### Build the OS

Needs podman. Packages, then the ISO, then boot it:

```bash
alpine/build-packages.sh aarch64
alpine/build-iso.sh aarch64
alpine/qemu.sh iso
```

CI builds both architectures on every push to `main` that touches `alpine/`, `crates/` or `models/`, and publishes them.

### Brand

| File | Use |
|---|---|
| [`brand/logo.svg`](brand/logo.svg) | The mark in ink, for light backgrounds |
| [`brand/logo-themed.svg`](brand/logo-themed.svg) | Switches between light and dark with the viewer's theme |
| [`brand/logo-animated.svg`](brand/logo-animated.svg) | The intro: the spark first, then the ring draws itself |
| [`brand/social/`](brand/social) | Avatars and banners |
| [`brand/readme/`](brand/readme) | The animated drawings on this page |

The power symbol with a spark where its line would be: switch it on, and there's intelligence inside. One colour (ink or paper) with a green spark. Don't outline it, add effects or separate the spark from the ring. Every raster (social images, app icon, wallpapers, boot splash, terminal frames) comes from `scripts/brand-assets.sh`.

### Rules

- Everything I write is Rust. Use a proven library when it's the best implementation; don't glue whole apps together.
- Keep code Apache-2.0 compatible. Don't link GPL libraries; call GPL tools as separate processes.
- Pin everything: base image digests, toolchains, model files. Updates arrive as PRs.
- Every PR keeps `ci.yml` green: fmt, clippy `-D warnings`, tests and `cargo deny`.
- Update `docs/PLAN.md` in the same PR as the work it tracks.

The ISOs (x86_64, aarch64) are also on the [`nightly`](https://github.com/notakshayp/tripppin/releases/tag/nightly) pre-release with checksums in `SHA256SUMS-<arch>`, signed with [`cosign.pub`](cosign.pub). The live system's user is `trip`, password `tripppin`. More in [`alpine/README.md`](alpine/README.md) and [`docs/PLAN.md`](docs/PLAN.md).

[![ci](https://github.com/notakshayp/tripppin/actions/workflows/ci.yml/badge.svg)](https://github.com/notakshayp/tripppin/actions/workflows/ci.yml) [![iso](https://github.com/notakshayp/tripppin/actions/workflows/iso.yml/badge.svg)](https://github.com/notakshayp/tripppin/actions/workflows/iso.yml)

</details>

## Made by

I'm building this as a side project that got out of hand. More about me at [notakshayp.in](https://notakshayp.in).

## Licence

Apache-2.0. See [`LICENSE`](LICENSE).
