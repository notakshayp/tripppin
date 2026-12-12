# Performance and memory audit (#126)

Measured on the x86_64 laptop (Hyprland session, Qwen3.5-4B loaded), with `alpine/soak.sh`: RSS,
threads, open fds and CPU read from `/proc` every 30 s. Two runs of 24 and 21 minutes, each
exercising the session every 30 s (desktop switches 2, 3, 1; widget scroll with `vptr`; the first 20
rounds also sent the Ask and Settings open requests). The long-lived processes had also been up for
6 h 40 min at the time of the first run, with no drift in that time.

## Results

| process | RSS | growth over run | fds | threads | CPU |
|---|---|---|---|---|---|
| `tripppin-desktop shell` (supervisor) | 6.5 MB | 0 | 5 | 1 | 0.0 % |
| `tripppin-desktop shell` (child) | 98-101 MB | +0 to +1.3 MB | 63 | 40 | **4.4-5.7 %** at idle |
| `tripppin-desktop widgets` | 20-27 MB | 0 | 15 | 22 | 0.04-0.22 % |
| `tripppin-widgets` | 87 MB | 0 | 4 | 1 | 0.0 % |
| `tripppin-widgets --host` (WebKit) | 156 MB | 0 | 43 | 27 | 0.1-0.2 % |
| `trip serve` (tripd) | 6.9 MB | 0 | stable | stable | 0.05 % |
| `llama-server` (Qwen3.5-4B Q4) | 88 MB (model is mmapped) | 0 | n/a (other user) | 18 | 0.0 % idle |
| `tripppin-desktop ask` / `settings` (resident windows) | 104 / 96 MB | 0 | 31 / 30 | 30 / 29 | 0.0 % |

No leak: RSS, fds and thread counts are flat in every process, including across 20 Ask and
Settings open requests. (Ask and Settings are single-instance: a second launch only signals the
running one, so "open and close 20 times" exercises the signal path, not a fresh window each time.)

## The one hot spot: the shell child at 4-5 % CPU while idle

- Idle for 30 s with nothing happening: 102 ticks per 20 s (about 5 %), all on the main thread
  (`tripppin-deskto`), with no window open and with a focused window alike, so it is not the 100 ms
  window-controls pointer poll. The poll only matters once a window is focused.
- Twelve desktop switches cost 4 ticks, a widget scroll 1, five Ask signals 2. These are cheap, so
  it is not event handling either.
- The cost is a steady redraw of the full-screen desk: the shell's dot lattice is about 12 000
  fills per frame, and `canvas::Cache` keeps geometry, not pixels, so every redraw (the 2 s tick
  among them) re-rasterises it on the CPU.
- Changes made (not yet measured on the machine, because replacing the live shell was not
  permitted from the agent session; the numbers above are the before): the Hyprland snapshot no
  longer clears the desk cache (the lattice depends only on palette, size and scroll, which clear
  it themselves), and the window-controls poll runs every 200 ms while the pointer rests with one
  request instead of two (100 ms with controls up, 33 ms while dragging).
- Still to do if idle stays above 0.5 %: draw the lattice once into an image handle (a single blit)
  instead of 12 000 fills, and only send `Tick` to the view when the status changed.

A first soak that ran during a release build showed the shell's CPU climbing from 140 to 270 ticks
per round; that was contention from the build on the same machine (the later run without builds is
flat), so soak on a quiet machine.

## The soak test

`alpine/soak.sh [-m minutes] [-i seconds] [-x exercise]` writes a CSV and fails (exit 1) when a
process's RSS (+8 MB), fds (+4), threads (+2) grow between the second and last quarter of the run,
or its mean CPU exceeds 3 %. Run it on a live session; CI has no desktop session to watch.
