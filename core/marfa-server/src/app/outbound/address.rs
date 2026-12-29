//! Which addresses are on the public internet and not this machine's own.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Once;

use ipnet::{IpNet, Ipv4Net, Ipv6Net};
use nix::ifaddrs::{InterfaceAddress, getifaddrs};
use nix::net::if_::InterfaceFlags;
use url::{Host, Url};

use crate::app::faults::Faults;

const NOT_PUBLIC_V4: [(Ipv4Addr, u8); 16] = [
    (Ipv4Addr::new(0, 0, 0, 0), 8),
    (Ipv4Addr::new(10, 0, 0, 0), 8),
    (Ipv4Addr::new(100, 64, 0, 0), 10),
    (Ipv4Addr::new(127, 0, 0, 0), 8),
    (Ipv4Addr::new(169, 254, 0, 0), 16),
    (Ipv4Addr::new(172, 16, 0, 0), 12),
    (Ipv4Addr::new(192, 0, 0, 0), 24),
    (Ipv4Addr::new(192, 0, 2, 0), 24),
    (Ipv4Addr::new(192, 88, 99, 0), 24),
    (Ipv4Addr::new(192, 168, 0, 0), 16),
    (Ipv4Addr::new(198, 18, 0, 0), 15),
    (Ipv4Addr::new(198, 51, 100, 0), 24),
    (Ipv4Addr::new(203, 0, 113, 0), 24),
    (Ipv4Addr::new(224, 0, 0, 0), 4),
    (Ipv4Addr::new(240, 0, 0, 0), 4),
    (Ipv4Addr::new(255, 255, 255, 255), 32),
];

fn within_v4(ip: Ipv4Addr, (network, prefix): (Ipv4Addr, u8)) -> bool {
    Ipv4Net::new(network, prefix).is_ok_and(|net| net.contains(&ip))
}

fn within_v6(ip: Ipv6Addr, network: Ipv6Addr, prefix: u8) -> bool {
    Ipv6Net::new(network, prefix).is_ok_and(|net| net.contains(&ip))
}

// An IPv4 address in one of its IPv6 forms is the IPv4 address it stands for.
fn carried(ip: IpAddr) -> IpAddr {
    let IpAddr::V6(v6) = ip else {
        return ip;
    };
    if v6.is_unspecified() || v6.is_loopback() {
        return ip;
    }
    if let Some(v4) = v6.to_ipv4() {
        return IpAddr::V4(v4);
    }
    if within_v6(v6, Ipv6Addr::new(0x64, 0xff9b, 0, 0, 0, 0, 0, 0), 96) {
        let [.., a, b, c, d] = v6.octets();
        return IpAddr::V4(Ipv4Addr::new(a, b, c, d));
    }
    ip
}

pub fn in_public_range(ip: IpAddr) -> bool {
    match carried(ip) {
        IpAddr::V4(v4) => !NOT_PUBLIC_V4.iter().any(|block| within_v4(v4, *block)),
        IpAddr::V6(v6) => public_v6(v6),
    }
}

fn public_v6(ip: Ipv6Addr) -> bool {
    let in_prefix = |a, b, c, prefix| within_v6(ip, Ipv6Addr::new(a, b, c, 0, 0, 0, 0, 0), prefix);
    // IANA IPv6 Special-Purpose Address Registry, 2025-10-09.
    if in_prefix(0x2001, 0, 0, 23) {
        return matches!(ip.segments(), [0x2001, 1, 0, 0, 0, 0, 0, 1..=3])
            || in_prefix(0x2001, 3, 0, 32)
            || in_prefix(0x2001, 4, 0x112, 48)
            || in_prefix(0x2001, 0x20, 0, 28)
            || in_prefix(0x2001, 0x30, 0, 28);
    }
    in_prefix(0x2000, 0, 0, 3)
        && !in_prefix(0x2001, 0xdb8, 0, 32)
        && !in_prefix(0x2002, 0, 0, 16)
        && !in_prefix(0x3fff, 0, 0, 20)
}

const WIDEST_OWN_PREFIX: u8 = 48;

// IPv4 neighbors stay public: on a rented server they are other people's hosts.
fn is_own(ip: IpAddr, held: &[IpNet]) -> bool {
    let ip = carried(ip);
    held.iter().any(|held| {
        carried(held.addr()) == ip
            || match (held, ip) {
                (IpNet::V6(held), IpAddr::V6(ip)) => {
                    within_v6(ip, held.addr(), held.prefix_len().max(WIDEST_OWN_PREFIX))
                }
                _ => false,
            }
    })
}

fn held_by(entry: &InterfaceAddress) -> Option<IpNet> {
    if !entry.flags.contains(InterfaceFlags::IFF_UP) {
        return None;
    }
    let address = entry.address.as_ref()?;
    if let Some(v4) = address.as_sockaddr_in() {
        return Some(IpNet::from(IpAddr::V4(v4.ip())));
    }
    let v6 = address.as_sockaddr_in6()?.ip();
    let prefix = entry
        .netmask
        .as_ref()
        .and_then(|mask| mask.as_sockaddr_in6())
        .map_or(Ipv6Addr::BITS, |mask| mask.ip().to_bits().leading_ones());
    IpNet::new(IpAddr::V6(v6), u8::try_from(prefix).ok()?).ok()
}

fn or_none(read: io::Result<Vec<IpNet>>) -> Vec<IpNet> {
    static TOLD: Once = Once::new();
    read.unwrap_or_else(|error| {
        TOLD.call_once(|| {
            tracing::warn!(error = %error, "This machine's network interfaces could not be read, so an address is judged by its range alone");
        });
        Vec::new()
    })
}

pub struct Machine {
    scripted: Option<Vec<IpNet>>,
}

impl Machine {
    pub fn of(faults: &Faults) -> Machine {
        Machine {
            scripted: faults.interfaces(),
        }
    }

    // Read at each judgment, never kept: a network changes its prefix while the server runs.
    fn held(&self) -> Vec<IpNet> {
        self.scripted.clone().unwrap_or_else(|| {
            or_none(
                getifaddrs()
                    .map(|entries| entries.filter_map(|entry| held_by(&entry)).collect())
                    .map_err(io::Error::from),
            )
        })
    }

    pub fn all_public(&self, ips: &[IpAddr]) -> bool {
        if !ips.iter().all(|ip| in_public_range(*ip)) {
            return false;
        }
        let held = self.held();
        !ips.iter().any(|ip| is_own(*ip, &held))
    }

    pub fn is_public(&self, ip: IpAddr) -> bool {
        self.all_public(&[ip])
    }

    /// Whether `url`'s host is a literal address that is not public; a name is judged at lookup.
    pub fn names_private_literal(&self, url: &str) -> bool {
        match Url::parse(url).ok().as_ref().and_then(Url::host) {
            Some(Host::Ipv4(ip)) => !self.is_public(IpAddr::V4(ip)),
            Some(Host::Ipv6(ip)) => !self.is_public(IpAddr::V6(ip)),
            Some(Host::Domain(_)) | None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_special_ipv4_range_is_refused_at_both_of_its_ends() {
        for (first, last) in [
            ("0.0.0.0", "0.255.255.255"),
            ("10.0.0.0", "10.255.255.255"),
            ("100.64.0.0", "100.127.255.255"),
            ("127.0.0.0", "127.255.255.255"),
            ("169.254.0.0", "169.254.255.255"),
            ("172.16.0.0", "172.31.255.255"),
            ("192.0.0.0", "192.0.0.255"),
            ("192.0.2.0", "192.0.2.255"),
            ("192.88.99.0", "192.88.99.255"),
            ("192.168.0.0", "192.168.255.255"),
            ("198.18.0.0", "198.19.255.255"),
            ("198.51.100.0", "198.51.100.255"),
            ("203.0.113.0", "203.0.113.255"),
            ("224.0.0.0", "239.255.255.255"),
            ("240.0.0.0", "255.255.255.255"),
        ] {
            for text in [first, last] {
                let address: IpAddr = text.parse().expect("an address");
                assert!(!in_public_range(address), "{text}");
            }
        }
        for text in [
            "1.1.1.1",
            "8.8.8.8",
            "9.255.255.255",
            "11.0.0.0",
            "100.63.255.255",
            "100.128.0.0",
            "126.255.255.255",
            "128.0.0.0",
            "169.253.255.255",
            "169.255.0.0",
            "172.15.255.255",
            "172.32.0.0",
            "192.0.1.0",
            "192.167.255.255",
            "192.169.0.0",
            "198.17.255.255",
            "198.20.0.0",
            "223.255.255.255",
        ] {
            let address: IpAddr = text.parse().expect("an address");
            assert!(in_public_range(address), "{text}");
        }
    }

    #[test]
    fn ipv6_translations_and_native_addresses_follow_the_public_rule() {
        for text in [
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "::ffff:169.254.169.254",
            "::127.0.0.1",
            "::10.0.0.1",
            "64:ff9b::7f00:1",
            "100::1",
            "2001::1",
            "2001:0:4136:e378::1",
            "2001:1ff:ffff::1",
            "2001:db8::1",
            "2002:7f00:1::1",
            "3fff::1",
            "3fff:fff:ffff::1",
            "fc00::1",
            "fd00::1",
            "fe80::1",
            "fec0::1",
            "ff02::1",
        ] {
            let address: IpAddr = text.parse().expect("an address");
            assert!(!in_public_range(address), "{text}");
        }
        for text in [
            "::8.8.8.8",
            "::ffff:8.8.8.8",
            "2001:200::1",
            "2001:4860:4860::8888",
            "2606:4700:4700::1111",
            "2a00:1450:4009::1",
            "3ffe::1",
        ] {
            let address: IpAddr = text.parse().expect("an address");
            assert!(in_public_range(address), "{text}");
        }
    }

    proptest::proptest! {
        #[test]
        fn public_native_ipv6_is_global_unicast(segments in proptest::prelude::any::<[u16; 8]>()) {
            let address = Ipv6Addr::from(segments);
            let nat64 = within_v6(address, Ipv6Addr::new(0x64, 0xff9b, 0, 0, 0, 0, 0, 0), 96);
            if in_public_range(IpAddr::V6(address)) && address.to_ipv4().is_none() && !nat64 {
                proptest::prop_assert_eq!(segments[0] & 0xe000, 0x2000);
                proptest::prop_assert!(!address.is_loopback() && !address.is_multicast());
            }
        }

        #[test]
        fn ipv4_translations_share_the_public_rule(octets in proptest::prelude::any::<[u8; 4]>()) {
            let v4 = Ipv4Addr::from(octets);
            let expected = in_public_range(IpAddr::V4(v4));
            proptest::prop_assert_eq!(in_public_range(IpAddr::V6(v4.to_ipv6_mapped())), expected);
            proptest::prop_assert_eq!(in_public_range(IpAddr::V6(v4.to_ipv6_compatible())), expected);
            let [a, b, c, d] = octets;
            let nat64 = Ipv6Addr::new(0x64, 0xff9b, 0, 0, 0, 0, u16::from_be_bytes([a,b]), u16::from_be_bytes([c,d]));
            proptest::prop_assert_eq!(in_public_range(IpAddr::V6(nat64)), expected);
        }
    }

    fn public(text: &str) -> bool {
        in_public_range(text.parse().expect("an address"))
    }

    #[test]
    fn refuses_every_class_that_is_not_public() {
        for address in [
            "127.0.0.1",
            "127.255.255.254",
            "10.1.2.3",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "100.127.255.255",
            "0.0.0.0",
            "224.0.0.1",
            "239.255.255.250",
            "255.255.255.255",
            "192.0.2.1",
            "::1",
            "::",
            "fe80::1",
            "fc00::1",
            "fd12:3456::1",
            "ff02::1",
            "64:ff9b::7f00:1",
            "2001:db8::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "::ffff:169.254.169.254",
            "2002:7f00:1::1",
            "2002:a00:1::1",
            "2002:808:808::1",
            "2001::1",
            "2001:2::1",
            "2001:10::1",
            "3fff::1",
            "3fff:fff::1",
            "64:ff9b:1::808:808",
            "100:0:0:1::1",
            "5f00::1",
        ] {
            assert!(!public(address), "{address}");
        }
    }

    #[test]
    fn takes_public_addresses_of_both_families() {
        for address in [
            "93.184.216.34",
            "8.8.8.8",
            "172.32.0.1",
            "100.128.0.1",
            "2606:4700:4700::1111",
            "2a00:1450:4009:80b::200e",
            "::ffff:93.184.216.34",
            "::93.184.216.34",
            "64:ff9b::808:808",
            "2001:1::1",
            "2001:1::2",
            "2001:1::3",
            "2001:3::1",
            "2001:4:112::1",
            "2001:20::1",
            "2001:30::1",
            "3fff:1000::1",
        ] {
            assert!(public(address), "{address}");
        }
    }

    fn nets(texts: &[&str]) -> Vec<IpNet> {
        texts
            .iter()
            .map(|text| text.parse().expect("an address and its prefix"))
            .collect()
    }

    fn own(ip: &str, held: &[&str]) -> bool {
        is_own(ip.parse().expect("an address"), &nets(held))
    }

    #[test]
    fn an_address_the_machine_holds_is_its_own_in_every_form() {
        let held = ["93.184.216.34/24", "2a00:1450:4009:80b::5/64"];
        for ip in [
            "93.184.216.34",
            "::ffff:93.184.216.34",
            "::93.184.216.34",
            "64:ff9b::5db8:d822",
            "2a00:1450:4009:80b::5",
        ] {
            assert!(own(ip, &held), "{ip}");
            assert!(!own(ip, &[]), "{ip} is nobody's own");
        }
    }

    #[test]
    fn an_ipv6_neighbor_is_own_and_an_ipv4_neighbor_is_not() {
        let held = ["93.184.216.34/24", "2a00:1450:4009:80b::5/64"];
        assert!(own("2a00:1450:4009:80b::1", &held));
        assert!(own("2a00:1450:4009:80b:ffff:ffff:ffff:ffff", &held));
        assert!(!own("2a00:1450:4009:80c::1", &held));
        assert!(!own("93.184.216.35", &held));
        assert!(!own("::ffff:93.184.216.35", &held));
    }

    #[test]
    fn a_prefix_shorter_than_48_bits_counts_as_48() {
        for held in ["2a00:1450:4009:80b::5/0", "2a00:1450:4009:80b::5/32"] {
            assert!(own("2a00:1450:4009:1::1", &[held]), "{held}");
            assert!(!own("2a00:1450:400a::1", &[held]), "{held}");
            assert!(!own("2606:4700:4700::1111", &[held]), "{held}");
            assert!(!own("8.8.8.8", &[held]), "{held}");
        }
        assert!(own("2a00:1450:4009:1::1", &["2a00:1450:4009::5/48"]));
        assert!(!own("2a00:1450:4009:100::1", &["2a00:1450:4009::5/56"]));
    }

    #[test]
    fn a_whole_length_prefix_holds_its_own_address_alone() {
        let held = ["2a00:1450:4009:80b::5/128"];
        assert!(own("2a00:1450:4009:80b::5", &held));
        assert!(!own("2a00:1450:4009:80b::6", &held));
    }

    #[test]
    fn an_interface_in_a_translation_range_owns_no_other_ipv4_address() {
        for held in [
            "64:ff9b::1/96",
            "::ffff:10.0.0.1/96",
            "fe80::1/64",
            "::1/128",
        ] {
            assert!(!own("8.8.8.8", &[held]), "{held}");
            assert!(!own("64:ff9b::808:808", &[held]), "{held}");
            assert!(!own("2606:4700:4700::1111", &[held]), "{held}");
        }
    }

    proptest::proptest! {
        #[test]
        fn an_ipv6_address_is_own_only_when_it_shares_the_counted_prefix(
            interface in proptest::prelude::any::<u128>(),
            asked in proptest::prelude::any::<u128>(),
            shared in 0u32..=128,
            prefix in 0u8..=128,
        ) {
            // The first `shared` bits are the interface's, so near and far neighbors both come up.
            let kept = u128::MAX.checked_shl(128 - shared).unwrap_or(0);
            let global = |bits: u128| (bits & (u128::MAX >> 3)) | (1 << 125);
            let interface = global(interface);
            let asked = global((interface & kept) | (asked & !kept));
            let held = IpNet::new(IpAddr::V6(interface.into()), prefix).unwrap();
            let same = (interface ^ asked).leading_zeros() >= u32::from(prefix.max(48));
            proptest::prop_assert_eq!(is_own(IpAddr::V6(asked.into()), &[held]), same);
        }

        #[test]
        fn an_ipv4_address_is_own_only_when_it_is_held(
            interface in proptest::prelude::any::<u32>(),
            asked in proptest::prelude::any::<u32>(),
            prefix in 0u8..=32,
        ) {
            let held = [IpNet::new(IpAddr::V4(interface.into()), prefix).unwrap()];
            let asked = Ipv4Addr::from(asked);
            let same = interface == u32::from(asked);
            proptest::prop_assert_eq!(is_own(IpAddr::V4(asked), &held), same);
            proptest::prop_assert_eq!(is_own(IpAddr::V6(asked.to_ipv6_mapped()), &held), same);
            proptest::prop_assert!(is_own(IpAddr::V4(interface.into()), &held));
        }
    }

    #[test]
    fn the_interfaces_of_this_machine_are_read_with_their_prefixes() {
        let held = Machine { scripted: None }.held();
        assert!(
            held.iter().any(|net| net.addr() == Ipv4Addr::LOCALHOST),
            "{held:?}"
        );
        // A link-local address with a whole-length prefix would mean its mask was not read.
        for net in &held {
            if let IpNet::V6(net) = net
                && net.addr().is_unicast_link_local()
            {
                assert!(net.prefix_len() < 128, "{net}");
            }
        }
    }

    #[test]
    fn interfaces_that_cannot_be_read_are_told_once_and_leave_the_ranges_to_decide() {
        let (reader, writer) = io::pipe().unwrap();
        let told = tracing_subscriber::fmt()
            .with_writer(std::sync::Mutex::new(writer))
            .finish();
        tracing::subscriber::with_default(told, || {
            for _ in 0..3 {
                assert!(or_none(Err(io::Error::other("no interfaces"))).is_empty());
            }
        });
        let said = io::read_to_string(reader).unwrap();
        assert_eq!(said.matches("no interfaces").count(), 1, "{said}");
        let machine = Machine {
            scripted: Some(Vec::new()),
        };
        assert!(machine.is_public("93.184.216.34".parse().unwrap()));
        assert!(!machine.is_public("10.0.0.1".parse().unwrap()));
    }
}
