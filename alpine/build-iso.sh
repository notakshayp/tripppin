#!/bin/sh
# Build the Tripppin live/installer ISO with Alpine's own mkimage, inside the builder container.
#
#   [TRIPPPIN_CHANNEL=stable|beta|nightly] [TRIPPPIN_VARIANT=core|full] alpine/build-iso.sh [aarch64|x86_64]
#
# TRIPPPIN_VARIANT=full builds the offline ISO: the starter model (the cpu-16 tier of
# models/catalog.toml) plus playerctl and power-profiles-daemon are on the medium, and the
# installer uses them. Output goes to alpine/out/iso/<arch>-full.
#
# Needs alpine/out/repo/<arch> from build-packages.sh. Output: alpine/out/iso/<arch>/*.iso
# (hybrid UEFI ISO; x86_64 also boots BIOS) plus checksums.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
arch=${1:-$(uname -m | sed 's/arm64/aarch64/')}
conn=${PODMAN_CONNECTION:-tripppin-build-root}
pm="podman --connection $conn"; [ "$conn" = local ] && pm="podman"
alpine=v3.24
channel=${TRIPPPIN_CHANNEL:-nightly}
variant=${TRIPPPIN_VARIANT:-core}
# KEEP_TMP=1 reuses the downloaded packages of the previous build (local runs on a slow network).
tmprm=/work/tmp; [ -z "${KEEP_TMP:-}" ] || tmprm="/work/tmp/apkovl_* /work/tmp/image-*"
case $variant in core|full) ;; *) echo "unknown variant $variant" >&2; exit 1 ;; esac
tag=v3.24.4
case $arch in
	aarch64) platform=linux/arm64 ;;
	x86_64) platform=linux/amd64 ;;
	*) echo "unknown arch $arch" >&2; exit 1 ;;
esac
[ -f "$here/out/repo/$arch/APKINDEX.tar.gz" ] || { echo "run build-packages.sh $arch first" >&2; exit 1; }

img=tripppin-alpine-builder:$arch
$pm build -q --platform "$platform" -f "$here/build/Containerfile" -t "$img" "$here/build" >/dev/null
vol=tripppin-iso-$arch${VOL_SUFFIX:-}
$pm volume exists "$vol" || $pm volume create "$vol" >/dev/null

# Stage the signed repository, public key and profile into the volume.
tar --no-xattrs -C "$here/out" -cf - repo/$arch keys/tripppin.rsa.pub -C "$here" mkimage | \
	$pm run --rm -i --platform "$platform" -v "$vol":/work "$img" \
	sh -c 'rm -rf /work/repo /work/mkimage /work/iso '"$tmprm"' && tar -C /work -xf - && mkdir -p /work/repo-root/tripppin && rm -rf /work/repo-root/tripppin/'"$arch"' && mv /work/repo/'"$arch"' /work/repo-root/tripppin/'"$arch"' && chown -R builder:abuild /work'
if [ -n "${ABUILD_PRIVKEY:-}" ]; then
	$pm run --rm -i --platform "$platform" -v "$vol":/work "$img" \
		sh -c 'cat > /work/keys/tripppin.rsa && chown builder:abuild /work/keys/tripppin.rsa && chmod 600 /work/keys/tripppin.rsa' < "$ABUILD_PRIVKEY"
else
	# Reuse the throwaway key from the package build (same volume layout as build-packages.sh).
	$pm run --rm --platform "$platform" -v tripppin-pkg-$arch${VOL_SUFFIX:-}:/pkg -v "$vol":/work "$img" \
		sh -c 'cp /pkg/keys/tripppin.rsa /work/keys/tripppin.rsa && chown builder:abuild /work/keys/tripppin.rsa && chmod 600 /work/keys/tripppin.rsa'
fi

$pm run --rm --platform "$platform" --privileged -v "$vol":/work "$img" su builder -c "
set -eu
mkdir -p ~/.abuild ~/.mkimage
printf 'PACKAGER_PRIVKEY=/work/keys/tripppin.rsa\nPACKAGER=\"Tripppin <hello@trippp.in>\"\n' > ~/.abuild/abuild.conf
cp /work/mkimage/* ~/.mkimage/
sudo cp /work/keys/tripppin.rsa.pub /etc/apk/keys/
sudo apk update -q
# update-kernel always adds the whole linux-firmware to the modloop; use only our subset.
sudo sed -i 's/PACKAGES=\"\$PACKAGES linux-\$FLAVOR linux-firmware\"/PACKAGES=\"\$PACKAGES linux-\$FLAVOR\"/' /usr/sbin/update-kernel
grep -q 'linux-firmware\"' /usr/sbin/update-kernel && { echo 'update-kernel patch failed' >&2; exit 1; }
cd ~/aports/scripts
mkdir -p /work/iso /work/tmp
TRIPPPIN_CHANNEL=$channel TRIPPPIN_VARIANT=$variant sh mkimage.sh --tag $tag --outdir /work/iso --workdir /work/tmp --arch $arch --hostkeys \
	--repository https://dl-cdn.alpinelinux.org/alpine/$alpine/main \
	--repository https://dl-cdn.alpinelinux.org/alpine/$alpine/community \
	--repository /work/repo-root/tripppin \
	--profile tripppin
ls -l /work/iso
"

if [ "$variant" = full ]; then
	tier() { awk -v want="$1" -F' *= *' '/^\[\[tier\]\]/{t=1; id=""} t && $1=="id"{gsub(/"/,"",$2); id=$2} id=="cpu-16" && $1==want{gsub(/"/,"",$2); print $2; exit}' "$here/../models/catalog.toml"; }
	murl=${TRIPPPIN_MODEL_URL:-$(tier url)}; mfile=${TRIPPPIN_MODEL_FILE:-$(tier file)}; msha=${TRIPPPIN_MODEL_SHA256:-$(tier sha256)}
	[ -n "$murl" ] && [ -n "$mfile" ] && [ -n "$msha" ] || { echo "no starter model in models/catalog.toml" >&2; exit 1; }
	$pm run --rm --platform "$platform" -v "$vol":/work -e MURL="$murl" -e MFILE="$mfile" -e MSHA="$msha" "$img" sh -ec '
		mkdir -p /work/models && cd /work/models
		echo "$MSHA  $MFILE" | sha256sum -c - >/dev/null 2>&1 || { curl -fL --retry 3 -o "$MFILE" "$MURL"; echo "$MSHA  $MFILE" | sha256sum -c -; }
		iso=$(ls /work/iso/*.iso)
		xorriso -indev "$iso" -outdev "$iso.full" -boot_image any replay -map "/work/models/$MFILE" "/models/$MFILE" -commit
		mv "$iso.full" "$iso"
		ls -l /work/iso'
	outdir=$here/out/iso/$arch-full
else
	outdir=$here/out/iso/$arch
fi
rm -rf "$outdir" && mkdir -p "$outdir"
$pm run --rm --platform "$platform" -v "$vol":/work "$img" sh -c 'cd /work/iso && tar -cf - .' | tar -C "$outdir" -xf -
ls -lh "$outdir"
