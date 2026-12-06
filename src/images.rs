//! Pictures for the page: avatars, server icons, banners, and small previews
//! of pictures in messages. The page never talks to Discord's CDN; it asks
//! `/img?u=ADDRESS&s=SIZE` (a square picture) or `/img?u=ADDRESS&w=W&h=H` (a
//! message's picture, scaled to fit W x H) and the backend fetches it itself,
//! from Discord's CDN and media proxy only, never any other host (no open
//! proxy), as WebP where Discord makes it, and keeps the last ones in memory.

use std::{
    collections::{HashMap, VecDeque},
    sync::Mutex,
};

/// The sizes a square picture may be asked for, in pixels.
pub const SIZES: [u32; 6] = [16, 32, 64, 128, 256, 512];
/// The largest side of a message's picture, and the most pixels in all: what
/// Discord's own viewer asks its media proxy for.
pub const MAX_SIDE: u32 = 1920;
const MAX_PIXELS: u32 = 1920 * 1200;
const MIN_SIDE: u32 = 16;
/// The most one picture may weigh: a preview, and a picture opened full size.
pub const LIMIT_SMALL: usize = 2 * 1024 * 1024;
pub const LIMIT_LARGE: usize = 8 * 1024 * 1024;
/// A preview is at most this many pixels; anything bigger is a full view.
const PREVIEW_PIXELS: u32 = 640 * 640;
/// The query keys a signed attachment address needs, all hex.
const SIGNED: [&str; 3] = ["ex", "is", "hm"];

/// What the page asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// An avatar, icon or banner, `size` pixels square.
    Square(u32),
    /// A message's picture scaled to fit `w` x `h`; `full` keeps it moving.
    Fit { w: u32, h: u32, full: bool },
}

impl Ask {
    /// The most the CDN may send for this.
    pub fn limit(self) -> usize {
        match self {
            Ask::Fit { w, h, .. } if w * h > PREVIEW_PIXELS => LIMIT_LARGE,
            _ => LIMIT_SMALL,
        }
    }
}

const CDN: &str = "https://cdn.discordapp.com";
const MEDIA: &str = "https://media.discordapp.net";

/// The address to fetch for what the page asked, or none: Discord's CDN or
/// media proxy (or Yapfast's test server, while it is set) and nothing
/// else, a plain path, and a query this code writes itself. `test` is the
/// test server's address.
pub fn address(asked: &str, ask: Ask, test: Option<&str>) -> Option<String> {
    match ask {
        Ask::Square(size) if !SIZES.contains(&size) => return None,
        Ask::Fit { w, h, .. }
            if !(MIN_SIDE..=MAX_SIDE).contains(&w)
                || !(MIN_SIDE..=MAX_SIDE).contains(&h)
                || w * h > MAX_PIXELS =>
        {
            return None;
        }
        _ => {}
    }
    let asked = asked.split('#').next().unwrap_or_default();
    let (base, query) = asked.split_once('?').unwrap_or((asked, ""));
    let (host, path) = split_host(base, test)?;
    if !plain(path) {
        return None;
    }
    let test_host = test.is_some_and(|test| test.trim_end_matches('/') == host);
    match ask {
        Ask::Square(size) => {
            if host != CDN && host != MEDIA && !test_host {
                return None;
            }
            // Discord's CDN makes WebP of any avatar, icon or banner, a third
            // of the PNG's size or less; its default avatars come as PNG only.
            let path = if host == CDN && !path.starts_with("/embed/") {
                webp(path)
            } else {
                path.to_owned()
            };
            Some(format!("{host}{path}?size={size}"))
        }
        Ask::Fit { w, h, full } => {
            // A message's picture is scaled by the media proxy; the CDN
            // address of an attachment is the same file there.
            let host = if host == CDN && path.starts_with("/attachments/") {
                MEDIA
            } else if host == CDN {
                return None;
            } else {
                host
            };
            let mut out = format!("{host}{path}?");
            for pair in query.split('&') {
                if let Some((key, value)) = pair.split_once('=')
                    && SIGNED.contains(&key)
                    && !value.is_empty()
                    && value.len() <= 128
                    && value.bytes().all(|b| b.is_ascii_hexdigit())
                    && !out.contains(&format!("?{key}="))
                    && !out.contains(&format!("&{key}="))
                {
                    out.push_str(key);
                    out.push('=');
                    out.push_str(value);
                    out.push('&');
                }
            }
            // A preview is a still picture; one opened full size moves.
            out.push_str(if full { "animated=true&" } else { "" });
            out.push_str(&format!("format=webp&width={w}&height={h}"));
            Some(out)
        }
    }
}

/// The sizes a sticker may be asked for: the picker's tiles and a message's
/// (160 CSS pixels), and that at twice the density.
pub const STICKER_SIZES: [u32; 3] = [96, 160, 320];

/// A sticker's picture, never more than the page asked for: a still WebP
/// from the media proxy (moving with `moving`, for a PNG, APNG or GIF
/// sticker), and for a Lottie one (`format` 3) a still PNG, or with `json`
/// the animation's own file, for the player. `test` is the test server.
pub fn sticker_address(
    id: &str,
    format: u8,
    size: u32,
    moving: bool,
    json: bool,
    test: Option<&str>,
) -> Option<String> {
    if id.is_empty() || id.len() > 20 || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (cdn, media) = match test {
        Some(test) => (test.trim_end_matches('/'), test.trim_end_matches('/')),
        None => (CDN, MEDIA),
    };
    match (format, json) {
        (3, true) => Some(format!("{cdn}/stickers/{id}.json")),
        (_, true) => None,
        _ if !STICKER_SIZES.contains(&size) => None,
        (3, false) => Some(format!("{cdn}/stickers/{id}.png?size={size}")),
        (1..=4, false) => Some(format!(
            "{media}/stickers/{id}.webp?size={size}{}",
            if moving { "&animated=true" } else { "" }
        )),
        _ => None,
    }
}

/// The scheme and host of an address this proxy may fetch, and its path.
fn split_host<'a>(base: &'a str, test: Option<&'a str>) -> Option<(&'a str, &'a str)> {
    for host in [CDN, MEDIA] {
        if let Some(path) = base.strip_prefix(host)
            && path.starts_with('/')
        {
            return Some((host, path));
        }
    }
    // Embeds' pictures, through the media proxy: images-ext-1.discordapp.net.
    if let Some(rest) = base.strip_prefix("https://images-ext-") {
        let (number, path) = rest.split_once(".discordapp.net/")?;
        if !number.is_empty() && number.len() <= 3 && number.bytes().all(|b| b.is_ascii_digit()) {
            let host = &base[..base.len() - path.len() - 1];
            return Some((host, &base[host.len()..]));
        }
        return None;
    }
    let test = test?.trim_end_matches('/');
    let path = base.strip_prefix(test)?;
    path.starts_with('/').then_some((test, path))
}

/// A path with no way out of where it points: no `..`, no `//`, no odd bytes.
fn plain(path: &str) -> bool {
    path.starts_with('/')
        && path.len() > 1
        && path.len() <= 1024
        && !path.contains("..")
        && !path.contains("//")
        && path.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-' | b'%' | b'~')
        })
}

/// `a.png` as `a.webp`: what the CDN converts for the asking.
fn webp(path: &str) -> String {
    for ext in [".png", ".jpg", ".jpeg", ".gif"] {
        if let Some(stem) = path.strip_suffix(ext) {
            return format!("{stem}.webp");
        }
    }
    path.to_owned()
}

/// What a picture's first bytes say it is, for the formats Discord serves.
pub fn kind(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if data.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if data.len() > 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

#[derive(Clone)]
pub struct Picture {
    pub kind: &'static str,
    pub data: std::sync::Arc<[u8]>,
}

/// The last pictures fetched, the least lately used going first, `capacity`
/// bytes at most. One picture over an eighth of it is not kept.
pub struct Cache {
    inner: Mutex<Inner>,
    capacity: usize,
}

impl Default for Cache {
    fn default() -> Self {
        Self::new(32 * 1024 * 1024)
    }
}

#[derive(Default)]
struct Inner {
    pictures: HashMap<String, Picture>,
    order: VecDeque<String>,
    bytes: usize,
}

impl Cache {
    pub fn new(capacity: usize) -> Self {
        Self {
            inner: Mutex::default(),
            capacity,
        }
    }

    pub fn get(&self, key: &str) -> Option<Picture> {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let picture = inner.pictures.get(key)?.clone();
        if let Some(at) = inner.order.iter().position(|k| k == key) {
            let key = inner.order.remove(at)?;
            inner.order.push_back(key);
        }
        Some(picture)
    }

    pub fn put(&self, key: String, picture: Picture) {
        if picture.data.len() > self.capacity / 8 {
            return;
        }
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(old) = inner.pictures.remove(&key) {
            inner.bytes -= old.data.len();
            inner.order.retain(|k| *k != key);
        }
        inner.bytes += picture.data.len();
        inner.order.push_back(key.clone());
        inner.pictures.insert(key, picture);
        while inner.bytes > self.capacity {
            let Some(oldest) = inner.order.pop_front() else {
                break;
            };
            if let Some(gone) = inner.pictures.remove(&oldest) {
                inner.bytes -= gone.data.len();
            }
        }
    }

    pub fn bytes(&self) -> usize {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SQ: Ask = Ask::Square(64);
    const FIT: Ask = Ask::Fit {
        w: 320,
        h: 240,
        full: false,
    };

    #[test]
    fn avatars_come_from_discords_cdn_as_webp() {
        let a = |url: &str| address(url, SQ, None);
        assert_eq!(
            a("https://cdn.discordapp.com/avatars/1/abc.png?size=128").as_deref(),
            Some("https://cdn.discordapp.com/avatars/1/abc.webp?size=64"),
            "the size is the page's, not the address's, and WebP"
        );
        assert_eq!(
            a("https://cdn.discordapp.com/icons/1/a_abc.gif").as_deref(),
            Some("https://cdn.discordapp.com/icons/1/a_abc.webp?size=64"),
            "a moving icon is a still one"
        );
        assert_eq!(
            a("https://cdn.discordapp.com/embed/avatars/3.png").as_deref(),
            Some("https://cdn.discordapp.com/embed/avatars/3.png?size=64"),
            "the default avatars come as PNG only"
        );
        assert_eq!(
            a("https://media.discordapp.net/stickers/8.gif").as_deref(),
            Some("https://media.discordapp.net/stickers/8.gif?size=64")
        );
    }

    #[test]
    fn nothing_but_discords_hosts_is_fetched() {
        for ask in [SQ, FIT] {
            for bad in [
                "http://cdn.discordapp.com/attachments/1/2/a.png",
                "https://cdn.discordapp.com.evil.example/attachments/1/2/a.png",
                "https://cdn.discordapp.com@evil.example/a.png",
                "https://evil.example/https://cdn.discordapp.com/a.png",
                "https://cdn.discordapp.com/../etc/passwd",
                "https://cdn.discordapp.com/attachments/../../etc/passwd",
                "https://cdn.discordapp.com//evil.example/a.png",
                "https://cdn.discordapp.com/a b.png",
                "https://cdn.discordapp.com/a\\b.png",
                "https://cdn.discordapp.com",
                "https://cdn.discordapp.com/",
                "https://cdn.discordapp.comx/a.png",
                "https://media.discordapp.net.evil.example/a.png",
                "https://images-ext-1.discordapp.net.evil.example/a.png",
                "https://images-ext-x.discordapp.net/a.png",
                "https://images-ext-.discordapp.net/a.png",
                "https://images-ext-1.evil.example/a.png",
                "https://discord.com/api/v9/users/@me",
                "file:///etc/passwd",
                "http://127.0.0.1:1/a.png",
                "http://169.254.169.254/latest/meta-data/",
                "//cdn.discordapp.com/a.png",
                "",
            ] {
                assert_eq!(address(bad, ask, None), None, "{bad} {ask:?}");
            }
        }
    }

    #[test]
    fn a_message_picture_is_a_webp_preview_from_the_media_proxy() {
        let signed = "https://cdn.discordapp.com/attachments/1/2/cat.png?ex=65a1&is=659f&hm=deadbeef&size=9&url=http://evil";
        assert_eq!(
            address(signed, FIT, None).as_deref(),
            Some(
                "https://media.discordapp.net/attachments/1/2/cat.png?ex=65a1&is=659f&hm=deadbeef&format=webp&width=320&height=240"
            ),
            "the signature is kept, every other key is the proxy's own"
        );
        let preview = "https://media.discordapp.net/attachments/1/2/cat.gif?ex=1&is=2&hm=3&animated=true&width=550&height=400";
        assert_eq!(
            address(
                preview,
                Ask::Fit {
                    w: 1280,
                    h: 960,
                    full: true
                },
                None
            )
            .as_deref(),
            Some(
                "https://media.discordapp.net/attachments/1/2/cat.gif?ex=1&is=2&hm=3&animated=true&format=webp&width=1280&height=960"
            ),
        );
        assert_eq!(
            address(
                "https://cdn.discordapp.com/attachments/1/2/a.png?ex=zz",
                FIT,
                None
            )
            .as_deref(),
            Some(
                "https://media.discordapp.net/attachments/1/2/a.png?format=webp&width=320&height=240"
            ),
            "a value that is not hex is dropped"
        );
        assert_eq!(
            address(
                "https://images-ext-1.discordapp.net/external/AbC_d-1/https/example.com/a.png",
                FIT,
                None
            )
            .as_deref(),
            Some(
                "https://images-ext-1.discordapp.net/external/AbC_d-1/https/example.com/a.png?format=webp&width=320&height=240"
            )
        );
        assert_eq!(
            address("https://cdn.discordapp.com/avatars/1/a.png", FIT, None),
            None,
            "only attachments are scaled from the CDN"
        );
        assert_eq!(
            address(
                "https://images-ext-1.discordapp.net/external/x/a.png",
                SQ,
                None
            ),
            None,
            "an embed's picture is not an avatar"
        );
    }

    #[test]
    fn sizes_have_limits() {
        let url = "https://cdn.discordapp.com/avatars/1/a.png";
        assert!(address(url, Ask::Square(128), None).is_some());
        for size in [0, 1, 100, 1024, 100_000] {
            assert_eq!(address(url, Ask::Square(size), None), None, "{size}");
        }
        let pic = "https://media.discordapp.net/attachments/1/2/a.png";
        let fit = |w, h| address(pic, Ask::Fit { w, h, full: false }, None);
        assert!(fit(16, 16).is_some() && fit(1920, 1200).is_some() && fit(1200, 1920).is_some());
        for (w, h) in [
            (15, 100),
            (100, 0),
            (1921, 100),
            (100, 1921),
            (1920, 1920),
            (u32::MAX, 2),
        ] {
            assert_eq!(fit(w, h), None, "{w}x{h}");
        }
        assert_eq!(Ask::Square(512).limit(), LIMIT_SMALL);
        assert_eq!(
            Ask::Fit {
                w: 320,
                h: 240,
                full: false
            }
            .limit(),
            LIMIT_SMALL
        );
        assert_eq!(
            Ask::Fit {
                w: 1920,
                h: 1080,
                full: true
            }
            .limit(),
            LIMIT_LARGE
        );
    }

    #[test]
    fn the_test_server_is_fetched_only_while_it_is_set() {
        let url = "http://127.0.0.1:18512/assets/a.png";
        let test = Some("http://127.0.0.1:18512");
        assert_eq!(address(url, SQ, None), None);
        assert_eq!(
            address(url, SQ, test).as_deref(),
            Some("http://127.0.0.1:18512/assets/a.png?size=64"),
            "its pictures keep their type"
        );
        assert_eq!(
            address(
                "http://127.0.0.1:18512/media/attachments/1/2/a.png?ex=1",
                FIT,
                test
            )
            .as_deref(),
            Some(
                "http://127.0.0.1:18512/media/attachments/1/2/a.png?ex=1&format=webp&width=320&height=240"
            )
        );
        assert_eq!(address("http://127.0.0.1:18513/a.png", SQ, test), None);
        assert_eq!(address("http://127.0.0.1:185120/a.png", SQ, test), None);
    }

    #[test]
    fn only_pictures_are_passed_on() {
        assert_eq!(kind(b"\x89PNG\r\n\x1a\nrest"), Some("image/png"));
        assert_eq!(kind(&[0xff, 0xd8, 0xff, 0xe0]), Some("image/jpeg"));
        assert_eq!(kind(b"GIF89a...."), Some("image/gif"));
        assert_eq!(kind(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(kind(b"<html><script>alert(1)</script>"), None);
        assert_eq!(kind(b"<svg xmlns='http://www.w3.org/2000/svg'/>"), None);
        assert_eq!(kind(b""), None);
    }

    fn picture(size: usize) -> Picture {
        Picture {
            kind: "image/png",
            data: vec![0; size].into(),
        }
    }

    #[test]
    fn the_cache_has_a_cap_and_drops_the_least_lately_used() {
        let capacity = 8 * 1024;
        let cache = Cache::new(capacity);
        let each = capacity / 8;
        for n in 0..8 {
            cache.put(format!("k{n}"), picture(each));
        }
        assert_eq!(cache.bytes(), capacity);
        assert!(cache.get("k0").is_some(), "k0 is used again");
        cache.put("new".into(), picture(each));
        assert!(cache.bytes() <= capacity);
        assert!(cache.get("k1").is_none(), "the least lately used went");
        assert!(cache.get("k0").is_some() && cache.get("new").is_some());
        cache.put("huge".into(), picture(each + 1));
        assert!(
            cache.get("huge").is_none(),
            "an oversize picture is not kept"
        );
    }

    #[test]
    fn stickers_are_small_webp_and_lottie_ones_a_png_or_their_file() {
        let at = |f, s, moving, json| sticker_address("7", f, s, moving, json, None);
        assert_eq!(
            at(1, 160, false, false).unwrap(),
            "https://media.discordapp.net/stickers/7.webp?size=160"
        );
        assert_eq!(
            at(4, 96, true, false).unwrap(),
            "https://media.discordapp.net/stickers/7.webp?size=96&animated=true"
        );
        assert_eq!(
            at(3, 320, false, false).unwrap(),
            "https://cdn.discordapp.com/stickers/7.png?size=320"
        );
        assert_eq!(
            at(3, 0, false, true).unwrap(),
            "https://cdn.discordapp.com/stickers/7.json"
        );
        assert!(at(1, 0, false, true).is_none(), "only Lottie has a file");
        assert!(
            at(1, 100, false, false).is_none(),
            "sizes are chosen from three"
        );
        assert!(at(0, 160, false, false).is_none() && at(5, 160, false, false).is_none());
        for id in ["", "a", "7/../8", "7?x", "123456789012345678901"] {
            assert!(
                sticker_address(id, 1, 160, false, false, None).is_none(),
                "{id}"
            );
        }
        assert_eq!(
            sticker_address("7", 3, 96, false, false, Some("http://127.0.0.1:1/")).unwrap(),
            "http://127.0.0.1:1/stickers/7.png?size=96"
        );
    }
}
