//! Discord fetches artwork outside the app. A local poster cache may wrap a
//! public image in its path or query, but its own address must stay private.
use nuvio_net::target_guard::is_local_ip;
use percent_encoding::percent_decode_str;
use url::{Host, Url};

/// Require a public catalog ID even when the supplied artwork is usable.
/// Never put a provider ID, stream URL or private cache address in the fallback.
pub(super) fn activity_poster(raw: Option<&str>, imdb: Option<&str>, parent: &str) -> Option<String> {
    let id = imdb.into_iter().chain([parent]).find(|id| {
        id.strip_prefix("tt").is_some_and(|digits| {
            (7..=12).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit())
        })
    })?;
    let poster = raw.and_then(public_poster);
    Some(
        nuvio_discord::to_discord_activity_image(poster.as_deref())
            .unwrap_or_else(|| format!("https://images.metahub.space/poster/medium/{id}/img")),
    )
}

pub(super) fn public_poster(raw: &str) -> Option<String> {
    let mut candidate = raw.trim().to_owned();
    // Match Nuvio Desktop's limit of two nested image proxies.
    for depth in 0..=2 {
        let (scheme, rest) = candidate.split_once("://")?;
        if !(scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
            || rest.starts_with('/')
            || candidate.contains('\\')
            || candidate.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return None;
        }
        let url = Url::parse(&candidate).ok()?;
        if public_host(url.host()?) {
            let decoded = percent_decode_str(&candidate).decode_utf8_lossy();
            if !url.username().is_empty()
                || url.password().is_some()
                || url.fragment().is_some()
                || nuvio_core::media_source::url_carries_credential(&decoded)
                || nuvio_core::streams::has_likely_expiring_playback_credentials(&decoded)
            {
                return None;
            }
            return Some(candidate);
        }
        if depth == 2 {
            break;
        }
        candidate = embedded_image(&url)?;
    }
    None
}

fn public_host(host: Host<&str>) -> bool {
    match host {
        Host::Domain(name) => {
            const PRIVATE_SUFFIXES: &[&str] = &[
                ".localhost",
                ".local",
                ".localdomain",
                ".lan",
                ".home",
                ".home.arpa",
                ".internal",
                ".ts.net",
            ];
            let name = name.trim_end_matches('.');
            name.contains('.') && !PRIVATE_SUFFIXES.iter().any(|suffix| name.ends_with(suffix))
        }
        Host::Ipv4(ip) => {
            !is_local_ip(ip.into())
                && !ip.is_documentation()
                && !matches!(ip.octets(), [192, 0, 0, _] | [198, 18..=19, ..] | [240..=255, ..])
        }
        Host::Ipv6(ip) => {
            !is_local_ip(ip.into()) && !matches!(ip.segments(), [0x2001, 0xdb8, ..] | [0x100, 0, 0, 0, ..])
        }
    }
}

fn embedded_image(url: &Url) -> Option<String> {
    let path = url.path();
    let lower = path.to_ascii_lowercase();
    if let Some(start) = [lower.find("https://"), lower.find("http://")]
        .into_iter()
        .flatten()
        .min()
    {
        let rest = &url[url::Position::BeforePath..url::Position::AfterQuery];
        return Some(rest[start..].to_owned());
    }
    if let Some((start, scheme_len)) = ["https%3a%2f%2f", "http%3a%2f%2f"]
        .into_iter()
        .filter_map(|scheme| lower.find(scheme).map(|pos| (pos, scheme.len())))
        .min()
    {
        // Some caches encode only the scheme. Keep literal path components
        // unless the entire image path was encoded into one cache segment.
        let tail = &path[start..];
        let segment = tail.split('/').next()?;
        let encoded = if segment[scheme_len..].to_ascii_lowercase().contains("%2f") {
            segment
        } else {
            tail
        };
        return Some(percent_decode_str(encoded).decode_utf8().ok()?.into_owned());
    }
    let mut fallback = None;
    for pair in url.query()?.split('&') {
        let Some((key, raw)) = pair.split_once('=') else {
            continue;
        };
        // Preserve escapes and '+' in a literal URL. Decode only wrapped URLs.
        let lower = raw.to_ascii_lowercase();
        let value = if lower.starts_with("http://") || lower.starts_with("https://") {
            raw.into()
        } else {
            percent_decode_str(raw).decode_utf8_lossy()
        };
        if !Url::parse(&value).is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.has_host()) {
            continue;
        }
        match key.trim().to_ascii_lowercase().as_str() {
            "url" | "u" | "src" | "image" | "img" | "poster" | "target" | "uri" | "file" | "link" => {
                return Some(value.into_owned());
            }
            "referer" | "referrer" | "origin" | "redirect" | "callback" | "return" | "return_url"
            | "next" => continue,
            _ if fallback.is_none() => fallback = Some(value.into_owned()),
            _ => {}
        }
    }
    fallback
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_uses_catalog_art_first_and_only_falls_back_with_a_public_id() {
        let image = "https://img.example/movie.jpg";
        assert_eq!(
            activity_poster(Some(image), None, "tt1160419").as_deref(),
            Some(image)
        );
        assert_eq!(activity_poster(Some(image), None, "provider:123"), None);
        let long = format!("{image}?size={}", "x".repeat(300));
        for raw in [
            None,
            Some("http://localhost/cache"),
            Some("https://img.example/art?token=private"),
            Some(long.as_str()),
        ] {
            let url = activity_poster(raw, Some("tt1160419"), "provider:123").unwrap();
            assert_eq!(url, "https://images.metahub.space/poster/medium/tt1160419/img");
        }
        assert_eq!(
            activity_poster(None, Some("tt1160419?token=private"), "provider:123"),
            None
        );
    }

    #[test]
    fn public_artwork_can_be_wrapped_in_a_local_poster_cache() {
        let image = "https://img.example/poster.jpg?w=500";
        for url in [
            image,
            "http://localhost/poster-cache/poster/https://img.example/poster.jpg?w=500",
            "http://127.0.0.1/poster/https%3A%2F%2Fimg.example%2Fposter.jpg%3Fw%3D500/resize",
            "http://cache.lan/?origin=https://other.example&url=https%3A%2F%2Fimg.example%2Fposter.jpg%3Fw%3D500",
            "http://localhost/poster/http://cache.lan/?poster=https%3A%2F%2Fimg.example%2Fposter.jpg%3Fw%3D500",
        ] {
            assert_eq!(public_poster(url).as_deref(), Some(image), "{url}");
        }
    }

    #[test]
    fn cache_paths_and_queries_preserve_the_complete_image_url() {
        let image = "https://img.example/a+b%20c.jpg";
        for cache in [
            "http://localhost/resize:https%3A%2F%2Fimg.example/a+b%2520c.jpg",
            "http://localhost/?url=&src=https://img.example/a+b%20c.jpg",
            "http://localhost/?art=https%3A%2F%2Fimg.example%2Fa+b%2520c.jpg",
            "http://localhost/?art=https://other.example/&poster=https://img.example/a+b%20c.jpg",
        ] {
            assert_eq!(public_poster(cache).as_deref(), Some(image), "{cache}");
        }
    }

    #[test]
    fn private_or_authenticated_posters_are_omitted() {
        for poster in [
            "file:///home/user/movie.jpg",
            "http://localhost:9000/private",
            "https://media.home.arpa/private",
            "http://192.168.1.1/art",
            "http://[::ffff:127.0.0.1]/art",
            "https://user:pass@img.example/poster.jpg",
            "https://img.example/poster.jpg?api_key=private",
            "https://img.example/poster.jpg?token=private",
            "https://img.example/poster.jpg?%74oken=private",
            "https://img.example/poster.jpg#nuvio-plex=private",
            "http://localhost/?referrer=https://private.example",
            "http://localhost/?url=http://192.168.1.1/art",
            "http://localhost/?url=https%3A%2F%2Fimg.example%2Fart%3Ftoken%3Dprivate",
        ] {
            assert!(public_poster(poster).is_none(), "{poster}");
        }
    }
}
