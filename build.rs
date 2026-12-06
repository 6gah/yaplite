//! Puts the page together, compresses it (brotli at its best, and gzip) and
//! works out its Content Security Policy, once, at build time: the program
//! serves the results as they are and does no compression at start.

use std::{env, fs, io::Write, path::PathBuf};

use base64::Engine as _;
use sha2::{Digest, Sha256};

include!("src/web/assemble.rs");

/// The emoji the picker and `:name` offer, as one JSON file the page loads
/// the first time either opens: the groups in Discord's picker order, each a
/// name and its emoji, each `"EMOJI shortcode shortcode|Unicode name"` (the
/// name only when no shortcode says the same). Skin tones and emoji newer
/// than Unicode 15 are left out, as Yapfast leaves them out.
fn emoji_data() -> String {
    use emojis::Group::{
        Activities, AnimalsAndNature, Flags, FoodAndDrink, Objects, PeopleAndBody,
        SmileysAndEmotion, Symbols, TravelAndPlaces,
    };
    let picker: [(&str, &[emojis::Group]); 8] = [
        ("People", &[SmileysAndEmotion, PeopleAndBody]),
        ("Nature", &[AnimalsAndNature]),
        ("Food", &[FoodAndDrink]),
        ("Activities", &[Activities]),
        ("Travel", &[TravelAndPlaces]),
        ("Objects", &[Objects]),
        ("Symbols", &[Symbols]),
        ("Flags", &[Flags]),
    ];
    let newest = emojis::UnicodeVersion::new(15, 0);
    let slug = |text: &str| -> String {
        text.to_lowercase()
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '_' })
            .collect::<String>()
            .split('_')
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("_")
    };
    let groups: Vec<serde_json::Value> = picker
        .iter()
        .map(|(name, groups)| {
            let items: Vec<String> = groups
                .iter()
                .flat_map(|group| group.emojis())
                .filter(|emoji| {
                    emoji.unicode_version() <= newest
                        && emoji
                            .skin_tone()
                            .is_none_or(|tone| tone == emojis::SkinTone::Default)
                })
                .map(|emoji| {
                    let codes: Vec<&str> = emoji.shortcodes().collect();
                    let mut item = format!("{} {}", emoji.as_str(), codes.join(" "));
                    let name = emoji.name();
                    if !codes.iter().any(|code| *code == slug(name)) {
                        item.push('|');
                        item.push_str(name);
                    }
                    item
                })
                .collect();
            serde_json::json!([name, items])
        })
        .collect();
    serde_json::to_string(&groups).unwrap()
}

fn brotli_best(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut writer = brotli::CompressorWriter::new(&mut out, 4096, 11, 22);
        writer.write_all(data).unwrap();
    }
    out
}

fn gzip_best(data: &[u8]) -> Vec<u8> {
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    gzip.write_all(data).unwrap();
    gzip.finish().unwrap()
}

/// A file the page loads when it first needs it, kept by the browser for
/// good under a name made of its hash: written with its brotli and gzip
/// forms, and its name.
fn asset(out: &std::path::Path, file: &str, ext: &str, data: &str) -> String {
    let name: String = Sha256::digest(data.as_bytes())[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
        + ext;
    fs::write(out.join(file), data).unwrap();
    fs::write(out.join(format!("{file}.br")), brotli_best(data.as_bytes())).unwrap();
    fs::write(out.join(format!("{file}.gz")), gzip_best(data.as_bytes())).unwrap();
    fs::write(out.join(format!("{file}.name")), &name).unwrap();
    name
}

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let read_raw = |name: &str| {
        println!("cargo:rerun-if-changed=src/web/{name}");
        fs::read_to_string(format!("src/web/{name}")).expect("a page source")
    };
    // The chat parts load on first use: the emoji list, the style and the
    // script, each named by its hash, the script naming the other two.
    let emoji = asset(&out, "emoji.json", ".json", &emoji_data());
    let chat_css = asset(&out, "chat.css", ".css", &minify_css(&read_raw("chat.css")));
    let chat_js = asset(
        &out,
        "chat.js",
        ".js",
        &minify_js(&read_raw("chat.js"))
            .replace("{{chatcss}}", &format!("/chat/{chat_css}"))
            .replace("{{emoji}}", &format!("/emoji/{emoji}")),
    );

    // The sticker picker loads when it first opens, and the Lottie player
    // (lottie-web's light canvas build, MIT: src/web/vendor) when a Lottie
    // sticker is first clicked. The picker script names the others.
    println!("cargo:rerun-if-changed=src/web/vendor/lottie_light_canvas.min.js");
    let lottie = asset(
        &out,
        "lottie.js",
        ".js",
        &fs::read_to_string("src/web/vendor/lottie_light_canvas.min.js").expect("the player"),
    );
    let stk_css = asset(
        &out,
        "stickers.css",
        ".css",
        &minify_css(&read_raw("stickers.css")),
    );
    let stk_js = asset(
        &out,
        "stickers.js",
        ".js",
        &minify_js(&read_raw("stickers.js"))
            .replace("{{stkcss}}", &format!("/stickers/{stk_css}"))
            .replace("{{lottie}}", &format!("/stickers/{lottie}")),
    );

    // The call's parts load on join: the worklet, the style and the script.
    let worklet = asset(
        &out,
        "worklet.js",
        ".js",
        &minify_js(&read_raw("worklet.js")),
    );
    let calls_css = asset(
        &out,
        "calls.css",
        ".css",
        &minify_css(&read_raw("calls.css")),
    );
    let calls_js = asset(
        &out,
        "calls.js",
        ".js",
        &minify_js(&read_raw("calls.js"))
            .replace("{{callscss}}", &format!("/calls/{calls_css}"))
            .replace("{{worklet}}", &format!("/calls/{worklet}")),
    );
    // The settings panel loads when it first opens, and the first-run page
    // is its own small page: each script and style named by its hash.
    let set_css = asset(
        &out,
        "settings.css",
        ".css",
        &minify_css(&read_raw("settings.css")),
    );
    let set_js = asset(
        &out,
        "settings.js",
        ".js",
        &minify_js(&read_raw("settings.js")).replace("{{setcss}}", &format!("/settings/{set_css}")),
    );
    let setup_css = asset(
        &out,
        "setup.css",
        ".css",
        &minify_css(&read_raw("setup.css")),
    );
    let setup_js = asset(&out, "setup.js", ".js", &minify_js(&read_raw("setup.js")));
    fs::write(
        out.join("setup.html"),
        minify_html(&read_raw("setup.html"))
            .replace("{{css}}", &format!("/setup/{setup_css}"))
            .replace("{{js}}", &format!("/setup/{setup_js}")),
    )
    .unwrap();

    let read = read_raw;
    println!("cargo:rerun-if-changed=src/web/assemble.rs");
    let (html, [boot, css, js]) = assemble(
        &read("index.html"),
        &read("app.css"),
        &read("app.js")
            .replace("{{chat}}", &format!("/chat/{chat_js}"))
            .replace("{{stickers}}", &format!("/stickers/{stk_js}"))
            .replace("{{calls}}", &format!("/calls/{calls_js}"))
            .replace("{{settings}}", &format!("/settings/{set_js}")),
        &read("boot.js"),
    );
    assert!(!html.contains("{{"), "a part of the page is not filled in");
    let hash = |text: &str| {
        format!(
            "'sha256-{}'",
            base64::engine::general_purpose::STANDARD.encode(Sha256::digest(text.as_bytes()))
        )
    };
    let csp = format!(
        "default-src 'none'; script-src 'self' {} {}; style-src 'self' {}; style-src-attr 'unsafe-inline'; \
         connect-src 'self'; img-src 'self' blob:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        hash(&boot),
        hash(&js),
        hash(&css),
    );
    let digest = Sha256::digest(html.as_bytes());
    let etag: String = digest[..12].iter().map(|b| format!("{b:02x}")).collect();

    let brotli = brotli_best(html.as_bytes());
    let gzip = gzip_best(html.as_bytes());

    fs::write(out.join("page.html"), &html).unwrap();
    fs::write(out.join("page.html.br"), &brotli).unwrap();
    fs::write(out.join("page.html.gz"), &gzip).unwrap();
    fs::write(out.join("page.csp"), &csp).unwrap();
    fs::write(out.join("page.etag"), format!("\"{etag}\"")).unwrap();
}
