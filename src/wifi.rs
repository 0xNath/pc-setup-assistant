//! Wi-Fi discovery through NetworkManager (`nmcli`). Read-only here; connecting
//! goes through [`crate::actions`].

use crate::system::run_capture;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Network {
    pub ssid: String,
    /// 0-100, as reported by NetworkManager.
    pub signal: u8,
    pub security: String,
    pub in_use: bool,
}

impl Network {
    pub fn is_open(&self) -> bool {
        self.security.is_empty() || self.security == "--"
    }

    /// Signal strength is the best proxy we have for distance to the access point.
    pub fn proximity(&self) -> &'static str {
        match self.signal {
            75..=100 => "very close",
            50..=74 => "nearby",
            25..=49 => "a bit far",
            _ => "far away",
        }
    }

    pub fn bars(&self) -> &'static str {
        match self.signal {
            75..=100 => "▂▄▆█",
            50..=74 => "▂▄▆_",
            25..=49 => "▂▄__",
            _ => "▂___",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Connectivity {
    Full,
    Limited,
    None,
    Unknown,
}

pub fn connectivity() -> Connectivity {
    // Read the current state; "connectivity check" would force a re-check, which
    // needs extra authorization outside a local desktop session.
    match run_capture("nmcli", &["-t", "networking", "connectivity"]).as_deref().map(str::trim) {
        Some("full") => Connectivity::Full,
        Some("limited") | Some("portal") => Connectivity::Limited,
        Some("none") => Connectivity::None,
        _ => Connectivity::Unknown,
    }
}

/// Waits a little for NetworkManager to settle after connecting.
/// After joining a network: waits for NetworkManager to report full
/// connectivity. If it settles on "limited" (its check server can be blocked
/// or unreachable while the internet works), confirm with a direct probe.
pub fn wait_for_internet(seconds: u64) -> bool {
    for _ in 0..seconds {
        if connectivity() == Connectivity::Full {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    match connectivity() {
        Connectivity::Full => true,
        Connectivity::Limited | Connectivity::Unknown => internet_reachable(),
        Connectivity::None => false,
    }
}

/// Opens (and closes) a TCP connection to well-known public servers on port
/// 443. No data is sent. Used only to double-check NetworkManager's verdict.
pub fn internet_reachable() -> bool {
    use std::net::{SocketAddr, TcpStream};
    const PROBES: [&str; 2] = ["1.1.1.1:443", "9.9.9.9:443"];
    PROBES
        .iter()
        .filter_map(|a| a.parse::<SocketAddr>().ok())
        .any(|addr| TcpStream::connect_timeout(&addr, std::time::Duration::from_secs(3)).is_ok())
}

/// Is there Wi-Fi hardware at all, according to the kernel?
pub fn hardware_present() -> bool {
    std::fs::read_dir("/sys/class/net")
        .map(|it| it.flatten().any(|e| e.path().join("wireless").exists() || e.path().join("phy80211").exists()))
        .unwrap_or(false)
}

/// Can NetworkManager drive a Wi-Fi device? (Fails when its Wi-Fi plugin is missing.)
pub fn networkmanager_has_wifi() -> bool {
    run_capture("nmcli", &["-t", "-f", "TYPE", "device"]).is_some_and(|s| s.lines().any(|l| l.trim() == "wifi"))
}

pub fn radio_enabled() -> Option<bool> {
    run_capture("nmcli", &["radio", "wifi"]).map(|s| s.trim() == "enabled")
}

/// Scans and returns visible networks, strongest (closest) first, one entry per name.
pub fn scan() -> Vec<Network> {
    run_capture(
        "nmcli",
        &["-t", "-e", "yes", "-f", "IN-USE,SIGNAL,SECURITY,SSID", "device", "wifi", "list", "--rescan", "yes"],
    )
    .map(|out| parse_list(&out))
    .unwrap_or_default()
}

/// Splits one line of `nmcli -t -e yes` output on unescaped ':'.
fn split_terse(line: &str) -> Vec<String> {
    let mut fields = vec![String::new()];
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(n) = chars.next() {
                    fields.last_mut().unwrap().push(n);
                }
            }
            ':' => fields.push(String::new()),
            _ => fields.last_mut().unwrap().push(c),
        }
    }
    fields
}

pub fn parse_list(out: &str) -> Vec<Network> {
    let mut nets: Vec<Network> = Vec::new();
    for line in out.lines() {
        let f = split_terse(line);
        if f.len() < 4 {
            continue;
        }
        let ssid = f[3..].join(":");
        if ssid.is_empty() || ssid.len() > 32 {
            continue; // hidden network, or garbage
        }
        let net = Network {
            in_use: f[0].trim() == "*",
            signal: f[1].trim().parse::<u8>().unwrap_or(0).min(100),
            security: f[2].trim().to_string(),
            ssid,
        };
        // The same network can be seen through several access points: keep the strongest.
        match nets.iter_mut().find(|n| n.ssid == net.ssid) {
            Some(existing) => {
                existing.in_use |= net.in_use;
                if net.signal > existing.signal {
                    existing.signal = net.signal;
                    existing.security = net.security;
                }
            }
            None => nets.push(net),
        }
    }
    nets.sort_by(|a, b| b.signal.cmp(&a.signal).then_with(|| a.ssid.cmp(&b.ssid)));
    nets
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_escaped_and_dedupes() {
        let out = "\
 :54:WPA2:Box-1234
*:81:WPA2 WPA3:Home\\:5G
 :40:WPA2:Box-1234
 :20::Free Cafe
 :90:WPA2:
";
        let n = parse_list(out);
        assert_eq!(n.len(), 3);
        assert_eq!(n[0].ssid, "Home:5G");
        assert!(n[0].in_use);
        assert_eq!(n[0].proximity(), "very close");
        assert_eq!(n[1].ssid, "Box-1234");
        assert_eq!(n[1].signal, 54);
        assert!(n[2].is_open());
    }
}
