#!/bin/sh
# Boots a built ISO in QEMU, headless, and checks it. Used by CI before anything is published.
#
#   alpine/smoke.sh boot    ISO ARCH            boot the live system; pass when it reports SMOKE-PASS
#   alpine/smoke.sh install ISO ARCH OUT.qcow2  install onto a blank disk, shrink it into a qcow2
#   alpine/smoke.sh run     ISO ARCH DISK.qcow2 SCRIPT   boot the live system with the disk attached and run SCRIPT as root
#   alpine/smoke.sh disk    DISK.qcow2 ARCH     boot an installed disk through its own bootloader; pass on SMOKE-PASS
#
# The kernel and initramfs are taken from the ISO and started directly, so the command line can
# carry tripppin.smoke / tripppin.autoinstall (the live system's services act on them).
# Env: WORK (scratch dir, default a new temp dir), TIMEOUT (seconds, default 900), KEEP=1 keeps WORK.
set -eu
cmd=${1:?usage: smoke.sh boot|install|run|disk ...}
iso=${2:?iso}
arch=${3:?arch}
out=${4:-}
script=${5:-}
timeout=${TIMEOUT:-900}
work=${WORK:-$(mktemp -d)}
mkdir -p "$work"
cleanup() {
	if [ -n "${qpid:-}" ]; then kill "$qpid" 2>/dev/null || :; fi
	rm -rf "$work"
}
[ "${KEEP:-}" = 1 ] || trap cleanup EXIT
serial=$work/serial.log
: > "$serial"

find_fw() { for f in "$@"; do [ -f "$f" ] && { echo "$f"; return 0; }; done; return 1; }
case $arch in
	x86_64)
		qemu=qemu-system-x86_64
		fw=$(find_fw /usr/share/ovmf/OVMF.fd /usr/share/OVMF/OVMF.fd /opt/homebrew/share/qemu/edk2-x86_64-code.fd /usr/share/qemu/OVMF.fd) || fw=
		con=ttyS0
		mach="-machine q35 -vga std" ;;
	aarch64)
		qemu=qemu-system-aarch64
		fw=$(find_fw /opt/homebrew/share/qemu/edk2-aarch64-code.fd /usr/share/AAVMF/AAVMF_CODE.fd /usr/share/qemu-efi-aarch64/QEMU_EFI.fd) || { echo "no aarch64 UEFI firmware"; exit 2; }
		con=ttyAMA0
		mach="-machine virt,highmem=on -device virtio-gpu-pci" ;;
	*) echo "unknown arch $arch"; exit 2 ;;
esac
# Fastest accelerator that works here.
host=$(uname -m | sed 's/arm64/aarch64/')
if [ "$host" = "$arch" ] && [ "$(uname -s)" = Darwin ]; then accel="-accel hvf -cpu host"
elif [ "$host" = "$arch" ] && [ -w /dev/kvm ]; then accel="-accel kvm -cpu host"
else accel="-accel tcg -cpu max"; fi
[ -z "$fw" ] || fw="-bios $fw"

# Kernel and initramfs out of the ISO.
if [ "$cmd" = disk ]; then :
elif command -v xorriso >/dev/null 2>&1; then
	xorriso -osirrox on -indev "$iso" -extract /boot/vmlinuz-lts "$work/vmlinuz" -extract /boot/initramfs-lts "$work/initramfs" \
		-extract /boot/grub/grub.cfg "$work/grub.cfg" >/dev/null 2>&1
else
	bsdtar -xf "$iso" -C "$work" boot/vmlinuz-lts boot/initramfs-lts boot/grub/grub.cfg
	mv "$work/boot/vmlinuz-lts" "$work/vmlinuz"
	mv "$work/boot/initramfs-lts" "$work/initramfs"
	mv "$work/boot/grub/grub.cfg" "$work/grub.cfg"
fi
[ "$cmd" = disk ] || { [ -s "$work/vmlinuz" ] && [ -s "$work/initramfs" ]; } || { echo "could not read the kernel from $iso"; exit 1; }

base="loglevel=3 modules=loop,squashfs,sd-mod,usb-storage,btrfs,sr-mod,virtio_blk,virtio_scsi,iso9660 console=$con"
if [ "$cmd" != disk ]; then
	# Direct kernel boot skips GRUB. Use the ISO's own live root limit,
	# including Alpine's default for older images. Accept only a numeric percentage.
	limit=$(awk '$1 == "linux" { for (i=3; i<=NF; i++) if ($i ~ /^rootflags=size=[0-9]+%$/) { print $i; exit } }' "$work/grub.cfg")
	[ -z "$limit" ] || base="$base $limit"
fi
disk=
case $cmd in
	boot) append="$base tripppin.smoke" ;;
	install)
		[ -n "$out" ] || { echo "install needs OUT.qcow2"; exit 2; }
		qemu-img create -q -f qcow2 "$work/disk.qcow2" 12G
		disk="-drive if=none,id=hd,file=$work/disk.qcow2,format=qcow2 -device virtio-blk-pci,drive=hd"
		append="$base tripppin.autoinstall=/dev/vda" ;;
	run)
		[ -f "$out" ] && [ -f "$script" ] || { echo "run needs DISK.qcow2 and SCRIPT"; exit 2; }
		cp "$out" "$work/disk.qcow2"
		disk="-drive if=none,id=hd,file=$work/disk.qcow2,format=qcow2 -device virtio-blk-pci,drive=hd"
		append="$base tripppin.run=$(gzip -9c < "$script" | base64 | tr -d '\n')" ;;
	disk) ;;
	*) echo "unknown command $cmd"; exit 2 ;;
esac

if [ "$cmd" = disk ]; then
	# An installed disk starts through its own boot menu (UEFI), like on a real machine.
	cp "$iso" "$work/disk.qcow2"
	boot="-drive if=none,id=hd,file=$work/disk.qcow2,format=qcow2 -device virtio-blk-pci,drive=hd"
else
	boot="-kernel $work/vmlinuz -initrd $work/initramfs -append \"$append\" -device virtio-scsi-pci,id=scsi -drive if=none,id=cd,media=cdrom,readonly=on,file=$iso -device scsi-cd,drive=cd $disk"
fi
# shellcheck disable=SC2086
eval "exec $qemu $mach $accel -smp 2 -m 3072 $fw $boot" \
	-netdev user,id=n0 -device virtio-net-pci,netdev=n0 \
	-display none -monitor none -serial "file:$serial" -no-reboot &
qpid=$!

# Wait for the verdict in the serial log.
want=SMOKE-PASS; bad=SMOKE-FAIL
[ "$cmd" = install ] && { want=^DONE; bad=^ERROR; }
[ "$cmd" = run ] && { want=RUN-DONE; bad=NEVER-MATCHES; }
n=0
while [ "$n" -lt "$timeout" ]; do
	# A partial live install may reach getty without installing the smoke service.
	if grep -qE 'ERROR: .*No space left on device|ERROR: System state may be inconsistent' "$serial"; then
		verdict=unpack-failed
		break
	fi
	if grep -q "$want" "$serial"; then verdict=pass; break; fi
	if grep -q "$bad" "$serial"; then verdict=fail; break; fi
	kill -0 "$qpid" 2>/dev/null || { verdict=died; break; }
	sleep 2; n=$((n + 2))
done
verdict=${verdict:-timeout}
if [ "$verdict" != pass ]; then
	echo "--- first boot errors"
	grep -E 'ERROR: |[0-9]+ errors;|SMOKE FAIL' "$serial" | sed 's/^.*ERROR: /ERROR: /' | head -n 10
fi
echo "--- serial (tail)"; tr -d '\r' < "$serial" | tail -n "${TAIL:-40}"

[ "$verdict" = pass ] || { echo "smoke: $verdict"; kill "$qpid" 2>/dev/null; exit 1; }
if [ "$cmd" = run ] && [ "${SAVE_DISK:-}" = 1 ]; then
	wait "$qpid" 2>/dev/null || true
	cp "$work/disk.qcow2" "$out"
fi
if [ "$cmd" = install ]; then
	# The installer powers the machine off when it is done.
	wait "$qpid" 2>/dev/null || true
	qemu-img convert -O qcow2 -c "$work/disk.qcow2" "$out"
	ls -lh "$out"
fi
kill "$qpid" 2>/dev/null || true
echo "smoke: pass"
