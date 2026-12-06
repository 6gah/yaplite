//! The page: one HTML document with its style and script inline, so a first
//! visit is one request. build.rs puts it together, lightly minified, and
//! compresses it (brotli and gzip) at build time. A browser keeps it and
//! asks again with its ETag; an unchanged page is a bodiless 304. The
//! Content Security Policy allows exactly these inline scripts and style, by
//! their hashes.

use std::io::Write;

use axum::{
    body::Body,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};

pub const HTML: &str = include_str!(concat!(env!("OUT_DIR"), "/page.html"));
pub const BROTLI: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/page.html.br"));
pub const GZIP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/page.html.gz"));
pub const CSP: &str = include_str!(concat!(env!("OUT_DIR"), "/page.csp"));
pub const ETAG: &str = include_str!(concat!(env!("OUT_DIR"), "/page.etag"));
/// A file the page loads when it first needs it, which never changes under
/// its name (a hash and an extension), so a browser keeps it for a year.
pub struct Asset {
    pub name: &'static str,
    pub kind: &'static str,
    pub raw: &'static [u8],
    pub brotli: &'static [u8],
    pub gzip: &'static [u8],
}

macro_rules! asset {
    ($file:literal, $kind:literal) => {
        Asset {
            name: include_str!(concat!(env!("OUT_DIR"), "/", $file, ".name")),
            kind: $kind,
            raw: include_bytes!(concat!(env!("OUT_DIR"), "/", $file)),
            brotli: include_bytes!(concat!(env!("OUT_DIR"), "/", $file, ".br")),
            gzip: include_bytes!(concat!(env!("OUT_DIR"), "/", $file, ".gz")),
        }
    };
}

/// The emoji picker's list of names, `/emoji/NAME`.
pub const EMOJI: Asset = asset!("emoji.json", "application/json");
/// The chat parts most visits never use, `/chat/NAME`: script and style.
pub const CHAT_JS: Asset = asset!("chat.js", "text/javascript; charset=utf-8");
pub const CHAT_CSS: Asset = asset!("chat.css", "text/css; charset=utf-8");
/// The sticker picker, and the Lottie player, `/stickers/NAME`.
pub const STICKERS_JS: Asset = asset!("stickers.js", "text/javascript; charset=utf-8");
pub const STICKERS_CSS: Asset = asset!("stickers.css", "text/css; charset=utf-8");
pub const LOTTIE_JS: Asset = asset!("lottie.js", "text/javascript; charset=utf-8");
/// The call's script, style and sound worklet, `/calls/NAME`, loaded when
/// a call is joined.
pub const CALLS_JS: Asset = asset!("calls.js", "text/javascript; charset=utf-8");
pub const CALLS_CSS: Asset = asset!("calls.css", "text/css; charset=utf-8");
pub const WORKLET_JS: Asset = asset!("worklet.js", "text/javascript; charset=utf-8");

/// The settings panel, `/settings/NAME`: script and style.
pub const SETTINGS_JS: Asset = asset!("settings.js", "text/javascript; charset=utf-8");
pub const SETTINGS_CSS: Asset = asset!("settings.css", "text/css; charset=utf-8");
/// The first-run page, which links the account, and its script and style.
pub const SETUP_HTML: &str = include_str!(concat!(env!("OUT_DIR"), "/setup.html"));
pub const SETUP_JS: Asset = asset!("setup.js", "text/javascript; charset=utf-8");
pub const SETUP_CSS: Asset = asset!("setup.css", "text/css; charset=utf-8");
/// Its own files only, and the QR code it draws as inline markup.
pub const SETUP_CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; \
    img-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// Brotli at `quality` (0 to 11) with a window of 2^`window` bytes.
pub fn brotli_with(data: &[u8], quality: u32, window: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / 4);
    {
        let mut writer = brotli::CompressorWriter::new(&mut out, 4096, quality, window);
        let _ = writer.write_all(data);
    }
    out
}

pub fn gzip_with(data: &[u8], level: u32) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(
        Vec::with_capacity(data.len() / 4),
        flate2::Compression::new(level),
    );
    let _ = encoder.write_all(data);
    encoder.finish().unwrap_or_default()
}

/// Which of brotli and gzip the request takes, brotli first; `q=0` refuses.
pub fn accepts(headers: &HeaderMap) -> Option<&'static str> {
    let accepted: Vec<(String, bool)> = headers
        .get_all(header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(|part| {
            let mut bits = part.split(';');
            let name = bits.next().unwrap_or_default().trim().to_ascii_lowercase();
            let refused = bits.any(|bit| {
                bit.trim()
                    .strip_prefix("q=")
                    .and_then(|q| q.trim().parse::<f32>().ok())
                    .is_some_and(|q| q <= 0.0)
            });
            (name, !refused)
        })
        .collect();
    ["br", "gzip"]
        .into_iter()
        .find(|name| accepted.iter().any(|(n, ok)| n == name && *ok))
}

/// `GET /`.
pub fn serve(headers: &HeaderMap) -> Response {
    let fresh = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|tags| tags.split(',').any(|tag| tag.trim() == ETAG));
    let (status, encoding, body): (_, _, &'static [u8]) = if fresh {
        (StatusCode::NOT_MODIFIED, None, b"")
    } else {
        match accepts(headers) {
            Some("br") => (StatusCode::OK, Some("br"), BROTLI),
            Some(_) => (StatusCode::OK, Some("gzip"), GZIP),
            None => (StatusCode::OK, None, HTML.as_bytes()),
        }
    };
    let mut response = (status, Body::from(body)).into_response();
    let out = response.headers_mut();
    out.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    if let Some(encoding) = encoding {
        out.insert(header::CONTENT_ENCODING, HeaderValue::from_static(encoding));
    }
    out.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    out.insert(header::ETAG, HeaderValue::from_static(ETAG));
    // Kept, but asked about each time: a new build is seen at once.
    out.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
    out.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    response
}

/// `GET /` when there is a custom stylesheet: the page with its link after
/// the page's own style, compressed as it goes (the ready-made forms are
/// without the link). The tag names the stylesheet's version, so a change is
/// seen at once.
pub fn serve_with_css(headers: &HeaderMap, version: &str) -> Response {
    let etag = format!("{}-{version}\"", ETAG.trim_end_matches('"'));
    let fresh = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|tags| tags.split(',').any(|tag| tag.trim() == etag));
    let html = HTML.replacen(
        "</style>",
        &format!("</style>\n<link rel=\"stylesheet\" href=\"/custom.css?v={version}\">"),
        1,
    );
    let encoding = accepts(headers);
    let (status, body) = if fresh {
        (StatusCode::NOT_MODIFIED, Vec::new())
    } else {
        (
            StatusCode::OK,
            match encoding {
                Some("br") => brotli_with(html.as_bytes(), 5, 18),
                Some(_) => gzip_with(html.as_bytes(), 6),
                None => html.into_bytes(),
            },
        )
    };
    let mut response = (status, Body::from(body)).into_response();
    let out = response.headers_mut();
    out.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    if let (false, Some(encoding)) = (fresh, encoding) {
        out.insert(header::CONTENT_ENCODING, HeaderValue::from_static(encoding));
    }
    out.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    if let Ok(tag) = HeaderValue::from_str(&etag) {
        out.insert(header::ETAG, tag);
    }
    out.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
    out.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    response
}

/// `GET /` with the newest messages of the channel last open, as JSON in a
/// data block ahead of the page's script: made for this request, so it has
/// no ETag and is compressed as it goes.
pub fn serve_first(headers: &HeaderMap, version: Option<&str>, first: &str) -> Response {
    let mut html = HTML.to_owned();
    if let Some(version) = version {
        html = html.replacen(
            "</style>",
            &format!("</style>\n<link rel=\"stylesheet\" href=\"/custom.css?v={version}\">"),
            1,
        );
    }
    // Ahead of the page's own script, which reads it as it starts.
    let at = html.rfind("\n<script>").map_or(html.len(), |at| at + 1);
    html.insert_str(
        at,
        &format!("<script type=\"application/json\" id=\"fm\">{first}</script>\n"),
    );
    let encoding = accepts(headers);
    let body = match encoding {
        Some("br") => brotli_with(html.as_bytes(), 5, 18),
        Some(_) => gzip_with(html.as_bytes(), 6),
        None => html.into_bytes(),
    };
    let mut response = Response::new(Body::from(body));
    let out = response.headers_mut();
    out.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    if let Some(encoding) = encoding {
        out.insert(header::CONTENT_ENCODING, HeaderValue::from_static(encoding));
    }
    out.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    out.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    out.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    response
}

/// `GET /emoji/NAME` or `/chat/NAME`: the file, in the form the browser
/// takes. Any other name is none.
pub fn serve_asset(assets: &[&Asset], name: &str, headers: &HeaderMap) -> Response {
    let Some(asset) = assets.iter().find(|asset| asset.name == name) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let (encoding, body) = match accepts(headers) {
        Some("br") => (Some("br"), asset.brotli),
        Some(_) => (Some("gzip"), asset.gzip),
        None => (None, asset.raw),
    };
    let mut response = Response::new(Body::from(body));
    let out = response.headers_mut();
    out.insert(header::CONTENT_TYPE, HeaderValue::from_static(asset.kind));
    if let Some(encoding) = encoding {
        out.insert(header::CONTENT_ENCODING, HeaderValue::from_static(encoding));
    }
    out.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    out.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=31536000, immutable"),
    );
    response
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use base64::Engine as _;
    use sha2::{Digest, Sha256};

    use super::*;

    mod assemble {
        include!("web/assemble.rs");
    }

    #[test]
    fn the_page_holds_its_parts_and_nothing_from_elsewhere() {
        assert!(HTML.contains("<title>yaplite</title>"));
        assert!(!HTML.contains("{{"), "every part is filled in");
        for needle in [
            "https://cdn",
            "//cdn.",
            "src=\"http",
            "href=\"http",
            "@import",
            "discord.com",
            "<script src",
        ] {
            assert!(!HTML.contains(needle), "the page mentions {needle}");
        }
    }

    #[test]
    fn the_policy_allows_the_inline_parts_by_hash_and_this_sites_own_files() {
        assert!(CSP.contains("default-src 'none'") && CSP.contains("connect-src 'self'"));
        assert!(
            CSP.contains("img-src 'self' blob:;"),
            "pictures from this site only, and the composer's own previews"
        );
        let scripts = CSP
            .split("script-src ")
            .nth(1)
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        assert!(
            !scripts.contains("unsafe"),
            "no inline script but these: {scripts}"
        );
        assert_eq!(scripts.matches("'sha256-").count(), 2);
        assert!(
            scripts.starts_with("'self' "),
            "the files it loads when used"
        );
        // Each hash is of what the page actually holds.
        for (open, close) in [("<script>", "</script>"), ("<style>", "</style>")] {
            for part in HTML.split(open).skip(1) {
                let inline = part.split(close).next().unwrap();
                let hash = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(inline));
                assert!(CSP.contains(&hash), "{open} is in the policy");
            }
        }
    }

    #[test]
    fn both_compressed_forms_unpack_to_the_page() {
        let mut unpacked = Vec::new();
        brotli::Decompressor::new(BROTLI, 4096)
            .read_to_end(&mut unpacked)
            .unwrap();
        assert_eq!(unpacked, HTML.as_bytes());
        let mut unpacked = Vec::new();
        flate2::read::GzDecoder::new(GZIP)
            .read_to_end(&mut unpacked)
            .unwrap();
        assert_eq!(unpacked, HTML.as_bytes());
        assert!(
            BROTLI.len() < HTML.len() / 3,
            "{} of {}",
            BROTLI.len(),
            HTML.len()
        );
        assert!(BROTLI.len() < GZIP.len());
    }

    #[test]
    fn minifying_keeps_lines_apart_and_drops_comments() {
        use assemble::*;
        assert_eq!(minify_js("  a = 1\n\n  // note\n  b()\n"), "a = 1\nb()");
        assert_eq!(
            minify_css("/* x */\n a { b: c; }\n/* y\n z */\nd{}"),
            "a { b: c; }\nd{}"
        );
        assert_eq!(minify_css("a{}/* never closed"), "a{}");
        let (html, parts) = assemble(
            "<s>{{boot}}</s><c>{{css}}</c><j>{{js}}</j>",
            "a{}",
            "x()",
            " t \n",
        );
        assert_eq!(html, "<s>t</s><c>a{}</c><j>x()</j>");
        assert_eq!(parts, ["t".to_owned(), "a{}".to_owned(), "x()".to_owned()]);
    }

    #[test]
    fn the_encoding_follows_accept_encoding() {
        let with = |value: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(
                header::ACCEPT_ENCODING,
                HeaderValue::from_str(value).unwrap(),
            );
            accepts(&headers)
        };
        assert_eq!(with("gzip, deflate, br, zstd"), Some("br"));
        assert_eq!(with("gzip"), Some("gzip"));
        assert_eq!(with("br;q=0, gzip;q=0.5"), Some("gzip"));
        assert_eq!(with("identity"), None);
        assert_eq!(with("BR"), Some("br"));
        assert_eq!(accepts(&HeaderMap::new()), None);
    }
}
