#!/bin/sh
# Check idle actions without touching a running session or any power controls.
set -eu
base=$(cd "$(dirname "$0")/packages/tripppin-base" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/tripppin"
printf '%s\n' '#!/bin/sh' 'exit 0' > "$tmp/pkill"
cat > "$tmp/swayidle" <<'STUB'
#!/bin/sh
printf '%s\n' "$@"
STUB
chmod +x "$tmp/pkill" "$tmp/swayidle"
watch() {
    XDG_CONFIG_HOME="$tmp" XDG_RUNTIME_DIR="$tmp" WAYLAND_DISPLAY=wayland-7 PATH="$tmp:$PATH" sh "$base/idle"
}
watch > "$tmp/actions"
grep -Fxq 'kitty --detach --class tripppin-screensaver --start-as=fullscreen trip logo --art' "$tmp/actions"
grep -Fxq 'tripppin-desktop lock' "$tmp/actions"
grep -Fxq 'wayland-7' "$tmp/tripppin-display"
printf '%s\n' screensaver=0 lock=2 > "$tmp/tripppin/idle.conf"
watch > "$tmp/actions"
printf '%s\n' -w timeout 120 'tripppin-desktop lock' before-sleep /usr/libexec/tripppin/lock-before-sleep | cmp - "$tmp/actions"
printf '%s\n' screensaver=0 lock=0 > "$tmp/tripppin/idle.conf"
watch > "$tmp/actions"
printf '%s\n' -w before-sleep /usr/libexec/tripppin/lock-before-sleep | cmp - "$tmp/actions"

# Exercise confirmation checks with a synthetic proc tree, including PID reuse.
(
    cd "$tmp"
    mkdir -p proc/123
    sed "s|/proc/|$tmp/proc/|g" "$base/lock-before-sleep" |
        sed -n '/^ready() {/,/^}/p' > "$tmp/ready.sh"
    . "$tmp/ready.sh"
    stat() { printf '%s\n' 456; }
    printf '123\n' > tripppin-lock-confirmed
    printf 'tripppin-deskto\n' > proc/123/comm
    printf 'tripppin-desktop\000lock\000' > proc/123/cmdline
    printf '1: FLOCK ADVISORY WRITE 123 00:01:456 0 EOF\n' > proc/locks
    ready
    printf 'tripppin-desktop\000settings\000' > proc/123/cmdline
    if ready; then echo 'Accepted a reused PID' >&2; exit 1; fi
    printf 'tripppin-desktop\000lock\000' > proc/123/cmdline
    printf '1: FLOCK ADVISORY WRITE 999 00:01:456 0 EOF\n' > proc/locks
    if ready; then echo 'Accepted another process guard' >&2; exit 1; fi
    printf '1: FLOCK ADVISORY WRITE 123 00:01:789 0 EOF\n' > proc/locks
    if ready; then echo 'Accepted another guard inode' >&2; exit 1; fi
)
