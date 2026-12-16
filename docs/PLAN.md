# Tripppin build plan

The full picture, with diagrams, is in `site/roadmap.html`. This file is the working checklist: what's done, what's next and what's blocked. Update it in the same PR as the work.

## Live image boot

- [x] Allow the live root filesystem to grow to 65% of memory while Alpine unpacks the desktop. Use the size limit shipped in the ISO for direct kernel tests. Leave installed disk mounts unchanged.
- [x] Fail the boot test on package extraction space errors and print the first errors even when the desktop test service could not be installed.

## Windowless design study implementation · design/desktop-refresh

- [x] Refresh overview tiles after a move and while the overview is visible. Preserve window proportions, omit title strips and keep previews in memory.
- [x] Check that the lock confirmation still belongs to the running locker holding the guard. Exercise stale confirmation and PID reuse cases in CI.

- [x] Remove the hold-Super overlay, both modifier bindings and its Settings control. Keep the existing keyboard shortcuts.
- [x] Keep both app icons visible in the divider for side-by-side and stacked windows. Watch split geometry even when the divider temporarily disappears, and apply multi-step moves in a single compositor batch.
- [x] Give resized apps their target geometry directly, with a shorter desktop slide and no entrance or exit animations on dividers.
- [x] Rotate the split in place when dropping one of two apps at an edge. Keep clicks on either divider icon as swaps.
- [x] Set the lock-screen clock in bold Inter. Keep the account name and mark together in the lower third. A click, Enter, Space or typing lifts the pair and reveals a centred password line underneath. Escape clears and dismisses the field. An idle empty field recedes after 15 seconds.

- [x] Match the windowless study’s paper, ink and selected colors. Use an inverse primary button, a heavier writing line for focus, and Tab navigation in Settings and the Tripper editor.
- [x] Use one row per Tripper, separate Open, Edit and Run, keep Save in the header and focus the first invalid field with inline guidance and reset the trace when selecting a different run.
- [x] Give unsent drafts stable tab identities, track the visible file when switching layouts and group Grid and List under two dedicated glyphs.
- [x] Align Settings labels and values, keep choice controls wrappable, simplify Quick Settings and notification rows, and use the same inline fields for setup and preferences.
- [x] Reduce repeated widget actions, reveal file operations with selection, simplify Apps progress and retain the installer's disk-erasure warning.
- [x] Preserve unchanged widget readings across layout changes. Move the mapped surface on drop, keep the widget in its column near Ask and reserve the Ask strip during neighbour reflow.
- [x] Show a new Tripper's purpose and actions in a single view until it has run history. Offer one retry when Default apps cannot read any handlers.
- [x] Keep the same divider input surface when two apps trade places. On Alpine, verify both icons swap the pair before and after resizing and that the widget position and size survive Done and reopening Arrange.
- [x] Restore missing system instructions when resuming a chat. Guide local Qwen3.5 2B and 4B directly into a required tool call and retry once if a draft repeats before the call or restarts the reply template. Keep reasoning, long arguments, parallel calls and external providers free of time limits from this check.
- [ ] Improve list accuracy and formatting on Qwen3.5 4B. The lens request now finishes in fresh and resumed chats on Alpine, but responses sometimes list accessories or examples and ignore line breaks.

- [x] Route read-only reply scrolling to the conversation. Keep live status at a fixed height, preserve provider logo proportions and skip inactive chat updates.
- [x] Offer Default apps through GIO, use flat launcher icons, remove desktop hover labels and keep contour wallpaper stationary.
- [x] Defer the widget catalog until opened. Reflow neighbors on drop, scroll at edges and support double-tap pickup. Preserve edits during a pending password check without queuing authentication.
- [x] Remove the paired waveforms, composer surfaces and selected-tab outlines. Keep a single Ask icon, an explicit dictation control and a separate voice conversation control.
- [x] Present keyboard layouts as single rows and use sentence case for status labels. Use a fill for focused form fields and a color change for Clear all.
- [x] Center the unlock arrow and mark on the password entry row. Keep a fixed space for rejection and Caps Lock messages below it.

- [x] Use consecutive visible desktop numbers in the bar, overview and Super number bindings. Keep the compositor ID for targeting and names. Exclude widget hosts and let the next number create one desktop.
- [x] Replace generic activity artwork with custom line icons and a shared clock face. Separate chat activity, approvals and replies. Give Settings descriptions a full line beneath the control.
- [x] Review the 14 Settings destinations in each theme at 1100 × 760. The selected backgrounds measured 37 px high on 40 px centers. Simplify model metadata and show user-facing policy summaries.
- [x] Use numbered slots in constrained Ask strips, preserving reorder and close on the active tab. Keep divider targets inside the compositor gap.

- [x] Center the Settings rail content inside each 37 px selection. Check all 14 pages in light and dark at 1100 × 760.
- [x] Keep Arrange controls above row one and stroke selection bounds inward. Replay add, move, resize, collision, hide, restore and host restart in isolated Alpine sessions.
- [x] Preserve the Alpine or Flathub label when Apps collapses the metadata column. Verified the two Firefox results at 1100 px.
- [x] Exercise the paired preview across workspace changes, audio volume and restoration, model routing, wrong and successful login, and a live two-command plan with one-time approvals.
- [x] Tighten the Settings form and Ask activity, keep approvals reachable, hide the completed plan by default, enlarge tab targets, make the workspace IDs explicit, and use native Quick Settings sliders. Retest in preview ff8104ab0fb1 on Alpine.
- [x] Verify real session lock, rejection, successful unlock, launcher search, Apps and Files resize, divider click swap, theme and motion changes, volume readback and restoration, cloud model switching and a two-step request with one-time approvals.
- [x] Check installer Enter, Escape and mouse Back in demo mode. Test notification dismissal, clearing, widget persistence and tabs in temporary profiles. Verify the repaired local News widget's three feeds on the laptop.
- [x] Keep the initial grab on the divider, then show the projection after the pointer moves. On the paired laptop, verify click swaps and drags both ways, then resize from 948 px to 1138 px and back. Use filled selection edges in Arrange. Replay collision and scrolling without residual strokes or duplicate labels.
- [ ] Validate lid resume, multi-display, radio hardware, package lifecycle, boot, upgrade and rollback separately. Automated context compaction checks passed. A live long-context test remains open.

- [x] Restore ID-derived agent glyphs in a responsive gallery. Keep actions with the agent, and use the same identity in history and editing.
- [x] Group Appearance controls by task, pin widget management outside the scroll area, and hide configured credentials behind Manage provider. Keep search and model credential visibility independent.
- [x] Align app artwork, prefer installed icons, and use shared action sizing and selected surfaces across both palettes.
- [x] Replace desktop script errors with a repair draft. Keep raw diagnostics in widget logs and require an explicit send in Ask.
- [ ] Test more third-party icon themes, fractional scaling, full keyboard navigation, generated widgets with real providers and mixed-monitor resizing.

## Widget library and interaction testing · design/desktop-refresh

- [x] Add Calendar, Year in view, Battery, Memory and Disk space to the library. Leave existing layouts intact and support dragging from the library or automatic placement with Add.
- [x] Start New widget in a dedicated Ask conversation with widget design and verification guidance loaded before the first model request.
- [x] Pin Quick Settings above scrollable notifications, open model selection in an existing Settings window and reset page scroll on navigation.
- [x] Give Ask a speech bubble and Trippers stable ID-based avatars. Exercise launcher search, tab dragging, compact layouts and the widget library in recorded Alpine sessions.
- [ ] Check generated widgets with both local and hosted models, including errors, theme changes and long values. Review on a physical trackpad.

## Desktop feedback · design/desktop-refresh

- [x] Keep the app bar above the launcher, use icon-only app switching, preserve the pointer on focus, and remove the widget and layout shortcuts from the bar. Retain widget arrangement from the desktop context menu and the launcher.
- [x] Follow tile geometry during native resize and move each divider surface in place. Preserve click-to-swap and drag-to-split.
- [x] Center empty Ask composers, use the animated brand mark while working, group live tools, allow tab reordering, and hide the plan pane when empty. Replace visible scrollbars with an Ask jump-to-latest control and keep wheel scrolling.
- [x] Group Quick Settings controls, remove the header and close button, and keep individual notification dismissal. Reserve three rows for desktop Ask and hide it while scrolling to overflow widgets.
- [ ] Check physical trackpad resizing on multiple displays, long streaming traces, overflow widgets after display changes and third-party app switching.

## Windowless desktop preview · design/desktop-refresh

- [x] Replace tiled title bars with app actions in the top bar and handles in the gaps between tiles. Preserve native controls inside third-party apps.
- [x] Support swapping neighbours, nested splits, whole-side drops and a preview that follows the pointer. Recheck the target on release.
- [x] Use a shared background, quieter Ask transcripts, compact Quick Ask with an expand action and locally bundled model marks. Resolve catalog namespaces before base model names.
- [ ] Check fast drags with three live applications, narrow layouts and multiple displays in Hyprland. Verify that native tabs and controls remain clickable.
- [x] Detach the fullscreen saver from the idle timer. Verify that the timer can lock while the saver is running, and concurrent requests keep the same confirmed session. Run `sh alpine/test-idle.sh` for timeout and before-sleep routing.
- [ ] Check the installed lid guard on real suspend and resume after local administrator installation.

## Studio preview · design/desktop-refresh

- [x] Fill the top-bar battery icon from the same capacity reading as its numeric percentage.
- [x] Anchor Quick Settings to the status area, move Settings and Lock inside, share one scroll viewport with notifications and adapt slider hit testing to available width.
- [x] Allow narrow Settings, Ask, Files, Apps, Trippers, setup and installer views to wrap or stack their controls.
- [x] Bring the desktop, window actions, launcher, layout chooser, quick controls, Ask, Files, Settings and installer closer to the Studio reference. Animate the drop outline independently of the active target.
- [x] Refresh the widget generation guidance, add a read-only CPU history source and show existing Tripper schedules. Migrate recognized defaults without overwriting user widget edits.
- [x] Wait for compositor acknowledgement before publishing lock readiness. Keep simultaneous lock requests on the same session. Package the ACPI suspend guard and lid binding.
- [ ] Validate the installed base package on hardware, including lid close, wake, failed authentication and a successful unlock. Check multi-monitor layouts and narrow windows before release.

## Desktop refresh preview · window controls and navigation

- [x] Retain conventional frame controls outside the Tripppin compositor. Tiled apps now use the top bar and divider handles.
- [x] Preserve numeric workspace positions across gaps, remove bar hover overlays and remove duplicate host headings from widgets and previews.
- [x] Refresh Quick settings, Settings rows and the searchable Super+D launcher. Keep Enter to open the selected app.
- [x] Remove model and placeholder state from the lock screen. Check PAM off the UI thread, reject overlapping submissions and restore keyboard focus on failure.
- [ ] Confirm pointer drop zones, multi-monitor workspace changes and password retry timing on the physical session before release.

### Preview follow-up
- [x] Keep shell controls available for older running app binaries after a live update. Use the built-in title bar on new windows.
- [x] Show occupied desktops and the current one, leave creation to explicit actions, and keep the active split target when the pointer meets a screen edge.
- [x] Add message bubbles and scroll clearance, model maker symbols, narrow network and widget layouts, icon-only lock actions and individual notification dismissal.

## Decisions in force

| Area | Decision |
|---|---|
| Base | **Alpine Linux 3.24** (musl, OpenRC), minimal, from 2026-11-26 (see "Alpine switch" below). Replaces Fedora bootc; the old image in `os/` stays until the Alpine one is accepted. |
| Language | Rust for everything we write (edition 2024, MSRV 1.85). |
| Model engine | llama.cpp server as a supervised child process; Vulkan by default, NVIDIA image variant later. |
| Desktop | **Hyprland with the Tripppin shell** (from 2026-12; see "Desktop GUI" below). The full-screen TUI (`trip home`, 2026-11-26) is removed; sway with a plain terminal is the fallback ("classic"). Before that: KDE Plasma 6 on KWin (Wayland), restyled end to end ("Tripppin" look-and-feel, colour scheme, Plasma style, Konsole profile), with our own screens in Rust (orb, login, Settings hub). Replaced niri on 2026-11-25: niri lacked desktop icons, right-click menus and a complete file manager. Hyprland was the first plan; COSMIC was dropped as too generic. |
| Shell | The desktop's Ask app; `trip ask` and `trip do` for scripts. The old `trip shell` and `trip home` are gone. |
| Safety | Code is the boundary (taint labels, policy engine, sandbox); an AI verifier checks intent on top. YOLO keeps two exceptions. |
| Minimum | 16 GB memory for local AI; below that, a cloud key or the user's own server. |
| Registry | `ghcr.io/notakshayp/tripppin`, tags `nightly`, `<sha>`; later `testing`, `beta`, `stable`. |
| License | Apache-2.0 for our code. |
| Website | Separate repo: `notakshayp/tripppin-web` (trippp.in). |

## Milestones

Reordered on 2026-11-20: the AI comes before the desktop. The AI shell runs in a plain terminal, so it can be proven on the console build before any desktop work.

| # | Milestone | You can try | Status |
|---|---|---|---|
| M0 | Foundations | CI on every PR | mostly done |
| M1 | Console build (ISO 1) | Boot, log in, see the animated logo | **in progress** |
| M2 | Model service | `trip ask "hello"` answers locally | **next** |
| M3 | AI shell + harness (ISO 2) | Sentences in the terminal do things | |
| M4 | Safety | Booby-trapped pages get refused | |
| M5 | Desktop + orb (ISO 3) | Branded desktop with the orb | **shipped**: first ISO on R2, trippp.in live; laptop check left |
| M6 | Update loop + channels | Overnight updates, bad build rolls back | |
| M7 | Agents + bring your own model | Background jobs, cloud keys, own server | |
| M8 | Installer | Five-minute install, our own UI | |
| M9 | Public beta | Download from trippp.in | |

## Desktop design refresh (2026-12-14)

- The shell adds an Ask field on the desktop, a compact icon toolbar, rounded windows and lighter shadows. New profiles use plain, sans, mint and a hidden dock. Saved preferences take precedence.
- Ask uses a centered conversation and composer. Settings and the model picker share local SVGs for all eleven cloud providers. Licenses are under `crates/desktop/assets/providers`.
- Apps, Trippers, Files, Settings, setup, lock and installer use the shared layout and type conventions. Installer disk erasure keeps a dedicated danger treatment.
- Widget creation and editing prompts, the native renderer and legacy web styles follow [the widget design guide](WIDGET-DESIGN.md). Grip drags only fetch the cursor during motion and label the projected half.
- [ ] Verify the physical drag feel, power and login controls, then run an end-to-end installation on a disposable disk before release.

## Desktop and voice preview (2026-12-14)

- Ask routes deep links separately from dictation. Super+Space starts a question. The desktop adds edge drop targets, a configurable shortcut guide and quieter widget controls.
- The harness accepts steering at action boundaries, checks tool grants and tracks progress. Voice reuses Whisper, speaks via eSpeak NG and supports optional personal wake phrase enrollment. Memory is user-edited.
- The local preview passed 483 tests with one ignored, Clippy and cargo-deny. The Alpine release binaries ran on a Ryzen 5625U laptop with 16 GB. Narrow windows rendered and two fixture sessions reopened in the requested order.
- [ ] Verify real microphone interruption, wake misses and false triggers, resource use under load, physical key release and drag targets.
- [ ] Check the signed upgrade and fresh ISO, including fonts, model service permissions and release manifests. Archive the resolved APK inventory with each release.
- [ ] Evaluate expressive speech and native duplex under a measured CPU budget. Do not enable unattended learning from conversations.

## M0: Foundations

- [x] Cargo workspace (`crates/*`), Apache-2.0 license, rustfmt config
- [x] `hwdetect` crate: memory, CPU flags and GPUs from `/proc` and `/sys`, plus `nvidia-smi`; unit tests on captured fixtures
- [x] `models/catalog.toml` and tier selection (16 GB → 4B, 8 GB VRAM → 9B, 32 GB → 35B-A3B, 24 GB VRAM → 27B)
- [x] `trip hw` command (text and `--json`)
- [x] `os/Containerfile`: Fedora bootc 45 pinned by digest, our binary inside, `bootc container lint`
- [x] `ci.yml`: fmt, clippy `-D warnings`, tests on x86_64 and arm64, runs `trip hw` on the runner
- [x] `image.yml`: build the image on PRs; on main and nightly, push to GHCR as `nightly` and `<sha>`
- [x] Dependabot for cargo, actions and the base image digests
- [x] First green CI run and first image in GHCR (`ghcr.io/notakshayp/tripppin:nightly`)
- [ ] Branch protection on `main`: not available for private repos on the free plan. Until then every change goes through a PR with green checks
- [x] Image signing: cosign key pair; private key and password in repo secrets; `cosign.pub` in the repo; every pushed image signed and verified
- [x] Vulnerability gates: cargo-deny on every PR and weekly; image SBOM (SPDX) and grype scan, failing on critical issues that have a fix
- [ ] Lima dev VM recipe for the Mac (`dev/lima.yaml`), with podman and `bcvk`
- [ ] Pin GitHub Actions by commit hash

- [ ] Re-add toolbox once Fedora ships a build without CVE-2026-78663 (removed from the image for now)

## M1: Console build

- [ ] greenboot health checks: network, our services
- [x] Multi-arch image: amd64 and arm64 built natively, joined under one tag, list and per-arch images signed
- [x] `disk.yml`: bootc-image-builder → x86_64 ISO + qcow2, aarch64 qcow2 (for UTM on the Mac); compressed, split under 2 GiB, checksums signed, attached to the `nightly` pre-release
- [x] Test login secrets (`TEST_USER_PASSWORD`, `TEST_USER_SSH_KEY`)
- [x] Console branding: os-release name, login banner with the logo, `trip logo` animation on login
- [ ] First disk build attached to the `nightly` release
- [ ] `boot-test.yml`: boot the qcow2 under KVM, wait for `multi-user.target`, check `trip hw` and `bootc status`

## M2: Model service, next

- [x] llama.cpp v1.0.0 built in the image (Vulkan backend, CPU fallback), Mesa Vulkan drivers; CI checks the binary and the flags we pass
- [x] Model catalog: Qwen3.5 Q4_K_M files (unsloth builds, Apache-2.0) pinned to repository revisions with SHA-256 and context sizes
- [ ] Sign the catalog; later, quantize the official weights ourselves
- [x] `trip model pull` / `list`: download with resume and SHA-256 check into `/var/lib/tripppin/models`; TLS trusts the OS certificate store
- [x] `tripppin-llm.service`: `trip model serve` execs llama-server on 127.0.0.1:8086; DynamicUser, read-only models, localhost-only IP filter, idle unload after 15 min
- [x] `trip ask "…"`: streams the answer and reports time to first word and tokens/s
- [x] Memory-safe serving sized per machine ([HARNESS.md](HARNESS.md)): model shape read from the GGUF header; context and placement (CPU, integrated GPU within its GTT share, graphics card via `--fit`) chosen so model + cache fit next to the desktop; q8_0 KV cache with flash attention, context checkpoints, a bounded prompt cache, cache reuse
- [ ] Measure speed (tokens per second, time to first word) per hardware tier; publish in the plan
- [ ] Eval runner skeleton with a first handful of recorded requests

## M3: AI shell + harness

- [x] Harness daemon: tripd (`trip serve`, OpenRC `tripd`) on `$XDG_RUNTIME_DIR/tripppin-agent.sock`, JSON-line events; Ask, `trip do` and `trip ask` are clients, so a task, its jobs and its questions survive closing Ask, which reattaches when reopened (in-process fallback when tripd can't start)
- [x] Harness loop: 429/5xx/dropped connections retried with backoff and `Retry-After` (a daily quota fails at once), counting down in the status; `done` without a plan is noted, not refused; an interrupted request is shown to the next one; epoch-based observation masking (newest 3 outputs in full for Small, 8 for Large; stubs keep the command, exit code, last error line and log path); fresh system rules after compaction
- [x] Tool sets: Small models get core tools (`exec`, files with a surgical `edit_file`, plan/done/note, `reply`, `load_skill`) and load skills (apps, web, widgets, system, tasks, or `~/.local/share/tripppin/skills/<name>/SKILL.md`) on demand; Large models get every tool, parallel calls and no plan gate; a stuck local model hands its task to `~/.config/tripppin/ai-escalate` when set
- [x] Widget tools: `widget_read`, `widget_reload`, `widget_logs` (the desktop host records load, source, render and update errors per widget); results give the real desk size in cells
- [x] Debug logs: `--debug`, `TRIP_DEBUG=1` or `trip debug on` write redacted per-program logs to `~/.local/state/tripppin/logs/` (`agent.log`, `desktop.log`, `widgets.log`): HTTP status and timing, retries, error bodies, steps, gates, masking, compaction, escalation. Ask's debug view still to do
- [ ] First tools: system info, files (read), web search (local SearXNG), web fetch
- [x] The AI shell (`trip shell`), default for interactive terminals: plain text goes to the model as a single question, `/chat` keeps a conversation, `/terminal` opens a normal shell, `!cmd` runs one command, `/setup` downloads the model; streaming and Ctrl-C
- [x] Shell conversation view (`trip::tui`): "You" / "Tripppin" gutter, answers rendered from Markdown (lists, aligned tables, framed code), steps as one row each (spinner → ✓/✗, time, newest output while running), a live status line that always says what it's waiting on, the plan as a checklist, a token line after each answer (in, cached, out, tok/s, context fill, session total); welcome header, mode prompt, footer with model and context, Tab completion for /commands; `trip shell --demo` replays a canned session for screenshots
- [x] Agent loop in `trip`: the model calls tools until it answers in plain text (25-step cap, Ctrl-C stops it)
- [x] Tools: `exec` (bash, live output, timeout, sudo prompts work), `read_file`, `write_file`
- [x] Task notebook and compaction for small models: the model's plan and notes plus one line per step, shown at every step; old steps dropped when the context fills (the notebook keeps them); every session saved and listed (`/history`, the orb's history), continued in the terminal
- [x] Follow mode: while the orb runs a request it appends each agent event as a JSON line to `<session>.live`; "Continue in terminal" renders the history, then follows the run live with the shell's own rendering (Ctrl+C writes `<session>.stop`, which the orb honours), then carries on as a chat
- [x] Task plan (`plan` / `done` tools): short steps, one at a time, each checked; kept in the session across compaction and `--continue`; stuck detection (repeats, no progress, failures in a row) nudges, then makes the model stop and explain
- [x] Compaction on the server's real token counts with headroom (85 % → 55 %); the notebook sent as its own message so the prompt cache holds; what was dropped recorded in the session; UI events for waiting, token usage and the plan ([HARNESS.md](HARNESS.md))
- [x] Administrator commands: sudo asks through a pop-up showing the command; Settings → AI can allow installs, services or updates without a password
- [x] AI permissions ([AI-PERMISSIONS.md](AI-PERMISSIONS.md)): a level (ask every time, allow what I pick, full administrator with risky commands still asking) and nine areas, kept in a root-owned policy and a sudoers rule checked by visudo; the agent's sudo never reuses a cached password, and every administrator command is logged and listed under Settings → AI → Activity
- [x] Adaptive harness: model abilities are discovered, not hard-coded (llama.cpp `/props`; provider model lists: context, max output, tools, reasoning; an unreported value is marked assumed). A Small or Large tier derived from them sets the reminders, gate, result size, compaction point, reply cap and `tool_choice`; OpenRouter reasoning models get `reasoning: {effort: low, exclude: true}`. The model picker sorts and filters (free, tools, reasoning, minimum context) and shows capability badges; the tier shows in the model key tooltip
- [ ] Tell the agent its permissions: include `trip::permissions::summary()` in the harness system prompt
- [x] Tool-call verifier: unknown tools, bad JSON, missing or mistyped fields and calls written as text go back to the model with the exact problem; 3 retries before giving up
- [x] Flatpak with Flathub in the image, so the agent can install apps
- [ ] Safety: permission modes, a second check on risky steps, undo (M4)
- [ ] Record/replay tests; eval gate on PRs
- [ ] ISO 2

## M7: Agents + bring your own model (started early)

- [x] Settings → AI: guided cloud providers (OpenAI, Anthropic, Google Gemini, DeepSeek, Sarvam AI, OpenRouter, Groq) or your own server, with the provider's model list
- [x] Models appear only after the key checks out, from each provider's own list endpoint (Anthropic's headers, OpenRouter's key check and tool-capable models, Groq's active ones, Sarvam's fixed pair), with a default preselected, search, and plain errors for a refused key or no network
- [x] Several local models: download any that fits (size, memory need, progress, cancel and resume), keep several, switch the one in use (restarts `tripppin-llm`), delete to free space (`trip::models`)
- [x] Other local models with native tool calling: Gemma 4 (E4B, 12B, 26B-A4B), Granite 4.1 8B; each family gets its own sampling
- [x] Trippers (#127): named agents of the person's own in `~/.local/share/tripppin/trippers/<id>/` (`tripper.toml`, `runs/*.jsonl`): a system prompt prepended to the agent's, an optional tool list, and a schedule (by hand, `every 2m`, `daily 09:00`, `weekdays 08:30`, `cron …`, `when battery<20`; automations' `Due` checks them in tripd). Runs live in tripd, keep every event in their run file, survive the UI and post to the notification log when they end; an unattended run goes ahead only on "always allow" rules and otherwise waits and posts "needs your ok" (REVIEW opens the chat in Ask, `ask --chat`). The Trippers app (dock key `[:]`) shows ID badges with a mirrored pixel glyph and bar code drawn from the id, and each run's trace with Ask's own rows. `trip tripper list|new|run|runs|rm`
- [x] Sub-agents (#128): `spawn_agent` (prompt, optional tools, token budget; the `agents` skill) runs the calls of one reply in parallel threads, each in its own session: depth 2, 4 at once (the local llama.cpp server's `total_slots`, so one at a time by default), 24 steps and 60k tokens each. Their steps show nested under "agent N" in Ask and in Tripper traces, and each returns a short summary
- [ ] Background jobs that outlive the request

## M5: Desktop + orb

The full checklist, with what's verified where, is [DESKTOP.md](DESKTOP.md).

- [x] Desktop session: niri (floating-first, our focus ring), greetd with our login screen, PipeWire, NetworkManager, Inter and DM Mono, Flatpak with Flathub
- [x] Plymouth boot splash with the power spark, wallpapers, a hidden boot menu
- [x] The orb overlay: ask, live steps, the result; the logo in the corner
- [x] Shell: bar, quick settings and notifications, launcher (with every Settings page), Alt + Tab, snapping, lock screen, pop-ups, calendar, shortcuts sheet, clipboard history, emoji, screenshots and recording, password prompts
- [x] Settings, ours: Wi-Fi, network and VPN, Bluetooth, sound, display, appearance, power, AI, notifications, apps (with Flathub search), keyboard, mouse and touchpad, printers, date and time, language, accounts, privacy, accessibility, storage, updates (download only, never a surprise restart), about
- [x] Hyprland shell: `tripppin-desktop lock` (Wayland session lock, PAM), desktops overview (Super+Tab, `shell --overview`, names in desktops.json) and layout keypad (Super+Z, `shell --layouts`). Linux build checked; needs a run on the VM.
- [x] Settings is one app, ours, on Plasma: every page is a native GTK page in the hub (no KDE System Settings anywhere; its entry and every `kcm_*` entry are NoDisplay, the panel launches `in.trippp.Settings`, the entry is just "Settings"). Display via `kscreen-doctor -j`, Keyboard via kxkbrc and kcminputrc, Mouse and touchpad via KWin's InputDevice D-Bus plus kcminputrc, Power via powerdevilrc and kscreenlockerrc, Notifications via plasmanotifyrc, Appearance via `plasma-apply-wallpaperimage`, `plasma-apply-colorscheme --accent-color`, kcmfonts and kdeglobals. A new Account pivot (`tripppin-ui settings account`). Needs a check on the VM.
- [~] Dictation: Super + M, speak, press again; whisper.cpp (pinned tag, built in the image) with a pinned multilingual base model, all on the device; Settings → Dictation (on/off). Speech models are chosen in Models → voice (tiny, base.en, small, large-v3-turbo; downloaded on demand, pinned and checked, the one for this RAM recommended); dictation with none opens that view. Not yet checked on a booted image
- [x] Every app in our style: GTK 3 and 4 colours, a Tripppin icon theme (green folders), Qt through qt6ct, Flatpak overrides, a text colour scheme
- [x] Apps: Thunar, Text Editor, Loupe, Papers, Calculator, Celluloid, File Roller, System Monitor, Disks; Firefox on first boot
- [x] Behaviour: USB automount, low battery, updates staged with rollback (greenboot), crash notices, the model freed first when memory runs low, a welcome tour
- [x] Polish pass: sharp text at a whole-number scale, a compact layout, icons throughout, a movable orb, spring motion everywhere (DESKTOP.md, "Polish pass")
- [x] Rectangle-style snapping (drag to edges and corners with a preview, Ctrl + Alt shortcuts, cycling thirds, restore) and desktop widgets the AI can write ([WIDGETS.md](WIDGETS.md))
- [x] Desktop widgets with layouts (`big`, `list`, `bars`, `meter`, `text`) on a background layer, arranged by drag on a 40 px grid (Super+W or Settings → Widgets); built-ins CLOCK, WEATHER, SYSTEM; `widget_create` takes layout, size and data command. Untested on a live session.
- [x] Web widgets (replace the five fixed layouts): a widget is a folder `~/.local/share/tripppin/widgets/<id>/` with `widget.json` (title, size, place, `permissions: {net, commands}`) and `index.html` (+ `app.js`, `style.css`), shown by one host process, `tripppin-widgets` (`crates/widgets`: GTK4, WebKitGTK 6.0 and gtk4-layer-shell; one transparent bottom-layer surface per widget, served over a `tripppin://` scheme with a CSP that blocks eval and undeclared hosts). Every page gets `tripppin.css` (both themes, Inter Tight + JetBrains Mono, Industrial look, bar/spark/line-chart helpers; theme switches live) and `window.tripppin` (`run` only declared commands, `fetch`/`json` only declared hosts, `open`, `notify`, `on`). Arrange mode (Super+W, Settings) moved into the host: a full-screen top surface with frames to drag (40 px snap), resize by the corner, remove with the x. The shell keeps only the + key (opens Ask in widget mode). `widget_create` takes `{title, w, h, html, js?, css?, permissions?}` with strict checks; `widget_list` added. CLOCK, WEATHER, SYSTEM ship inside the host. The old layout widgets still read by the TUI home are untouched. Checked on the laptop.
- [x] Native widgets (issue #61, replaces the WebKitGTK runtime): `widget.json` v3 has `kind: "declarative" | "script" | "web"` (web = legacy, the default when missing). Declarative widgets are JSON: `sources` (a `cmd` line, a `fetch` from a `permissions.net` host with a JSON `path`, or the `time` builtin; one timer thread for all of them, reads off the UI thread) and a `ui` tree (`col row label metric badge bar cells spark line_chart list button input select`) with `$source.field` bindings and typed actions (`refresh run open set_state`); checks give errors the AI can act on (`crates/trip/src/widgetspec.rs`, `widgetsrc.rs`). Script widgets run `main.js` in a per-widget QuickJS-NG thread (`rquickjs`, 8 MB cap, 50 ms interrupt per call, no DOM or network) whose `render(state, data)` returns a ui tree or a canvas command list (`rect circle line path text` with click and hover callbacks); runaway code is stopped and shown as an error (`widgetjs.rs`). The host is `tripppin-desktop widgets` (`crates/desktop/src/widgets/`): iced + layer-shell, one bottom-layer surface per widget in the Industrial look (light/dark/signal live), hover strip and corner to move and resize, arrange mode on Super+W (`tripppin-desktop widgets --arrange`). CLOCK, SYSTEM, WEATHER are declarative specs (`crates/trip/builtins/`). The GTK/WebKit `tripppin-widgets` host is started only while a `kind: web` widget exists. `widget_create` / `widget_update` take `{title, w, h, kind?, sources, ui, state?, script?, permissions?}`; web is no longer offered for new widgets.
- [x] Removing a widget only hides it (`"hidden": true` in `widget.json`; its files and place are kept). Arrange mode and Settings → Widgets have an ADD WIDGET list of hidden and built-in widgets (name, kind, size; ADD puts it back at its last free place or the first free cell; TRASH asks before deleting for good).
- [x] Laptop round 3: Wi-Fi switch shows the real radio state at once; no focus ring trailing clicks; Corners reshapes every GTK window (Sharp is square), niri's focus ring neutral
- [~] Store, in the Tiles design (`tripppin-ui store`, `trip store search|info|install|remove|updates`, AI tools `store_search` and `store_install`): reads Flathub's AppStream data Flatpak keeps locally (`trip::store`, cached parse, fuzzy search), hub of featured, categories, installed and updates, app page with real icons, plain-words permissions from the app's finish-args, lazy screenshots, marching-dot install progress. System-wide installs, no password for the wheel group (polkit rule); the flathub remote is added in the image from a pinned `.flatpakrepo`. Discover stays installed as a fallback with its launcher entry hidden. Checked in Broadway with a fixture catalogue, not yet on a booted image or against the live catalogue
- [x] Desktop polish (#59 #50 #56 #68 #71 #69): keys have disabled, hover and pressed looks and segmented keys share one hairline; the shell restarts itself after a crash; Settings opens on Wi-Fi, one window only (`tripppin-desktop settings <page>` moves it), FIND matches keywords and Enter runs a request through the agent (plan shown, risky steps ask); `trip doctor` and Settings → About → Export diagnostics (redacted tarball in Downloads); first-boot setup (`tripppin-desktop setup`, once, marker `~/.config/tripppin/setup-done`)
- [x] Ask UX (#112 #113 #114 #115): tripd streams `reasoning` and `retrying` events (older clients skip them); Ask shows a collapsible thinking trace, a row per tool call (icon, arguments, status, one-line result that opens), the plan ticking off inline when the pane is hidden, and a working box whose hairline has a segment running round it (2.4 s) with the spark breathing, ticking only while the open chat works. Approvals: Allow, Deny, "Always allow this kind" (a per-pattern rule in `~/.config/tripppin/allow-rules`, listed with Remove in Settings → Privacy) and "Deny, do this instead" (the note goes to the model, which must not reach the same goal another way). Apps keep the window strip's corner clear (`kit::strip_room`). Ask's own focus mode (FOCUS key, Ctrl Shift F; Esc leaves); the shell's focus key maximises a window that is alone on its desktop
- [x] Bento in the GTK screens (2026-11-26, branch `bento-gtk`, supersedes the Tiles look of every entry below): one token set in `style.css` (graphite board, 20 px tiles, 24-28 px boards, amber action, green success, Manrope with Inter fallback); Settings as a control board with working Wi-Fi, Bluetooth, brightness, scale, volume, accent and dictation tiles and rounded sheets for pages; Calendar as month, amber TODAY and UPCOMING tiles; orb after BentoAsk (ready, working, needs-your-OK as the amber askpass tile, done with receipts; `TRIPPPIN_ORB_DEMO=ask|card|done`); dictation pill with a live waveform; Store board with a 2 x 2 hero and a sheet app page with an amber percentage tile; quick panel of amber toggle tiles; bridge with rounded tiles and category tiles in all apps (letter list and jump grid removed); terminal step column in Bento colours. Not yet: Undo on the done screen, a check on the VM
- [x] Tiles direction (apps): Settings is a hub (SETTINGS label, big light pivots network / display / sound / power / ai / dictation / privacy / apps / about that slide and scroll sideways, a two-column grid of coloured rows with the state under each and flat switches for Wi-Fi and Bluetooth; a row slides in the existing page; search filters across pivots); glyphs are vectors drawn at device scale (`glyph.rs`)
- [x] Calendar app (`tripppin-ui calendar`, entry Calendar): day, week and month in the same style; "+ add call mum friday 6pm" is read by a local parser (no AI needed); events are one .ics file each in ~/.local/share/tripppin/calendar/ for the start screen's tile to read; reminders by notification at event time from a user systemd timer (tripppin-calendar-remind.timer, every minute, works with the app closed) and, while the app is open, its own 30 s check (de-duplicated). `calendar --popover` is the old small drop-down (not bound to Plasma's clock)
- [x] Terminal: on a terminal 100 columns or wider the AI's steps are a right-hand column of flat blocks (done green, running amber with marching dots, next dim, token line at the foot); narrower keeps the inline checklist. the Konsole profile and colour scheme match (DM Mono, #0b0e11, white block cursor, accent #3fae7a)
- [ ] Not yet: Tiles checked on the VM and on a real pointer; the AI as a fallback for calendar text the parser can't read; a Calendar tile on the start screen (reads the .ics folder)
- [x] A clean app launcher: helpers and duplicates of Settings pages hidden, "Terminal" and "Files", a quieter card
- [x] Design system: sentence case, readable type, tokens with a quiet green accent, a Sharp / Default / Round corners setting, a real Settings title bar, the computer called "tripppin" (UX-REVIEW.md)
- [x] The sparkle burst is gone everywhere (the mark keeps its upright spark); logging in goes from the login screen to a logo splash with no text console in between (DESKTOP.md, "The mark and the way in")
- [x] Laptop fixes from the first test: the red lock screen (root cause and a self-restarting lock), icons-only bar, a battery ring, the logo opening the apps, quick settings as one pill with working on/off tiles (DESKTOP.md, "Laptop fixes")
- [x] Laptop feedback round 2 (shell): dock shows only installed apps and follows installs; our glyphs without boxes; minimise tray capped at six with a +N list and dim LEDs on the dock; dock and launcher clicks switch to the app's desktop; bigger square desktop keys with + and a right-click menu (close, rename); launcher hides system helpers (HIDE FROM APPS, SHOW HIDDEN); widget + key, hover handles (resize, remove); stricter `widget_create`; light or dark for the whole system (Hyprland, kitty, GTK/portal). Quick settings panels no longer sit under an exclusive catcher (Hyprland sent every click to it). Checked on the laptop with a virtual pointer.
- [x] Bridge, the start screen (`tripppin-ui bridge`; `start` still works, Tiles design 02 and 03): full-screen layer-shell overlay toggled by a second run; named tile groups (small/medium/wide/large, 5 px gaps, real app icons on stable palette colours), live Calendar (next event from `~/.local/share/tripppin/calendar/*.ics`), Now playing (playerctl/MPRIS, artwork) and Ask tiles; right-click or long-press to resize, recolour, move or unpin, drag to reorder, rename groups, pin from the app list; layout in `~/.config/tripppin/start.json`; all-apps list with letter tiles and the jump grid, live search. Unread-mail badge not done (no per-app count from notifications). `--window` runs it in a normal window for Broadway screenshots
- [ ] Checked on the laptop: Wi-Fi, Bluetooth, sound devices, brightness, battery, the boot splash, a real USB stick and printer
- [ ] Later: light mode, sounds, voice input, on-screen keyboard (see DESKTOP.md)

## M8: Installer (later: after the OS is solid)

For now the ISO uses Fedora's Anaconda in interactive mode. The owner wants our own flow; parked until the OS itself is in good shape.

- [ ] `trip install`: a full-screen installer in our design (sentence case, Inter, forest green as an accent, the logo intro as the welcome)
- [ ] Flow: welcome, language and keyboard, Wi-Fi, disk (one clear warning), account, install with progress, done
- [ ] Engine: `bootc install to-disk`; our app is only the front end
- [ ] ISO that boots into our installer instead of Anaconda (image-builder's installer ISO type)
- [ ] First boot: offer the model download, so `/setup` isn't needed
- [ ] Later, a graphical version once the desktop exists (M5)
- [ ] Meanwhile, optionally brand Anaconda (product.img: logo, colours, name)

## Open questions for the owner

1. **Signing key:** OK to generate a cosign key pair and store the private key as a GitHub secret?
2. **ISO hosting:** Cloudflare R2 bucket (free egress) or another store?
3. **Branch protection:** turn it on now, or once a second contributor joins?
4. **Repo visibility:** private repos get 2,000 free Actions minutes a month. Nightly image builds use roughly 15–25 minutes each. Going public later makes standard runners free.
- [~] Right-click desktop menu and ~/Desktop icons (`tripppin-ui desktop`, see docs/DESKTOP.md); not yet checked in a session

## Plasma switch (2026-11-25, branch `plasma`)

- [x] Plasma 6 package set in os/Containerfile (explicit, not @kde-desktop); niri, waybar, swaync, fuzzel, wlogout, swaybg, swayidle, Thunar, blueman, wdisplays, pavucontrol, foot, mate-polkit, cliphist, qt5ct/qt6ct, grim/slurp/swappy/wf-recorder, udiskie removed with their config
- [x] Look-and-feel package `in.trippp.desktop`, colour scheme, Plasma style, Konsole profile, /etc/xdg defaults, shortcut map (docs/DESKTOP.md)
- [x] Login: our greeter on KWin; session starts `startplasma-wayland`
- [~] Checked in the VM by screenshot (docs/DESKTOP.md, Plasma section)
- [~] Own icon theme (SVG tiles over Breeze Dark, Papirus gone), calm Files and Terminal defaults, Flatpak icon dirs in the session (docs/DESKTOP.md, Icons and calm apps); builds, not yet seen on screen
- [ ] To remove from crates/ui once Plasma is accepted: `displays`, `splash`, `desktop`, `dim`, `lock`, `keeper`, `snap`, `switch`, `osd`, `quick`, `battery-ring`, `keys` (cheat sheet lists niri keys), and the `foot` shim in os/files/usr/bin once orb.rs launches Konsole

## Tiles shell (2026-11-25, branch `tiles-shell`)

- [~] Taskbar: 40 px bottom panel, start button plasmoid, icons-only tasks with accent underline, status-line plasmoid, tray reduced to notifications; Meta tap opens `tripppin-ui bridge`
- [~] Plasma style `tripppin-tiles`, colour scheme to the tokens, QML window decoration (36 px strip), Kvantum "Tripppin" theme for Qt apps
- [~] Lock screen (QML) and login screen in the Tiles look; splash with Shapes
- [~] Lock and login are two-stage curtains; the lock's event line and unread badges read small files (next-event.json from the calendar app, unread.json from the status plasmoid) and are hidden without data
- [ ] Calendar app writes `~/.local/share/tripppin/next-event.json`; `tripppin-ui bridge` bound once it lands
- [ ] Checked at scale 1, 1.5 and 2 on the laptop (checked in the VM at 1)
- [~] Shell polish: orb redesigned after the website's ask demo and resting bottom-centre; the start screen is now the bridge (`tripppin-ui bridge`, click-out closes, name/avatar opens Settings account); one Tiles quick panel (`tripppin-ui quick`) from the taskbar status; KDE jargon and stock context-menu entries removed; fade/squash window animations. See docs/DESKTOP.md "Shell polish".

## Alpine switch (2026-11-26, branch `alpine-base`)

Owner decision: Tripppin becomes a minimal Alpine Linux distribution with no desktop. The whole UI is the `trip home` TUI running full screen in `foot` inside an invisible `sway` (crisp fonts, truecolor, mouse, installed GUI apps open full screen; Super+Tab switches, Super+Esc returns home). Priorities: speed on low-power devices, then small image, then a strong AI harness. Details and build instructions: `alpine/README.md`.

- [x] `alpine/` builder: pinned Alpine 3.24.4 container + aports v3.24.4, abuild packages (`tripppin-base`, `trip`, `llama-cpp-vulkan`, `whisper-cpp`), mkimage profile and apkovl, signing via `ABUILD_PRIVKEY` (no key committed)
- [x] Kernel `linux-lts`, firmware subset, sway (no bar), foot, JetBrains Mono, seatd, iwd, pipewire, bluez, doas
- [x] `trip-install` (`alpine/install.sh`): UEFI, btrfs `@` and `@snapshots`
- [~] Booted and checked in QEMU (aarch64); see the test notes in `alpine/README.md`
- [ ] x86_64 ISO built and booted in CI; CI workflows for packages and ISO
- [x] Signed apk repository on R2; `trip-update` takes a btrfs snapshot before `apk upgrade`, adds a boot menu rollback entry, `--restore`; channels `stable`/`beta`/`nightly` in `/etc/tripppin/channel` (`trip-update --channel`)
- [x] `iso.yml`: QEMU boot smoke gate before publishing (x86_64); `ci.yml`: shellcheck, musl build with `--shot` smoke, gtk4-layer-shell cache; offline `full` ISO and qcow2/raw.xz images on tags and manual runs; ARM64 board GPU drivers; no CUDA (musl), NVK instead
- [x] Installer in `trip home` (live image only): welcome, disk, Wi-Fi, region, you, confirm, progress, done; backend `trip-install` is non-interactive (`STEP`/`PROGRESS` lines, password on stdin); the user the installer creates replaces the live `trip` user. Checked end to end in QEMU, see `alpine/README.md`
- [ ] In-TUI login screen
- [ ] Delete `os/`, `crates/ui`, Plasma/Bento docs and workflows once the Alpine image replaces them

## Cloud setup, quiet children, resizable panes (branch `cloud-setup`)

- [x] Nothing writes behind the TUI: `trip::quiet` runs every child with no stdin, captured output, a pager that never pages, no terminal prompts for version control or ssh, a time limit and `doas -n`; the agent's shell jobs are headless while `trip home` is up (no keyboard, `sudo -n`/`doas -n`); panics and notes go to `~/.cache/tripppin/trip.log`, a helper thread's panic no longer tears the screen down, agent panics become a chat error; HTTP has connect and first-byte timeouts and the checks have a 25 s limit
- [x] No model loaded: the ask bar (home and ask view) shows "no model yet" with [ download a model ] and [ connect a cloud ]; nothing is sent, typed text is kept
- [x] Models view has two sections (on this computer, cloud). Cloud: provider list with free tier / needs billing tags, a pane with numbered steps and full links (OSC 8 where supported, [ copy link ] via wl-copy), masked key field with instant format check, [ test ] (model list plus a one-word chat), model picker, [ use this ]; keys kept 0600, one click to switch between connected clouds and local (models view, status line). Providers: Anthropic, OpenAI, Gemini, OpenRouter, Hugging Face, Groq, Mistral, DeepSeek, xAI, Together, Sarvam, any OpenAI-compatible URL. Facts and sources in `docs/CLOUD.md`
- [x] Home panes: drag a title to swap (existing), drag the [ ⇔ ] gap or the [ ⇕ ] bottom edge to resize; sizes saved in `home-layout`
- [ ] Verify Mistral, Groq, Together, Hugging Face and xAI key prefixes and billing rules on live accounts (see `docs/CLOUD.md`); Anthropic workspace header for org-scoped keys

## Real hardware fixes (branch `real-hw`)
- [x] Early KMS: `kms` in the ISO `initfs_features` and in the installed `mkinitfs.conf`; the session waits (up to 20 s, polling `/sys/class/drm`, plus `udevadm settle`) for a non-simpledrm card, restarts sway on any non-zero exit (vulkan, then pixman, with backoff) and shows the reason only after repeated failures; `console=ttyS0 console=tty1` on x86
- [x] Local models on Alpine: `/var/lib/tripppin/models` is `root:wheel 2775`; `tripppin-llm` OpenRC service runs `trip model serve` (127.0.0.1:8086); `loopback` is now started at boot (127.0.0.1 was down)
- [x] `trip home` on the Linux console: no mouse/focus/paste modes, half-block logo, ASCII glyphs, one-line hint; a failed draw no longer ends the program
- [x] Pointer: Adwaita cursor theme (`seat * xcursor_theme`, `XCURSOR_*`), libinput
- [ ] Verify on a real laptop (amdgpu/i915/xe handoff, touchpad, Vulkan offload of the model)

## Works without commands (branch `real-hw`)

- A finished model download becomes the model in use and starts; chat starts the model itself when it isn't running, waits while it loads, and shows the service log's reason when it can't. A GPU run that fails falls back to the processor.
- `[ terminal ]` on the bottom bar, and `/terminal`, `/models`, `/settings`, `/files`, `/packages`, `/new`, `/help` in any ask bar.
- Links (cloud key pages) open in the installed browser; with none, one click installs Firefox and opens it.
- Updates from the internet: CI signs packages with a fixed key (`alpine/keys/tripppin.rsa.pub`, secret `ABUILD_PRIVKEY`), numbers them by run, and publishes the repository to R2 (`/repo/v3.24/tripppin/<arch>`). `doas trip-update` (or Settings → update) upgrades everything; a computer installed before this runs `wget -qO- https://trippp.in/update | doas sh` once.

## Desktop GUI (branch `gui-final`)

The TUI is removed (`trip home`, `trip shell`, braille/follow helpers, ratatui and reedline). What exists now, all Rust (iced):

- Session: `session` starts Hyprland (`/etc/tripppin/hyprland.conf`) with `tripppin-desktop shell`; three quick failures, or `~/.config/tripppin/session` = `classic`, give a sway session with one full-screen terminal that prints "the desktop couldn't start - log: ..." (log in `$XDG_RUNTIME_DIR/hyprland.log`).
- Shell (`tripppin-desktop shell`): top bar, dock (borderless grid icon for ALL apps), overview (`Super+Tab` or 3-finger swipe up; canonicalizes blank Tripppin window classes so `Ask`/`Files`/`Apps`/`Settings` appear; drag window tiles onto any desktop card or `+ NEW` to move silently via `movetoworkspacesilent`), launcher (`Super+A`, packs sparse alphabetical sections cleanly across rows), layout keypad (`Super+Z`, 12 keys adding top/bottom horizontal slice layouts on keys `9`, `0`, `-`, `=`), quick settings with the notification log, Tripppin menu, dictation pill; Esc closes any open panel.
- Overview and layout keypad show live pictures of every window (`grim -T <stableId>`, our own windows too).
- Apps: Ask (single-instance socket routing on `tripppin-ask.sock` for chats and `--widget`, rich Markdown rendering, code-block copy buttons, clickable links, hideable Plan/Memory sidebar, half-screen responsive composer, and one-click Retry on failed turns), Files, Apps (store and launcher; incremental Discover/Installed/Updates loading so slow `apk`/`flatpak` update checks run asynchronously in the background), Settings (Wi-Fi, Bluetooth, sound, display, updates, widgets, AI permissions, about).
- Web widgets (`crates/widgets`): HTML/JS widgets in layer-shell hosts; built-in CLOCK, WEATHER, SYSTEM. Supervised host disables DMA-BUF rendering (`WEBKIT_DISABLE_DMABUF_RENDERER=1`), forces Cairo GTK rendering (`GSK_RENDERER=cairo`) without frame-buffer blanking, and disables WebKit's `bmalloc` scavenger (`Malloc=1`) on musl when unset; avoids installing a `SIGUSR1` handler (which JavaScriptCore uses for GC thread suspension); refreshes monitor bounds off-thread on Hyprland monitor/config events rather than polling `hyprctl` every tick or 16ms drag frame; raises widgets above a themed stage backdrop on `Super+W` (`Layer::Top` widgets over `Layer::Top` stage, `Layer::Overlay` frames), syncs live theme (`dark`/`light`) and signal colour changes immediately over `tripppin-widgets.sock` and on load finish, and drags lightweight arrange-mode frames cleanly without resizing live WebViews mid-drag; monitors main-loop liveness via a 30s monotonic heartbeat watchdog with phase logging; and clamps placement/geometry to the live monitor work area.
- Shell & desktops: Quick settings (`WI-FI` SSID ellipsized cleanly without clipping mid-word), notification log (clamped and scrollable on compact displays, deduplicates unchanged `SYSTEM · UPDATES` entries across restarts), menus, and outside-click catcher share one full-screen overlay layer (`tripppin-panel`) so Hyprland cannot trap pointer focus on an exclusive popup; `spawn()` falls back to `PATH` when `current_exe()` is absent on disk; window controls hide while a panel is open; clicking `+` in the bar marks desktops persistent in Hyprland so adding desktops `2, 3, 4, ...` keeps empty workspaces visible until closed.
- Widget screen (#107, #108): the shell no longer crashes when the widget host reports a scroll (DeskScroll fell through to an `unreachable!`); a second `tripppin-desktop shell` exits while one is running; scrolling is vertical only, from 0 to one row under the lowest widget. Settings → Appearance → Desk background: Dots (a dot every third of a 40 px cell, a cross every two cells) or Topography (contour lines of drifting, breathing Gaussian hills and hollows, marching squares on a 20 px grid, ten levels drawn as 1 px canvas paths at 8 fps; the terrain repeats down the canvas so it scrolls with the widgets; stops while windows cover the desk or the lock screen is up).
- Shell (`tripppin-desktop shell`): top bar (explicit `p.inset` background fill so contrast never breaks on Hyprland reload), dock (borderless grid icon for ALL apps), overview (`Super+Tab` or 3-finger swipe up, drag window tiles onto any desktop card or `+ NEW` to move silently via `movetoworkspacesilent`), layout keypad (`Super+Z`, 12 keys adding top/bottom horizontal slice layouts on keys `9`, `0`, `-`, `=`), quick settings with the notification log, Tripppin menu, dictation pill; Esc closes any open panel.
- Apps: Ask (single-instance socket routing on `tripppin-ask.sock` for chats and `--widget`, rich Markdown rendering, code-block copy buttons, clickable links, hideable Plan/Memory sidebar, half-screen responsive composer, one-click Retry on failed turns, and widget brief instructing omitting `every_secs` on button actions), Files, Apps (store and launcher), Settings (Wi-Fi, Bluetooth, sound, display, updates, widgets, AI permissions, about).
- Web widgets (`crates/widgets`): HTML/JS widgets in layer-shell hosts; built-in CLOCK, WEATHER, SYSTEM. `widget_create` and `bridge::start_sources` reject/skip `every_secs` timers on mutating action commands (e.g. `playerctl play-pause/next/previous`, `wpctl set-*`). Supervised host disables DMA-BUF rendering (`WEBKIT_DISABLE_DMABUF_RENDERER=1`), forces Cairo GTK rendering (`GSK_RENDERER=cairo`) without frame-buffer blanking, and disables WebKit's `bmalloc` scavenger (`Malloc=1`) on musl when unset; avoids installing a `SIGUSR1` handler (which JavaScriptCore uses for GC thread suspension); refreshes monitor bounds off-thread on Hyprland monitor/config events rather than polling `hyprctl` every tick or 16ms drag frame; raises widgets above a themed stage backdrop on `Super+W` (`Layer::Top` widgets over `Layer::Top` stage, `Layer::Overlay` frames), syncs live theme (`dark`/`light`) and signal colour changes immediately over `tripppin-widgets.sock` and on load finish, and drags lightweight arrange-mode frames cleanly without resizing live WebViews mid-drag; monitors main-loop liveness via a 30s monotonic heartbeat watchdog with phase logging; and clamps placement/geometry to the live monitor work area.
- Shell & desktops: Quick settings, notification log, menus, and outside-click catcher share one full-screen overlay layer (`tripppin-panel`) so Hyprland cannot trap pointer focus on an exclusive popup; window controls hide while a panel is open; clicking `+` in the bar marks desktops persistent in Hyprland so adding desktops `2, 3, 4, ...` keeps empty workspaces visible until closed.
- Overview (#123): each desktop card has the monitor's shape and shows its windows at their real places, scaled down; opening flies the current desktop's windows from where they are into the overview on a spring, and leaving (Esc, Super+Tab, a click on the backdrop, a card) flies them home, or the chosen desktop's windows out of its card. Super+Tab mid-flight turns it around. Hyprland leaves the `tripppin-overview` layer unanimated.
- Edge dwell (#124): a window dragged by its grip or with Super+drag and held 0.5 s on the left or right screen edge goes to the previous or next desktop (a new one past the last) while the drag carries on, so the drop lands there. Hyprland runs `shell --mdrag down|up` around Super+drag, and the shell polls the pointer only while one is active.
- Motion (#125, notes in `docs/research/fluid-ui.md`): rubber-band over-scroll that springs back (UIScrollView's formula) on the widget screen and the long lists in Ask, Settings, Files and Apps; shell panels slide out from the bar or dock and Settings pages rise in on springs; spacing moved onto an 8-pt grid. Frames run only while something moves.
- Debug & loop profiler (`crates/trip/src/diag.rs`, `trip debug on [--verbose] | off | status | tail | clear`): live-toggled OS-wide profiler (`TRIPPPIN_DEBUG` or `~/.config/tripppin/debug`) writing shell/widget/settings spans, slow subprocess runs, and watchdog phase logs to `$XDG_RUNTIME_DIR/tripppin-debug/os-loop.log`.
- Display & settings persistence: `03 Display` exposes live `availableModes` resolution/refresh switching alongside scale (saved in `display.json` and `settings.conf`); `settings.conf` always syncs at session start; `state.json` persists & restores brightness, volume/mute/default sink, and Bluetooth power; `05 Appearance` signal colour and motion apply live and persist; `06 Desktop -> Dock` toggles live; `Updates -> Restart now` invokes `/sbin/reboot`.
- Installer: `tripppin-desktop installer` opens full screen on the live ISO (backend `trip-install`).
- CLI kept: `trip ask`, `trip do`, `trip model`, `trip store`, `trip dictate`, `trip logo`, `trip hw`.

## System plumbing (branch `system`, #60 #62 #63 #64 #70)
- Session bus gets the display before portals start; `power-profiles-daemon` and `playerctl` in the base; zram swap (half of RAM, zstd) via `tripppin-zram`.
- Tiers: `cpu-8` (Qwen3.5 2B, 8K context) for 7 to 14.5 GiB; under 7 GiB goes cloud-first.
- Serving plans from live `MemAvailable`, keeps 2 threads for the desktop, 256 MiB prompt cache up to 16 GiB; a server killed mid-answer restarts at 8K then 4K (`.ctx-cap`) and the turn retries.
- Settings -> AI: Pause/Resume downloads, import a `.gguf` (catalog checksum match, else a custom entry in `custom.toml`). Apps and Updates skip network work offline (`install::reachable`).
- Automations: `~/.config/tripppin/automations/*.toml` (every/cron, battery/disk conditions), run by `trip automation run`, posting to `notify.jsonl`; Ask's `automation` tool adds, lists, removes.

## Security (branch `security-fixes`, #109 #110 #111)
- #109: wheel runs only `/usr/bin/trip-root` as root without a password (`doas.conf`); no more nopass `apk`, `rc-service`, `trip-update`, `reboot`. `trip-root` (Rust, `crates/trip/src/bin/trip-root.rs`, rules in `trip::rootcmd`) accepts `add|update|del NAME...` (names `^[a-z0-9][a-z0-9._+-]*$`, no flags, paths, URLs or repositories; `del` refuses system packages), `refresh`, `upgrade` (plain `trip-update`), `service NAME start|stop|restart` for a fixed list, `reboot`, `poweroff`, `suspend`; it runs fixed programs with a clean environment. Everything else through doas asks for the password. Apps, Updates, the AI's pkg/service tools, the model service and the power menus all go through it; contract tests check doas.conf, the APKBUILD and every literal request.
- #110: Settings → Updates → "Install updates automatically", on by default (`~/.config/tripppin/updates.json`). The shell looks every half hour; at most once a day, on an installed system on AC power and online, it runs `trip-root upgrade` and posts what changed (package old → new) to the notification log. It never restarts by itself; a failure is tried again later.
- #111: the installer refuses the live ISO's public password (`tripppin`, any case) in the UI and in `trip-install` (only the unattended test install passes `--test-login`), fails unless root's password is locked (`!`/`*` in shadow), and fails if the live `trip` user survives an install under another name.

## Polish (branch `polish`, #121 #122 #126 #129)
- #121: `tripppin-base` depends on font-noto, font-noto-devanagari, font-noto-emoji, font-noto-symbols and font-droid-nonlatin (CJK, Arabic, Thai...); about 34 MB compressed on the ISO (full Noto CJK would add 75 MB, so it is left out). iced/cosmic-text loads the fontconfig database next to the bundled faces and WebKit uses fontconfig, so no code was needed: Hindi, Japanese, Arabic, emoji and symbols render in Files on the laptop (before: boxes).
- #122: cosmic-text applies only the width axis of a variable font, so the bundled variable Inter Tight / JetBrains Mono drew every weight as Regular. The desktop now bundles static Inter (Regular, Medium, SemiBold, Bold; Latin, Greek, Cyrillic subset) and JetBrains Mono (Regular, Medium, Bold, ExtraBold); Inter replaces Inter Tight everywhere (web widgets use a subset variable Inter); default weight is Regular.
- #126: findings in `docs/research/perf-audit.md`; `alpine/soak.sh` samples RSS, threads, fds and CPU and fails on growth. Fixes: the Hyprland snapshot no longer clears the desk's dot cache, and the window-controls pointer poll is slower (200 ms) and cheaper (one request) while the pointer rests.
- #129: `iso.yml` runs weekly (Mondays 03:17 UTC, nightly channel, same gates). An automatic or manual update that touched linux-*, musl, openrc, mesa*, hyprland, trip or tripppin-base posts "Restart to finish updating" (`trip::autoupdate::changes_need_restart`).
