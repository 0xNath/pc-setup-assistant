#!/usr/bin/env bash
# Runs as root inside a test VM (see vm.sh provision). Installs NetworkManager
# and a simulated Wi-Fi neighbourhood that comes back at every boot.
set -euo pipefail
distro=$1   # debian | arch | fedora
mkdir -p /etc/NetworkManager/conf.d
if [ "$distro" = fedora ]; then
  # NetworkManager already manages the wired link: the machine looks online.
  unmanaged="interface-name:wlan0;interface-name:wlan1;interface-name:wlan2"
else
  # The wired link stays with systemd-networkd, invisible to NetworkManager:
  # the assistant sees an offline machine whose only way out is Wi-Fi
  # (while the VM still reaches the internet for package downloads).
  unmanaged="interface-name:wlan0;interface-name:wlan1;interface-name:wlan2;interface-name:eth0;interface-name:enp0s2"
fi
printf '[keyfile]\nunmanaged-devices=%s\n' "$unmanaged" > /etc/NetworkManager/conf.d/90-pcsa-test.conf

case $distro in
  debian)
    export DEBIAN_FRONTEND=noninteractive
    apt-get -qq update
    apt-get -qq install -y network-manager hostapd dnsmasq-base iw kmod polkitd >/dev/null
    systemctl disable --now hostapd >/dev/null 2>&1 || true ;;
  arch)
    pacman -Syu --noconfirm --needed networkmanager hostapd dnsmasq iw polkit >/dev/null
    systemctl enable NetworkManager ;;
  fedora)
    # Cloud images lack what desktops have: Wi-Fi plugin, wpa_supplicant, polkit.
    dnf -q install -y "kernel-modules-internal-$(uname -r)" hostapd dnsmasq iw wpa_supplicant NetworkManager-wifi polkit >/dev/null ;;
esac

# The test user manages Wi-Fi like a local desktop user would (polkit default on laptops).
install -D -m 644 /home/alex/49-pcsa-test.rules /etc/polkit-1/rules.d/49-pcsa-test.rules
install -m 755 /home/alex/pcsa-wifi-sim.sh /usr/local/sbin/pcsa-wifi-sim
cat > /etc/systemd/system/pcsa-wifi-sim.service <<'EOF'
[Unit]
Description=Simulated Wi-Fi access points for pc-setup-assistant tests
After=NetworkManager.service
Wants=NetworkManager.service

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/usr/local/sbin/pcsa-wifi-sim

[Install]
WantedBy=multi-user.target
EOF
install -m 755 /home/alex/pc-setup-assistant /usr/local/bin/pc-setup-assistant
systemctl daemon-reload
systemctl enable pcsa-wifi-sim.service
echo "provisioned $distro — reboot (vm.sh snapshot does) to start everything cleanly"
