#!/bin/sh
# trip-install: install Tripppin from the live ISO to a disk (UEFI, GPT, btrfs root).
# Non-interactive; the `trip home` installer runs it (as root through doas) and reads stdout.
#
#   trip-install --disk /dev/vda --user ann --name "Ann Lee" [--hostname tripppin]
#                [--keyboard us] [--timezone UTC] [--wifi] --password-stdin
#
# The password is read from the first line of stdin (never argv, never a file). It must be
# the person's own: the live ISO's public password ("tripppin") is refused, except with
# --test-login (only the unattended test install uses it). root gets no usable password.
# stdout is machine-readable, one line each:
#   STEP <partition|format|system|bootloader|account>   PROGRESS <0-100>
#   INFO <text>   ERROR <text>   DONE
# Everything else (tool output) goes to /tmp/trip-install.log.
#
# Layout: p1 = 512M EFI system partition (/boot/efi), p2 = btrfs with subvolumes
#   @ (root, includes /boot) and @snapshots (mounted at /.snapshots).
# ERASES THE WHOLE DISK.
set -u

disk=; host=tripppin; user=; full=; kbd=us; tz=UTC; wifi=0; pwstdin=0; testlogin=0
while [ $# -gt 0 ]; do
	case $1 in
		--disk) disk=$2; shift ;;
		--hostname) host=$2; shift ;;
		--user) user=$2; shift ;;
		--name) full=$2; shift ;;
		--keyboard) kbd=$2; shift ;;
		--timezone) tz=$2; shift ;;
		--wifi) wifi=1 ;;
		--password-stdin) pwstdin=1 ;;
		--test-login) testlogin=1 ;;
		*) echo "ERROR unknown option $1"; exit 2 ;;
	esac
	shift
done

log=/tmp/trip-install.log
: > "$log"; chmod 600 "$log" 2>/dev/null
exec 2>>"$log"
die() { echo "ERROR $*"; exit 1; }
# Whether root's password field in shadow file $1 is locked ("!..." or "*"): no password works.
root_locked() { awk -F: '$1=="root"{f=$2; n++} END{exit !(n==1 && f ~ /^[!*]/)}' "$1"; }
step() { echo "STEP $1"; }
prog() { echo "PROGRESS $1"; }

[ "$(id -u)" = 0 ] || die "the installer needs root"
[ -n "$disk" ] || die "no disk given"
[ -n "$user" ] || die "no user name given"
[ "$pwstdin" = 1 ] || die "the password must come on stdin (--password-stdin)"
IFS= read -r pw || die "no password on stdin"
[ -n "$pw" ] || die "empty password"
[ "${#pw}" -ge 4 ] || die "the password is too short"
# The live ISO's password is public; an installed system never keeps it.
[ "$(printf '%s' "$pw" | tr -d ' \t' | tr 'A-Z' 'a-z')" != tripppin ] || [ "$testlogin" = 1 ] ||
	die "choose your own password (not the live USB's)"
case $user in [a-z]*) ;; *) die "bad user name" ;; esac
case $user in *[!a-z0-9_-]*|root) die "bad user name" ;; esac
case $host in ''|*[!a-zA-Z0-9-]*|-*) die "bad computer name" ;; esac
case $tz in *..*|/*|*[!A-Za-z0-9_/+-]*) die "bad time zone" ;; esac
case $kbd in *[!a-z0-9_:-]*|'') die "bad keyboard layout" ;; esac
[ -b "$disk" ] || die "$disk is not a disk"
name=${disk#/dev/}
[ -d "/sys/block/$name" ] || die "$disk is not a whole disk"
[ -d /sys/firmware/efi ] || die "this computer did not start in UEFI mode"

arch=$(uname -m)
repo=${TRIPPPIN_REPO:-}
if [ -z "$repo" ]; then
	for d in /media/cdrom/apks /media/*/apks; do
		[ -d "$d/$arch" ] && { repo=$d; break; }
	done
fi
[ -n "$repo" ] && [ -d "$repo/$arch" ] || die "the install files were not found (are you on the live USB stick?)"

# Never the medium we booted from, nor a disk with anything mounted.
mdev=$(df -P "$repo" 2>/dev/null | awk 'NR==2{print $1}')
mname=${mdev#/dev/}
mbase=$mname
if [ -e "/sys/class/block/$mname" ]; then
	mreal=$(readlink -f "/sys/class/block/$mname")
	[ -f "$mreal/partition" ] && mbase=$(basename "$(dirname "$mreal")")
fi
[ "$mbase" != "$name" ] || die "that is the disk you started from"
if grep -q "^/dev/$name" /proc/mounts; then die "something on that disk is in use"; fi
size=$(( $(cat "/sys/block/$name/size") * 512 ))
[ "$size" -ge 8000000000 ] || die "the disk is smaller than 8 GB"

case $arch in
	x86_64) grubtarget=x86_64-efi; extra="mesa-vulkan-intel mesa-vulkan-nouveau amd-ucode intel-ucode" ;;
	aarch64) grubtarget=arm64-efi; extra="mesa-vulkan-broadcom mesa-vulkan-panfrost" ;;
	*) die "unsupported processor $arch" ;;
esac

part() { case $disk in *[0-9]) echo "${disk}p$1" ;; *) echo "${disk}$1" ;; esac; }
esp=$(part 1); root=$(part 2)

cleanup() {
	for m in sys/firmware/efi/efivars sys proc dev boot/efi .snapshots; do umount "/mnt/$m" 2>/dev/null; done
	umount /mnt 2>/dev/null
}
trap cleanup EXIT

step partition; prog 1
modprobe vfat 2>/dev/null; modprobe btrfs 2>/dev/null
wipefs -a "$disk" >>"$log" 2>&1
printf 'label: gpt\n,512M,U\n,,L\n' | sfdisk --quiet "$disk" >>"$log" 2>&1 || die "could not partition the disk"
mdev -s 2>/dev/null || true
for i in 1 2 3 4 5 6 7 8 9 10; do [ -b "$root" ] && break; sleep 1; done
[ -b "$root" ] || die "the new partitions did not appear"
prog 5

step format
mkfs.vfat -F32 -n TRIPESP "$esp" >>"$log" 2>&1 || die "could not format the boot partition"
mkfs.btrfs -q -f -L tripppin "$root" >>"$log" 2>&1 || die "could not format the system partition"
mkdir -p /mnt
mount -t btrfs "$root" /mnt || die "could not mount the new disk"
btrfs subvolume create /mnt/@ >/dev/null && btrfs subvolume create /mnt/@snapshots >/dev/null || die "could not set up snapshots"
umount /mnt
opts=noatime,compress=zstd:1,ssd_spread
mount -t btrfs -o "$opts,subvol=@" "$root" /mnt || die "could not mount the new disk"
mkdir -p /mnt/.snapshots /mnt/boot/efi /mnt/dev /mnt/proc /mnt/sys
mount -t btrfs -o "$opts,subvol=@snapshots" "$root" /mnt/.snapshots
mount -t vfat "$esp" /mnt/boot/efi
mount --bind /dev /mnt/dev
mount -t proc proc /mnt/proc
mount -t sysfs sys /mnt/sys
mount --bind /sys/firmware/efi/efivars /mnt/sys/firmware/efi/efivars 2>/dev/null || true
prog 15

step system
mkdir -p /mnt/etc/apk/keys /mnt/etc/mkinitfs
cp /etc/apk/keys/* /mnt/etc/apk/keys/
# kms: the real GPU driver (and its firmware) loads in the initramfs, so the screen never
# changes hands from the firmware framebuffer (simpledrm) to it after the session started.
echo "features=\"ata base ext4 btrfs kms mmc nvme scsi usb virtio\"" > /mnt/etc/mkinitfs/mkinitfs.conf
# The full (offline) ISO carries a starter model and a few extra apps.
models=$(ls -d /media/*/models 2>/dev/null | head -n 1)
bundle=; [ -z "$models" ] || bundle="playerctl power-profiles-daemon"
pkgs="alpine-base alpine-conf linux-lts mkinitfs grub-efi efibootmgr btrfs-progs
	mesa-vulkan-ati mesa-vulkan-virtio
	tripppin-base trip llama-cpp-vulkan whisper-cpp tripppin-firmware $extra $bundle"
rcf=/tmp/trip-install.rc
# Everything is on the medium, so try without the network first; fall back to it for anything missing.
runapk() {
	rm -f "$rcf"
	{ apk add --root /mnt --initdb --keys-dir /etc/apk/keys "$@" $pkgs 2>&1; echo "$?" > "$rcf"; } | tee -a "$log" | \
	while IFS= read -r l; do
		case $l in
			\(*/*\)*)
				n=${l#\(}; n=${n%%/*}; t=${l#*/}; t=${t%%\)*}
				case $n$t in *[!0-9]*|'') continue ;; esac
				[ "$t" -gt 0 ] && prog $(( 15 + 70 * n / t ))
				echo "INFO $l" ;;
		esac
	done
	[ "$(cat "$rcf" 2>/dev/null)" = 0 ]
}
if ! runapk --no-network --no-cache --repository "$repo"; then
	echo "INFO fetching a few extra packages from the internet"
	runapk --repository "$repo" \
		--repository https://dl-cdn.alpinelinux.org/alpine/v3.24/main \
		--repository https://dl-cdn.alpinelinux.org/alpine/v3.24/community \
		|| die "could not install the system (see $log)"
fi
# The channel this image was built for (stable, beta or nightly) is the one it keeps updating from.
chan=$(cat /etc/tripppin/channel 2>/dev/null); case $chan in stable|beta) rp=$chan/ ;; *) chan=nightly; rp= ;; esac
mkdir -p /mnt/etc/tripppin; echo "$chan" > /mnt/etc/tripppin/channel
cat > /mnt/etc/apk/repositories <<REPOS
https://dl-cdn.alpinelinux.org/alpine/v3.24/main
https://dl-cdn.alpinelinux.org/alpine/v3.24/community
https://pub-052857967eb340c9b21102c25d478f53.r2.dev/repo/${rp}v3.24/tripppin
REPOS
prog 86

step bootloader
echo "$host" > /mnt/etc/hostname
printf "vfat\nnls_cp437\nnls_iso8859-1\n" >> /mnt/etc/modules
# (busybox blkid ignores -o value, so pick the UUID out of its normal line)
uuid_of() { blkid "$1" | sed -n 's/.* UUID="\([^"]*\)".*/\1/p'; }
ruuid=$(uuid_of "$root"); euuid=$(uuid_of "$esp")
cat > /mnt/etc/fstab <<FSTAB
UUID=$ruuid / btrfs $opts,subvol=@ 0 0
UUID=$ruuid /.snapshots btrfs $opts,subvol=@snapshots 0 0
UUID=$euuid /boot/efi vfat umask=0077 0 2
tmpfs /tmp tmpfs nosuid,nodev 0 0
FSTAB
mkdir -p /mnt/etc/default
cat > /mnt/etc/default/grub <<'GRUB'
GRUB_TIMEOUT=1
GRUB_DISABLE_SUBMENU=y
GRUB_DISABLE_RECOVERY=true
GRUB_CMDLINE_LINUX_DEFAULT="quiet loglevel=3 console=tty1"
GRUB_CMDLINE_LINUX="rootfstype=btrfs rootflags=subvol=@ modules=btrfs"
GRUB
prog 88
chroot /mnt sh -c 'mkinitfs $(ls /lib/modules | head -1)' >>"$log" 2>&1 || die "could not build the boot image"
prog 93
chroot /mnt grub-install --target=$grubtarget --efi-directory=/boot/efi --removable --no-nvram >>"$log" 2>&1 || die "could not install the bootloader"
chroot /mnt sh -c "grub-mkconfig -o /boot/grub/grub.cfg" >>"$log" 2>&1 || die "could not write the boot menu"
prog 96

step account
# root has no usable password: administration is the person's doas (wheel) with their own.
chroot /mnt passwd -l root >>"$log" 2>&1
root_locked /mnt/etc/shadow || die "could not lock the root account"
# The live "trip" user is only for the live system; the installed one is the person.
if [ "$user" != trip ]; then
	chroot /mnt deluser --remove-home trip >>"$log" 2>&1
	! chroot /mnt id trip >/dev/null 2>&1 || die "could not remove the live user"
fi
# (A user named "trip" already exists from the package; keep it.)
chroot /mnt id "$user" >/dev/null 2>&1 || chroot /mnt adduser -D -s /bin/ash -g "$full" "$user" >>"$log" 2>&1 || die "could not create your account"
for g in wheel video audio input seat netdev plugdev; do
	chroot /mnt addgroup -S "$g" >>"$log" 2>&1
	chroot /mnt addgroup "$user" "$g" >>"$log" 2>&1
done
# Models: the person (wheel) downloads, the model service reads.
mkdir -p /mnt/var/lib/tripppin/models
chroot /mnt chown root:wheel /var/lib/tripppin /var/lib/tripppin/models >>"$log" 2>&1
chmod 2775 /mnt/var/lib/tripppin /mnt/var/lib/tripppin/models
if [ -n "$models" ]; then
	cp "$models"/*.gguf /mnt/var/lib/tripppin/models/ >>"$log" 2>&1 || die "could not copy the bundled model"
	chroot /mnt rc-update add power-profiles-daemon default >>"$log" 2>&1
fi
# The password travels through a pipe only.
printf '%s:%s\n' "$user" "$pw" | chroot /mnt chpasswd -c sha512 || die "could not set your password"
unset pw
mkdir -p /mnt/etc/tripppin/sway.d
echo "$user" > /mnt/etc/tripppin/user
kvar=; case $kbd in *:*) kvar=${kbd#*:}; kbd=${kbd%%:*} ;; esac
{
	echo "input type:keyboard {"
	echo "    xkb_layout $kbd"
	[ -n "$kvar" ] && echo "    xkb_variant $kvar"
	echo "}"
} > /mnt/etc/tripppin/sway.d/10-keyboard.conf
ln -sf "/usr/share/zoneinfo/$tz" /mnt/etc/localtime
echo "$tz" > /mnt/etc/timezone
if [ "$wifi" = 1 ] && ls /var/lib/iwd/*.psk /var/lib/iwd/*.open >/dev/null 2>&1; then
	mkdir -p /mnt/var/lib/iwd && chmod 700 /mnt/var/lib/iwd
	cp /var/lib/iwd/*.psk /var/lib/iwd/*.open /mnt/var/lib/iwd/ 2>/dev/null
	chmod 600 /mnt/var/lib/iwd/* 2>/dev/null
fi
prog 99
sync
cleanup
trap - EXIT
prog 100
echo DONE
