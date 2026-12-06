// Puts the page together: shared by build.rs, which runs it at build time,
// and src/page.rs, whose tests check it. No dependencies but std.

/// The shell with its parts filled in, and the three inline parts as they
/// stand in it (boot script, style, script), for their hashes.
pub fn assemble(shell: &str, css: &str, js: &str, boot: &str) -> (String, [String; 3]) {
    let css = minify_css(css);
    let js = minify_js(js);
    let boot = boot.trim().to_owned();
    let html = minify_html(shell)
        .replacen("{{boot}}", &boot, 1)
        .replacen("{{css}}", &css, 1)
        .replacen("{{js}}", &js, 1);
    (html, [boot, css, js])
}

/// Leading space off each line, blank lines and whole-line comments out.
/// Lines are kept apart, so JavaScript's automatic semicolons still work.
pub fn minify_js(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn minify_css(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        rest = rest[start..]
            .find("*/")
            .map_or("", |end| &rest[start + end + 2..]);
    }
    out.push_str(rest);
    out.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn minify_html(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}
