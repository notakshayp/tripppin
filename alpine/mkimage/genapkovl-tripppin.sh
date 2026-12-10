#!/bin/sh -e
# Builds the apkovl (initial /etc) for the live ISO. Modelled on aports genapkovl-dhcp.sh.

HOSTNAME="$1"
[ -n "$HOSTNAME" ] || { echo "usage: $0 hostname"; exit 1; }

cleanup() { rm -rf "$tmp"; }
tmp="$(mktemp -d)"
trap cleanup EXIT

rc_add() {
	mkdir -p "$tmp"/etc/runlevels/"$2"
	ln -sf /etc/init.d/"$1" "$tmp"/etc/runlevels/"$2"/"$1"
}

mkdir -p "$tmp"/etc/apk
echo "$HOSTNAME" > "$tmp"/etc/hostname

# Everything the image needs is on the ISO; trip update later adds the network repository.
cat > "$tmp"/etc/apk/world <<EOF
alpine-base
alpine-conf
tripppin-base
trip
llama-cpp-vulkan
whisper-cpp
mkinitfs
btrfs-progs
dosfstools
efibootmgr
grub-efi
sfdisk
mesa-vulkan-ati
mesa-vulkan-virtio
vulkan-tools
EOF

# LIVE IMAGE ONLY (this apkovl is never installed): the unprivileged live user may run the
# installer and restart without a password (doas uses the LAST matching rule, so this file sorts last).
# The live system installs from the stick first, then from the internet (apps, updates).
# The channel (stable, beta, nightly) this image follows; the installer carries it to the disk.
chan=${TRIPPPIN_CHANNEL:-nightly}
case $chan in stable|beta) rp=$chan/ ;; nightly) rp= ;; *) echo "bad TRIPPPIN_CHANNEL $chan" >&2; exit 1 ;; esac
mkdir -p "$tmp"/etc/tripppin
echo "$chan" > "$tmp"/etc/tripppin/channel
cat > "$tmp"/etc/apk/repositories <<EOF
/media/cdrom/apks
https://dl-cdn.alpinelinux.org/alpine/v3.24/main
https://dl-cdn.alpinelinux.org/alpine/v3.24/community
https://pub-052857967eb340c9b21102c25d478f53.r2.dev/repo/${rp}v3.24/tripppin
EOF

mkdir -p "$tmp"/etc/doas.d
cat > "$tmp"/etc/doas.d/zz-live-installer.conf <<'EOF'
permit nopass trip as root cmd /usr/bin/trip-install
permit nopass trip as root cmd /sbin/reboot
permit nopass trip as root cmd /sbin/poweroff
EOF
chmod 600 "$tmp"/etc/doas.d/zz-live-installer.conf

mkdir -p "$tmp"/etc/iwd
cat > "$tmp"/etc/iwd/main.conf <<'EOF'
[General]
EnableNetworkConfiguration=false
[Network]
NameResolvingService=resolvconf
EOF

# Console: autologin the primary user on tty1 and run the compositor from its profile.
cat > "$tmp"/etc/inittab <<'EOF'
::sysinit:/sbin/openrc sysinit
::sysinit:/sbin/openrc boot
::wait:/sbin/openrc default

tty1::respawn:/sbin/getty -n -l /usr/libexec/tripppin/autologin 38400 tty1 # tripppin
tty2::respawn:/sbin/getty 38400 tty2
tty3::respawn:/sbin/getty 38400 tty3

::ctrlaltdel:/sbin/reboot
::shutdown:/sbin/openrc shutdown
EOF

rc_add devfs sysinit
rc_add dmesg sysinit
rc_add udev sysinit
rc_add udev-trigger sysinit
rc_add modloop sysinit

rc_add modules boot
rc_add sysctl boot
rc_add hostname boot
rc_add bootmisc boot
rc_add syslog boot
rc_add loopback boot

for s in trip-runtime seatd dbus iwd bluetooth dhcpcd acpid chronyd tripppin-llm tripppin-smoke tripppin-autoinstall; do rc_add $s default; done

rc_add mount-ro shutdown
rc_add killprocs shutdown
rc_add savecache shutdown

tar -c -C "$tmp" etc | gzip -9n > "$HOSTNAME.apkovl.tar.gz"
