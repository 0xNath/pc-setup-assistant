#!/usr/bin/env bash
# Runs as root inside a test VM: turns the second disk (/dev/vdb) into a
# realistic Windows disk (GPT: EFI, MSR, NTFS "Windows") with a user profile,
# so the Windows-migration features can be tested without Windows.
# The NTFS tools are removed afterwards: the assistant must install them itself.
set -euo pipefail
DISK=/dev/vdb
distro=$1
case $distro in
  debian) export DEBIAN_FRONTEND=noninteractive; apt-get -qq install -y ntfs-3g dosfstools >/dev/null ;;
  arch)   pacman -S --noconfirm --needed ntfs-3g dosfstools >/dev/null ;;
  fedora) dnf -q install -y ntfs-3g ntfsprogs dosfstools >/dev/null ;;
esac

# Windows' usual layout: EFI system partition, Microsoft reserved, then C:.
sfdisk --quiet "$DISK" <<'EOF'
label: gpt
size=260MiB, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B, name="EFI system partition"
size=16MiB, type=E3C9E316-0B5C-4DB8-817D-F92DF00215AE, name="Microsoft reserved partition"
type=EBD0A0A2-B9E5-4433-87C0-68B6B72699C7, name="Basic data partition"
EOF
partx -u "$DISK"; sleep 1
mkfs.vfat -F 32 -n SYSTEM "${DISK}1" >/dev/null
mkntfs -Q -L Windows "${DISK}3" >/dev/null

M=/mnt/fakewin; mkdir -p "$M"
mount -t ntfs-3g "${DISK}3" "$M"
mkdir -p "$M/Windows/System32" "$M/Program Files/Common Files" "$M/ProgramData"
head -c 200M /dev/urandom > "$M/Windows/System32/ntoskrnl.exe"
U="$M/Users/Odette"
mkdir -p "$U/Documents/Lettres" "$U/Pictures/Vacances 2019" "$U/Pictures/Noël" "$U/Music" "$U/Videos" \
         "$U/Desktop" "$U/Downloads" "$U/AppData/Local/Temp" "$M/Users/Public/Documents"
for i in $(seq 1 30); do head -c 40K /dev/urandom > "$U/Documents/Lettres/lettre-$i.docx"; done
for i in $(seq 1 120); do head -c 3M /dev/urandom > "$U/Pictures/Vacances 2019/IMG_$((1000 + i)).jpg"; done
for i in $(seq 1 40); do head -c 3M /dev/urandom > "$U/Pictures/Noël/photo-$i.jpg"; done
for i in $(seq 1 25); do head -c 6M /dev/urandom > "$U/Music/chanson-$i.mp3"; done
head -c 1500M /dev/urandom > "$U/Videos/Mariage de Julie.mp4"
head -c 2M /dev/urandom > "$U/Desktop/Recettes.pdf"
# Old, big, forgettable things: what a cleanup should find.
head -c 900M /dev/urandom > "$U/Downloads/OfficeSetup_2016.exe"
head -c 400M /dev/urandom > "$U/Downloads/old-backup.zip"
touch -d "2017-03-01" "$U/Downloads/OfficeSetup_2016.exe" "$U/Downloads/old-backup.zip"
head -c 300M /dev/urandom > "$U/AppData/Local/Temp/cache.tmp"
sync; umount "$M"

case $distro in
  debian) apt-get -qq remove -y ntfs-3g >/dev/null ;;
  arch)   pacman -R --noconfirm ntfs-3g >/dev/null ;;
  fedora) dnf -q remove -y ntfs-3g ntfsprogs >/dev/null ;;
esac
lsblk -o NAME,SIZE,FSTYPE,LABEL,PARTLABEL "$DISK"
echo "fake Windows disk ready"
