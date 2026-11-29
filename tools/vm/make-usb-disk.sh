#!/usr/bin/env bash
# Runs as root inside a test VM: formats the (empty) USB disk added by
# `vm.sh usb-disk` as ext4 labelled CLE-USB, owned by the test user, like a
# freshly bought USB stick. Personas "plug it in" by mounting it under /media.
set -euo pipefail
dev=/dev/$(lsblk -dno NAME,TRAN | awk '$2 == "usb" { print $1 }' | head -1)
[ "$dev" != /dev/ ] || { echo "no USB disk found"; exit 1; }
mkfs.ext4 -q -F -L CLE-USB "$dev"
mkdir -p /mnt/usb
mount "$dev" /mnt/usb
chown alex: /mnt/usb
umount /mnt/usb
lsblk -o NAME,SIZE,TRAN,LABEL "$dev"
echo "USB disk ready"
