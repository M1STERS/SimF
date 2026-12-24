//! What the window keeps with a part whose chip has a page: its port, and its address when
//! the user types it. And where the page, shown in the window, may go.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;

/// The start of these settings' keys.
const PREFIX: &str = "network.";
/// HTTP's port.
const HTTP: u16 = 80;

/// A chip's page, kept in its part's `settings` (outside the netlist, with no undo step),
/// only what differs from the defaults. Passwords are never here: they are not saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageSettings {
    /// The chip's port (`network.port`).
    pub port: u16,
    /// The chip's address (`network.address`), for a program with no DHCP; else it is
    /// found.
    pub address: Option<Ipv4Addr>,
}

impl Default for PageSettings {
    fn default() -> Self {
        PageSettings {
            port: HTTP,
            address: None,
        }
    }
}

/// A port as written: 1 to 65535.
pub fn port_of(text: &str) -> Option<u16> {
    text.trim().parse().ok().filter(|&p| p != 0)
}

/// An address one computer has, as written.
pub fn address_of(text: &str) -> Option<Ipv4Addr> {
    let address: Ipv4Addr = text.trim().parse().ok()?;
    let last = address.octets()[3];
    let one = !(address.is_loopback()
        || address.is_multicast()
        || address.is_unspecified()
        || address.is_broadcast()
        || last == 0
        || last == 255);
    one.then_some(address)
}

impl PageSettings {
    /// The settings in `map`, and what of them could not be read (each such setting keeps
    /// its default).
    pub fn from_map(map: &BTreeMap<String, String>) -> (Self, Vec<String>) {
        let mut s = PageSettings::default();
        let mut problems = Vec::new();
        for (name, value) in map {
            let expected = match name.strip_prefix(PREFIX) {
                None => continue,
                Some("port") => match port_of(value) {
                    Some(port) => {
                        s.port = port;
                        continue;
                    }
                    None => "a port, 1 to 65535",
                },
                Some("address") => match address_of(value) {
                    Some(address) => {
                        s.address = Some(address);
                        continue;
                    }
                    None => "the chip's address, such as 192.168.4.1",
                },
                Some(_) => {
                    problems.push(format!("`{name}` is not a Network setting (port, address)"));
                    continue;
                }
            };
            problems.push(format!("`{name}` is `{}`: it is {expected}", value.trim()));
        }
        (s, problems)
    }

    /// `map` with these settings in place of its own.
    pub fn written(&self, map: &BTreeMap<String, String>) -> BTreeMap<String, String> {
        let mut map = map.clone();
        map.retain(|name, _| !name.starts_with(PREFIX));
        if self.port != HTTP {
            map.insert(format!("{PREFIX}port"), self.port.to_string());
        }
        if let Some(address) = self.address {
            map.insert(format!("{PREFIX}address"), address.to_string());
        }
        map
    }
}

/// Where an address a page shown in the window asks for is opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Goes {
    /// In the page: it is the page's own.
    Here,
    /// In the system's browser, if the user says so: it is outside.
    Browser,
    /// Nowhere: it is no web address (a file, a program's own scheme).
    Nowhere,
}

/// Where `url` goes, of the page at `port` of this computer. Only the page's own address,
/// written as the web view writes it, is the page's.
pub fn goes(url: &str, port: u16) -> Goes {
    if url.bytes().any(|b| b <= b' ' || b == 0x7f) {
        return Goes::Nowhere;
    }
    let after = |start: &str| {
        let head = url.get(..start.len())?;
        head.eq_ignore_ascii_case(start)
            .then(|| &url[start.len()..])
    };
    if let Some(rest) = after("http://") {
        let host = rest.split(['/', '?', '#', '\\']).next().unwrap_or_default();
        if host == format!("127.0.0.1:{port}") || (port == HTTP && host == "127.0.0.1") {
            return Goes::Here;
        }
        return Goes::Browser;
    }
    match after("https://") {
        Some(_) => Goes::Browser,
        None => Goes::Nowhere,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_goes_to_its_own_address_and_the_rest_is_asked_or_refused() {
        for url in [
            "http://127.0.0.1:50123/",
            "http://127.0.0.1:50123",
            "http://127.0.0.1:50123/state?a=http://b#c",
            "HTTP://127.0.0.1:50123/",
        ] {
            assert_eq!(goes(url, 50123), Goes::Here, "{url}");
        }
        for url in [
            // Another port of this computer, and names made to look like it.
            "http://127.0.0.1:50124/",
            "http://127.0.0.1:501234/",
            "http://127.0.0.1/",
            "http://127.0.0.1:50123.evil.example/",
            "http://127.0.0.1:50123@evil.example/",
            "http://user@127.0.0.1:50123/",
            "http://evil.example/127.0.0.1:50123/",
            "http://evil.example?http://127.0.0.1:50123/",
            "http://evil.example\\127.0.0.1:50123/",
            "https://127.0.0.1:50123/",
            "https://evil.example/",
            "http://192.168.4.1/",
        ] {
            assert_eq!(goes(url, 50123), Goes::Browser, "{url}");
        }
        for url in [
            "",
            "about:blank",
            "file:///C:/Windows/system.ini",
            "javascript:alert(1)",
            "data:text/html,x",
            "blob:http://127.0.0.1:50123/x",
            "ms-settings:",
            "ws://127.0.0.1:50123/",
            "http:/127.0.0.1:50123/",
            " http://127.0.0.1:50123/",
            "https://evil.example/\nx",
            "\u{e9}\u{e9}\u{e9}\u{e9}",
        ] {
            assert_eq!(goes(url, 50123), Goes::Nowhere, "{url:?}");
        }
    }

    fn map(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
        let owned = entries.iter().map(|(k, v)| (k.to_string(), v.to_string()));
        owned.collect()
    }

    #[test]
    fn the_settings_are_read_and_written_and_others_are_left_alone() {
        let kept = map(&[
            ("serial.echo", "true"),
            ("network.port", "8080"),
            ("network.address", "192.168.2.1"),
        ]);
        let (s, problems) = PageSettings::from_map(&kept);
        assert_eq!(
            (s.port, s.address),
            (8080, Some(Ipv4Addr::new(192, 168, 2, 1)))
        );
        assert!(problems.is_empty());
        assert_eq!(s.written(&map(&[("serial.echo", "true")])), kept);
        // The defaults are not written.
        let bare = PageSettings::default().written(&kept);
        assert_eq!(bare, map(&[("serial.echo", "true")]));
        assert_eq!(PageSettings::from_map(&bare).0, PageSettings::default());
    }

    #[test]
    fn what_cannot_be_read_is_told_and_keeps_its_default() {
        for (name, value) in [
            ("network.port", "0"),
            ("network.port", "65536"),
            ("network.port", "http"),
            ("network.address", "192.168.4"),
            ("network.address", "127.0.0.1"),
            ("network.address", "192.168.4.255"),
            ("network.address", "0.0.0.0"),
            ("network.password", "x"),
        ] {
            let (s, problems) = PageSettings::from_map(&map(&[(name, value)]));
            assert_eq!(s, PageSettings::default(), "{name} {value}");
            assert_eq!(problems.len(), 1, "{name} {value}");
            assert!(problems[0].contains(name), "{problems:?}");
        }
    }
}
