#!/usr/bin/env bash
# Disposable, low-end test VMs for pc-setup-assistant (QEMU/KVM + cloud images).
#
#   tools/vm/vm.sh fetch                      # download + verify the cloud images
#   tools/vm/vm.sh start debian               # boot a fresh VM (2 vCPU, 2 GB RAM)
#   tools/vm/vm.sh provision debian           # NetworkManager + simulated Wi-Fi + the binary
#   tools/vm/vm.sh snapshot debian            # remember this clean state
#   tools/vm/vm.sh reset debian               # go back to it (before each persona)
#   tools/vm/vm.sh push debian <binary>       # install another build (e.g. a branch's) into the VM
#   tools/vm/vm.sh windows-disk debian [size] # add a second disk holding a fake Windows install
#                                             # (default 40G; 28000M makes Windows "too full")
#   tools/vm/vm.sh usb-disk debian [size]     # plug an empty USB disk (ext4, label CLE-USB) into the VM
#   tools/vm/vm.sh ssh debian [command...]    # log in as the test user "alex"
#   tools/vm/vm.sh stop debian
#
# Distros: debian (Debian 13, legacy BIOS, old CPU without AVX2), arch (UEFI),
# fedora (Fedora 45, UEFI). The test user is "alex", password "sunflower".
# State lives in $PCSA_VM_DIR (default: ~/.cache/pc-setup-assistant-vms).
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
V="${PCSA_VM_DIR:-$HOME/.cache/pc-setup-assistant-vms}"
mkdir -p "$V/images" "$V/run"
OVMF_CODE="${OVMF_CODE:-/usr/share/edk2/x64/OVMF_CODE.4m.fd}"
OVMF_VARS="${OVMF_VARS:-/usr/share/edk2/x64/OVMF_VARS.4m.fd}"

cmd=${1:-help}; d=${2:-}; shift $(( $# >= 2 ? 2 : $# )) || true

case $d in
  debian) PORT=2201; FW=bios; CPU=Westmere; GROUPS_=sudo ;;   # old CPU: no AVX/AVX2
  arch)   PORT=2202; FW=uefi; CPU=host;     GROUPS_=wheel ;;
  fedora) PORT=2203; FW=uefi; CPU=host;     GROUPS_=wheel ;;
  "") [ "$cmd" = fetch ] || [ "$cmd" = help ] || { echo "which distro? debian | arch | fedora"; exit 2; } ;;
  *) echo "unknown distro $d"; exit 2 ;;
esac
D="$V/run/$d"
[ -f "$V/id_test" ] || ssh-keygen -q -t ed25519 -N "" -C pcsa-vm-test -f "$V/id_test"
SSH_OPTS=(-i "$V/id_test" -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=5)
SSH=(ssh "${SSH_OPTS[@]}" -p "${PORT:-0}" alex@127.0.0.1)

boot() { # $1 = disk image
  local fw=() extra=()
  # Optional second disk with a fake Windows install (see windows-disk).
  [ -f "$D/windows.qcow2" ] && extra=(-drive "file=$D/windows.qcow2,if=virtio,format=qcow2")
  # Optional USB disk (see usb-disk).
  [ -f "$D/usb.qcow2" ] && extra+=(-device qemu-xhci,id=xhci -drive "if=none,id=usbdisk,file=$D/usb.qcow2,format=qcow2"
    -device usb-storage,bus=xhci.0,drive=usbdisk,removable=on)
  if [ "$FW" = uefi ]; then
    [ -f "$D/vars.fd" ] || cp "$OVMF_VARS" "$D/vars.fd"
    fw=(-drive "if=pflash,format=raw,readonly=on,file=$OVMF_CODE" -drive "if=pflash,format=raw,file=$D/vars.fd")
  fi
  qemu-system-x86_64 -name "pcsa-$d" -machine q35,accel=kvm -cpu "$CPU" -smp 2 -m 2048 "${fw[@]}" \
    -drive "file=$1,if=virtio,format=qcow2" "${extra[@]}" -drive "file=$D/seed.iso,media=cdrom" \
    -nic "user,model=virtio-net-pci,hostfwd=tcp:127.0.0.1:$PORT-:22" \
    -display none -serial "file:$D/serial.log" -daemonize -pidfile "$D/qemu.pid"
}

fresh_disk() {
  qemu-img create -q -f qcow2 -b "$D/clean.qcow2" -F qcow2 "$D/disk.qcow2"
  [ -f "$D/clean-vars.fd" ] && cp "$D/clean-vars.fd" "$D/vars.fd"
  return 0
}

wait_ssh() {
  for _ in $(seq 1 120); do
    if "${SSH[@]}" 'cloud-init status --wait >/dev/null 2>&1; true' 2>/dev/null; then return 0; fi
    sleep 3
  done
  echo "$d did not come up"; tail -20 "$D/serial.log"; return 1
}

stop_vm() {
  local pid
  pid=$(cat "$D/qemu.pid" 2>/dev/null) || return 0
  if kill "$pid" 2>/dev/null; then
    while kill -0 "$pid" 2>/dev/null; do sleep 0.5; done
  fi
  rm -f "$D/qemu.pid"
}

case $cmd in
fetch)
  cd "$V/images"
  curl -fSLo debian.qcow2 https://cloud.debian.org/images/cloud/trixie/latest/debian-13-generic-amd64.qcow2
  curl -fsSL https://cloud.debian.org/images/cloud/trixie/latest/SHA512SUMS | grep ' debian-13-generic-amd64.qcow2$' | awk '{print $1"  debian.qcow2"}' | sha512sum -c
  arch=$(curl -fsSL https://geo.mirror.pkgbuild.com/images/latest/ | grep -o 'Arch-Linux-x86_64-cloudimg-[0-9.]*qcow2' | sort -u | tail -1)
  curl -fSLo arch.qcow2 "https://geo.mirror.pkgbuild.com/images/latest/$arch"
  curl -fsSL "https://geo.mirror.pkgbuild.com/images/latest/$arch.SHA256" | awk '{print $1"  arch.qcow2"}' | sha256sum -c
  read -r url sum < <(curl -fsSL https://fedoraproject.org/releases.json | python3 -I -c '
import json,sys
r=[x for x in json.load(sys.stdin) if x.get("variant")=="Cloud" and x.get("arch")=="x86_64" and "Generic" in x["link"] and x["link"].endswith(".qcow2") and "Beta" not in x["version"]]
r.sort(key=lambda x: int(x["version"])); print(r[-1]["link"], r[-1]["sha256"])')
  curl -fSLo fedora.qcow2 "$url"
  echo "$sum  fedora.qcow2" | sha256sum -c
  ;;
start)
  stop_vm; rm -rf "$D"; mkdir -p "$D"
  qemu-img create -q -f qcow2 -b "$V/images/$d.qcow2" -F qcow2 "$D/disk.qcow2" 16G
  printf 'instance-id: pcsa-%s\nlocal-hostname: %s-laptop\n' "$d" "$d" > "$D/meta-data"
  cat > "$D/user-data" <<EOF
#cloud-config
users:
  - name: alex
    gecos: Alex Martin
    groups: [$GROUPS_]
    shell: /bin/bash
    lock_passwd: false
    plain_text_passwd: sunflower
    sudo: "ALL=(ALL) ALL"
    ssh_authorized_keys:
      - $(cat "$V/id_test.pub")
ssh_pwauth: false
EOF
  xorriso -as mkisofs -quiet -output "$D/seed.iso" -volid cidata -joliet -rock "$D/user-data" "$D/meta-data" 2>/dev/null
  boot "$D/disk.qcow2"
  wait_ssh
  echo "$d ready (ssh port $PORT, $FW, cpu $CPU)"
  ;;
provision)
  # Static binary (see docs/TESTING.md) and optional pre-downloaded AI model.
  BIN="${PCSA_BINARY:-$ROOT/target/x86_64-unknown-linux-musl/release/pc-setup-assistant}"
  scp "${SSH_OPTS[@]}" -P "$PORT" "$HERE/provision.sh" "$HERE/pcsa-wifi-sim.sh" "$HERE/49-pcsa-test.rules" "$BIN" alex@127.0.0.1:
  "${SSH[@]}" "echo sunflower | sudo -S -p '' bash ./provision.sh $d"
  if [ -n "${PCSA_MODELS_DIR:-}" ] && [ "$d" != debian ]; then
    "${SSH[@]}" 'mkdir -p ~/.local/share/pc-setup-assistant/models'
    scp "${SSH_OPTS[@]}" -P "$PORT" "$PCSA_MODELS_DIR"/qwen2.5-0.5b-instruct-q4_k_m.gguf "$PCSA_MODELS_DIR"/qwen2.5-tokenizer.json \
      alex@127.0.0.1:.local/share/pc-setup-assistant/models/
  fi
  ;;
windows-disk)
  stop_vm
  rm -f "$D/windows.qcow2" "$D/windows-clean.qcow2"
  qemu-img create -q -f qcow2 "$D/windows.qcow2" "${1:-40G}"
  # Start from the clean state: what earlier test runs left must not become part of it.
  fresh_disk
  boot "$D/disk.qcow2"; wait_ssh
  scp "${SSH_OPTS[@]}" -P "$PORT" "$HERE/make-fake-windows.sh" alex@127.0.0.1:
  "${SSH[@]}" "echo sunflower | sudo -S -p '' bash ./make-fake-windows.sh $d; rm -f make-fake-windows.sh"
  echo "$d: fake Windows disk added (run snapshot to keep it as the clean state)"
  ;;
usb-disk)
  stop_vm
  rm -f "$D/usb.qcow2" "$D/usb-clean.qcow2"
  qemu-img create -q -f qcow2 "$D/usb.qcow2" "${1:-8G}"
  # Start from the clean state: what earlier test runs left must not become part of it.
  fresh_disk
  boot "$D/disk.qcow2"; wait_ssh
  scp "${SSH_OPTS[@]}" -P "$PORT" "$HERE/make-usb-disk.sh" alex@127.0.0.1:
  "${SSH[@]}" "echo sunflower | sudo -S -p '' bash ./make-usb-disk.sh; rm -f make-usb-disk.sh"
  echo "$d: USB disk added (run snapshot to keep it as the clean state)"
  ;;
snapshot)
  "${SSH[@]}" 'sudo -k; sync' || true
  stop_vm
  for x in windows usb; do
    [ -f "$D/$x.qcow2" ] || continue
    if [ -f "$D/$x-clean.qcow2" ]; then
      qemu-img commit -q "$D/$x.qcow2" && rm -f "$D/$x.qcow2"
    else
      mv "$D/$x.qcow2" "$D/$x-clean.qcow2"
    fi
    qemu-img create -q -f qcow2 -b "$D/$x-clean.qcow2" -F qcow2 "$D/$x.qcow2"
  done
  if [ -f "$D/clean.qcow2" ]; then
    # Already snapshotted once: fold the changes into the clean image.
    qemu-img commit -q "$D/disk.qcow2" && rm -f "$D/disk.qcow2"
  else
    mv "$D/disk.qcow2" "$D/clean.qcow2"
  fi
  [ -f "$D/vars.fd" ] && cp "$D/vars.fd" "$D/clean-vars.fd"
  qemu-img create -q -f qcow2 -b "$D/clean.qcow2" -F qcow2 "$D/disk.qcow2"
  boot "$D/disk.qcow2"; wait_ssh; echo "$d snapshot taken"
  ;;
reset)
  stop_vm
  fresh_disk
  for x in windows usb; do
    [ -f "$D/$x-clean.qcow2" ] && qemu-img create -q -f qcow2 -b "$D/$x-clean.qcow2" -F qcow2 "$D/$x.qcow2"
  done
  boot "$D/disk.qcow2"; wait_ssh
  # Wait for the simulated Wi-Fi to be up.
  for _ in $(seq 1 30); do "${SSH[@]}" 'systemctl is-active -q pcsa-wifi-sim' && break; sleep 2; done
  echo "$d reset"
  ;;
push)
  # Replace the installed assistant (after a reset, since resets restore the snapshot's copy).
  BIN="${1:?usage: vm.sh push <distro> <binary>}"
  scp "${SSH_OPTS[@]}" -P "$PORT" "$BIN" alex@127.0.0.1:pc-setup-assistant.new
  "${SSH[@]}" "echo sunflower | sudo -S -p '' install -m 755 pc-setup-assistant.new /usr/local/bin/pc-setup-assistant && rm pc-setup-assistant.new && sudo -k"
  echo "$d: installed $(basename "$BIN")"
  ;;
ssh) exec "${SSH[@]}" "$@" ;;
stop) stop_vm; echo "$d stopped" ;;
*) sed -n '2,18p' "$0" ;;
esac
