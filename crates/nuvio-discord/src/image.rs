//! Which picture Discord can show (`toDiscordActivityImage`): it fetches the address itself, so one on the user's
//! own network is of no use. Some addons put the public address of a poster inside one of their own.
use super::MAX_ACTIVITY_IMAGE_LENGTH;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

const IMAGE_KEYS: [&str; 10] = [
    "url", "u", "src", "image", "img", "poster", "target", "uri", "file", "link",
];
const OTHER_KEYS: [&str; 8] = [
    "referer",
    "referrer",
    "origin",
    "redirect",
    "callback",
    "return",
    "return_url",
    "next",
];
const PRIVATE_NAMES: [&str; 8] = [
    ".localhost",
    ".local",
    ".localdomain",
    ".lan",
    ".home",
    ".home.arpa",
    ".internal",
    ".ts.net",
];

/// A public http(s) address of at most 300 characters: the given one, or else the one inside it.
pub fn to_discord_activity_image(input: Option<&str>) -> Option<String> {
    let mut url = http_url(input?)?;
    for _ in 0..2 {
        if is_public(&host(&url)?) {
            return short(url);
        }
        url = embedded(&url)?;
    }
    is_public(&host(&url)?).then_some(url).and_then(short)
}

fn short(url: String) -> Option<String> {
    (url.encode_utf16().count() <= MAX_ACTIVITY_IMAGE_LENGTH).then_some(url)
}

fn http_url(text: &str) -> Option<String> {
    let text = text.trim();
    let lower = text.to_ascii_lowercase();
    let http = lower.starts_with("https://") || lower.starts_with("http://");
    (http && !text.chars().any(|c| c <= ' ' || c == '\u{7f}')).then(|| text.to_owned())
}

/// In lower case, without the port and the brackets of an IPv6 address.
fn host(url: &str) -> Option<String> {
    let (_, rest) = url.split_once("://")?;
    let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    if authority.contains('\\') {
        return None;
    }
    let place = authority.rsplit('@').next()?;
    let host = match place.strip_prefix('[') {
        Some(address) => address.split_once(']')?.0,
        None => place.split(':').next()?,
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

fn is_public(host: &str) -> bool {
    if host.contains(':') {
        let address = host.split('%').next().unwrap_or(host);
        return address
            .parse::<Ipv6Addr>()
            .is_ok_and(|ip| is_public_ip(ip.into()));
    }
    // Names like `localhost` and `nas` are of this network, too.
    if !host.contains('.') || PRIVATE_NAMES.iter().any(|name| host.ends_with(name)) {
        return false;
    }
    let numeric = |part: &str| {
        part.chars().all(|c| c.is_ascii_digit())
            || part
                .strip_prefix("0x")
                .is_some_and(|hex| hex.chars().all(|c| c.is_ascii_hexdigit()))
    };
    // No public name consists of numbers alone. Other ways to write an address are not worth a guess.
    !host.split('.').all(numeric) || host.parse::<Ipv4Addr>().is_ok_and(|ip| is_public_ip(ip.into()))
}

fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !(a == 0
                || ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || ip.is_documentation()
                || (a == 100 && (64..128).contains(&b))
                || (a == 192 && b == 0 && c == 0)
                || (a == 198 && (18..20).contains(&b))
                || a >= 224)
        }
        IpAddr::V6(ip) => {
            let parts = ip.segments();
            if parts[..5] == [0; 5] && matches!(parts[5], 0 | 0xffff) {
                let [a, b] = parts[6].to_be_bytes();
                let [c, d] = parts[7].to_be_bytes();
                return is_public_ip(Ipv4Addr::new(a, b, c, d).into());
            }
            !((parts[0] & 0xfe00) == 0xfc00
                || (parts[0] & 0xff80) == 0xfe80
                || ip.is_multicast()
                || parts[..2] == [0x2001, 0xdb8]
                || parts[..4] == [0x100, 0, 0, 0])
        }
    }
}

/// The address inside another one: in its path, as it is or percent-encoded, or in its query.
fn embedded(url: &str) -> Option<String> {
    let url = url.split('#').next()?;
    let start = url.find("://")? + 3;
    let rest = &url[start + url[start..].find(['/', '?'])?..];
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let lower = path.to_ascii_lowercase();
    let first = |names: [&str; 2]| {
        let places = names
            .iter()
            .filter_map(|name| Some((lower.find(name)?, name.len())));
        places.min()
    };
    if let Some((at, _)) = first(["https://", "http://"]) {
        // Its own query belongs to it.
        return http_url(&rest[at..]);
    }
    if let Some((at, scheme)) = first(["https%3a%2f%2f", "http%3a%2f%2f"]) {
        let after = at + scheme;
        let slash = lower[after..].find('/').map(|place| after + place);
        let inner = lower[after..].find("%2f").map(|place| after + place);
        // Where its own slashes are encoded, the next plain one ends it.
        let end = match (inner, slash) {
            (Some(inner), Some(slash)) if inner < slash => slash,
            _ => path.len(),
        };
        if let Some(found) = decoded(&path[at..end]).and_then(|text| http_url(&text)) {
            return Some(found);
        }
    }
    let pairs: Vec<(String, &str)> = query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(key, value)| (key.trim().to_ascii_lowercase(), value))
        .collect();
    let in_query = |wanted: &dyn Fn(&str) -> bool| {
        let mut values = pairs
            .iter()
            .filter(|(key, _)| wanted(key))
            .map(|(_, value)| value);
        values.find_map(|value| http_url(value).or_else(|| http_url(&decoded(value)?)))
    };
    in_query(&|key| IMAGE_KEYS.contains(&key))
        .or_else(|| in_query(&|key| !IMAGE_KEYS.contains(&key) && !OTHER_KEYS.contains(&key)))
}

fn decoded(text: &str) -> Option<String> {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let mut digit = || char::from(bytes.next()?).to_digit(16);
            out.push((digit()? * 16 + digit()?) as u8);
        } else {
            out.push(byte);
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::to_discord_activity_image;

    fn image(url: &str) -> Option<String> {
        to_discord_activity_image(Some(url))
    }

    #[test]
    fn a_public_address_stays_as_it_is() {
        for url in [
            "https://img.example.com/p.jpg",
            "HTTP://img.example.com:8080/p.jpg?url=https://other.example.com/x.jpg",
            "https://8.8.8.8/p.jpg",
            "https://[2606:4700::1111]/p.jpg",
        ] {
            assert_eq!(image(url).as_deref(), Some(url));
        }
    }

    #[test]
    fn a_private_address_gives_the_public_one_inside_it() {
        let wanted = Some("https://cdn.example.com/a/p.jpg".to_owned());
        for url in [
            "http://192.168.1.5:7000/poster/https://cdn.example.com/a/p.jpg",
            "http://127.0.0.1/poster/https%3A%2F%2Fcdn.example.com%2Fa%2Fp.jpg/400",
            "http://nas.local/img?w=5&url=https%3A%2F%2Fcdn.example.com%2Fa%2Fp.jpg",
            "http://[::1]/img?referer=https://no.example.com/&picture=https://cdn.example.com/a/p.jpg",
            "http://[::ffff:10.0.0.1]/http://10.0.0.2/?u=https://cdn.example.com/a/p.jpg",
        ] {
            assert_eq!(image(url), wanted, "{url}");
        }
        assert_eq!(
            image("http://addon:8000/https://cdn.example.com/p.jpg?w=500").as_deref(),
            Some("https://cdn.example.com/p.jpg?w=500")
        );
    }

    #[test]
    fn a_private_address_alone_gives_nothing() {
        for url in [
            "http://localhost/p.jpg",
            "http://nas/p.jpg",
            "http://box.ts.net/p.jpg",
            "http://10.0.0.1/p.jpg",
            "http://100.64.0.1/p.jpg",
            "http://0x7f.0.0.1/p.jpg",
            "http://[fe80::1%25eth0]/p.jpg",
            "http://user@192.168.1.2/p.jpg",
            "http://192.168.1.2/?url=http%3A%2F%2F10.0.0.1%2Fp.jpg",
            "http://192.168.1.2/?url=%zz",
            "http://192.168.1.2/é%",
        ] {
            assert_eq!(image(url), None, "{url}");
        }
    }
}
