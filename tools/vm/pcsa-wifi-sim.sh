#!/usr/bin/env bash
# Three simulated access points (mac80211_hwsim + hostapd + DHCP), and one
# client radio (wlan3) for NetworkManager — the assistant's "nearby networks".
#   Maison-Martin  WPA2, password "bonjour123"
#   Cafe du Coin   open
#   Livebox-7F3A   WPA2 (a neighbour's)
set -euo pipefail
modprobe mac80211_hwsim radios=4
for _ in $(seq 1 20); do [ -e /sys/class/net/wlan2 ] && break; sleep 0.5; done
ap() { # iface ssid channel [passphrase]
  {
    echo "interface=$1"; echo "driver=nl80211"; echo "ssid=$2"; echo "hw_mode=g"; echo "channel=$3"
    if [ -n "${4:-}" ]; then
      echo "wpa=2"; echo "wpa_passphrase=$4"; echo "wpa_key_mgmt=WPA-PSK"; echo "rsn_pairwise=CCMP"
    fi
  } > "/run/pcsa-$1.conf"
  hostapd -B "/run/pcsa-$1.conf" >/dev/null
}
n=1
for i in wlan0 wlan1 wlan2; do
  ip addr add "10.$((n * 10)).0.1/24" dev "$i" 2>/dev/null || true
  ip link set "$i" up
  n=$((n + 1))
done
ap wlan0 "Maison-Martin" 1 bonjour123
ap wlan1 "Cafe du Coin" 6
ap wlan2 "Livebox-7F3A" 11 neighbours-only
dnsmasq --port=0 --bind-interfaces --interface=wlan0 --interface=wlan1 --interface=wlan2 \
  --dhcp-range=10.10.0.50,10.10.0.150,12h --dhcp-range=10.20.0.50,10.20.0.150,12h \
  --dhcp-range=10.30.0.50,10.30.0.150,12h --pid-file=/run/pcsa-dnsmasq.pid
