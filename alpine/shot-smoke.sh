#!/bin/sh
# Builds the desktop on Alpine (musl, like the real system) and opens each app under a headless
# Wayland compositor at 1280x720 and 1920x1080, saving a PNG with --shot. Catches startup and
# rendering panics that tests on Ubuntu (glibc) can't.
#
#   alpine/shot-smoke.sh [x86_64|aarch64]      from the host (needs podman); PNGs land in alpine/out/shots/
#   alpine/shot-smoke.sh --inside              the part that runs in the container (as root)
# Env: CACHE (directory for cargo's registry and target, default alpine/out/shot-cache).
set -eu
here=$(cd "$(dirname "$0")" && pwd)

if [ "${1:-}" != --inside ] && [ "${1:-}" != --run ]; then
	arch=${1:-$(uname -m | sed 's/arm64/aarch64/')}
	case $arch in aarch64) platform=linux/arm64 ;; x86_64) platform=linux/amd64 ;; *) echo "unknown arch $arch" >&2; exit 1 ;; esac
	conn=${PODMAN_CONNECTION:-tripppin-build-root}
	pm="podman --connection $conn"; [ "$conn" = local ] && pm="podman"
	cache=${CACHE:-$here/out/shot-cache}
	mkdir -p "$cache" "$here/out/shots"
	img=tripppin-alpine-builder:$arch
	$pm build -q --platform "$platform" -f "$here/build/Containerfile" -t "$img" "$here/build" >/dev/null
	exec $pm run --rm --platform "$platform" --user root --cap-add SYS_NICE -v "$here/..":/src:ro -v "$cache":/cache -v "$here/out/shots":/shots \
		"$img" sh /src/alpine/shot-smoke.sh --inside
fi

if [ "${1:-}" = --inside ]; then
apk add --no-cache -q linux-pam-dev clang-dev gtk4.0-dev webkit2gtk-6.0-dev gtk4-layer-shell-dev \
	wayland-dev libxkbcommon-dev pkgconf sway ttf-dejavu
export CARGO_HOME=/cache/cargo CARGO_TARGET_DIR=/cache/target
cd /src
cargo build --locked -p desktop 2>&1 | tail -n 5
chmod 777 /shots
# sway won't run as root: the rest is done as the builder user.
exec su builder -c "sh /src/alpine/shot-smoke.sh --run"
fi
bin=/cache/target/debug/tripppin-desktop

export XDG_RUNTIME_DIR=/tmp/xdg
mkdir -p "$XDG_RUNTIME_DIR" && chmod 700 "$XDG_RUNTIME_DIR"
export WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman HOME=/tmp/home
mkdir -p "$HOME"
echo 'output HEADLESS-1 mode 1920x1080' > /tmp/sway.conf
sway -c /tmp/sway.conf >/tmp/sway.log 2>&1 &
n=0; while [ -z "$(ls "$XDG_RUNTIME_DIR"/wayland-* 2>/dev/null | grep -v lock | head -n 1)" ]; do
	n=$((n + 1)); [ "$n" -lt 30 ] || { echo "the compositor didn't start"; tail -n 20 /tmp/sway.log; exit 1; }; sleep 1
done
export WAYLAND_DISPLAY=$(basename "$(ls "$XDG_RUNTIME_DIR"/wayland-* | grep -v lock | head -n 1)")
export SWAYSOCK; SWAYSOCK=$(ls "$XDG_RUNTIME_DIR"/sway-ipc.* | head -n 1)

fail=0
for size in 1280x720 1920x1080; do
	swaymsg output HEADLESS-1 mode "$size" >/dev/null
	for app in ask files apps settings; do
		png=/shots/$app-$size.png
		rm -f "$png"
		if ICED_BACKEND=tiny-skia TRIPPPIN_SHOT_SIZE=$size timeout 90 "$bin" $app --shot "$png" >/tmp/$app.log 2>&1 && [ -s "$png" ]; then
			echo "ok   $app $size"
		else
			echo "FAIL $app $size"; tail -n 15 /tmp/$app.log; fail=1
		fi
	done
done
exit $fail
