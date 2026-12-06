//! What the settings panel and the first-run page do beside chatting: the
//! custom stylesheet kept in the data folder, "start with my PC", the
//! Cloudflare quick tunnel for the phone, and QR codes. Nothing here touches
//! Discord.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
};

/// The longest custom stylesheet kept, in bytes.
pub const CSS_MAX: usize = 256 * 1024;

/// What this machine and config give the settings: the folders to keep
/// things in and the port to share. A test passes its own.
#[derive(Clone, Debug, Default)]
pub struct Where {
    /// Where the secret, the saved token and `custom.css` live.
    pub data_dir: Option<PathBuf>,
    /// The folder of the config file, when it is another one: its
    /// `custom.css` is read too.
    pub config_dir: Option<PathBuf>,
    /// The gate's secret file.
    pub secret_file: Option<PathBuf>,
    /// The address this program listens on, for the tunnel to point at.
    pub local: String,
    /// The config file, passed on to "start with my PC".
    pub config_file: Option<PathBuf>,
    /// The program that makes the tunnel; `cloudflared` unless a test says.
    pub cloudflared: String,
}

impl Where {
    pub fn cloudflared(&self) -> &str {
        if self.cloudflared.is_empty() {
            "cloudflared"
        } else {
            &self.cloudflared
        }
    }
}

// ---------- the custom stylesheet

/// The custom stylesheet and a short name for this version of it: the file
/// next to the config, then the one in the data folder (what the settings'
/// box writes). `None` when neither says anything.
pub fn css_read(at: &Where) -> Option<(String, String)> {
    let parts: Vec<String> = at
        .config_dir
        .iter()
        .chain(at.data_dir.iter())
        .filter_map(|dir| fs::read_to_string(dir.join("custom.css")).ok())
        .collect();
    let text = parts.join("\n");
    if text.trim().is_empty() {
        return None;
    }
    let name: String = Sha256::digest(text.as_bytes())[..6]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Some((text, name))
}

/// What the settings' box shows: only the data folder's own file.
pub fn css_own(at: &Where) -> String {
    at.data_dir
        .as_ref()
        .and_then(|dir| fs::read_to_string(dir.join("custom.css")).ok())
        .unwrap_or_default()
}

pub fn css_write(at: &Where, css: &str) -> Result<()> {
    let dir = at
        .data_dir
        .as_ref()
        .context("there is no folder to keep it in")?;
    if css.len() > CSS_MAX {
        bail!("the stylesheet is over {} KB", CSS_MAX / 1024);
    }
    let file = dir.join("custom.css");
    if css.trim().is_empty() {
        match fs::remove_file(&file) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => return Ok(()),
        }
    }
    fs::create_dir_all(dir)?;
    fs::write(&file, css).with_context(|| format!("cannot write {}", file.display()))
}

// ---------- the token the first-run page saves

/// Saves the Discord login to `token` in the data folder, readable by its
/// owner alone.
pub fn token_save(dir: &Path, token: &str) -> Result<PathBuf> {
    use std::io::Write;
    fs::create_dir_all(dir)?;
    crate::perm::private_dir(dir);
    let file = dir.join("token");
    let part = dir.join("token.new");
    let _ = fs::remove_file(&part);
    let mut out = crate::perm::create_private(&part)
        .with_context(|| format!("cannot write {}", part.display()))?;
    out.write_all(token.as_bytes())?;
    drop(out);
    fs::rename(&part, &file)?;
    Ok(file)
}

// ---------- start with my PC

/// Whether yaplite can be set to start with the PC here, and whether it is.
#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
pub struct Autostart {
    pub can: bool,
    pub on: bool,
    /// What to tell the person when it cannot be changed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<&'static str>,
}

/// The line that marks a file as made here, so one made by hand is left be.
#[cfg(unix)]
const MARK: &str = "# made by yaplite: start with my PC";

/// The config folder of the user: `$XDG_CONFIG_HOME`, else `~/.config`.
#[cfg(unix)]
fn config_home() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
}

/// systemd's way is the unit in the user's folder with its link in
/// `default.target.wants`, which is all `systemctl --user enable` does.
/// Without systemd, a freedesktop autostart entry does the same at login.
#[cfg(unix)]
fn autostart_files() -> Option<(PathBuf, Option<PathBuf>)> {
    let home = config_home()?;
    if Path::new("/run/systemd/system").exists() {
        let dir = home.join("systemd/user");
        let link = dir.join("default.target.wants/yaplite.service");
        Some((dir.join("yaplite.service"), Some(link)))
    } else {
        Some((home.join("autostart/yaplite.desktop"), None))
    }
}

#[cfg(unix)]
pub fn autostart_state() -> Autostart {
    let Some((file, link)) = autostart_files() else {
        return Autostart {
            can: false,
            on: false,
            note: Some("This account has no home folder to keep that in."),
        };
    };
    match fs::read_to_string(&file) {
        Ok(text) if text.starts_with(MARK) => Autostart {
            can: true,
            on: link.is_none_or(|link| link.symlink_metadata().is_ok()),
            note: None,
        },
        Ok(_) => Autostart {
            can: false,
            on: true,
            note: Some("Already set up by hand, in a file yaplite did not write."),
        },
        Err(_) => Autostart {
            can: true,
            on: false,
            note: None,
        },
    }
}

/// Quotes one word of a unit's `ExecStart`.
#[cfg(unix)]
fn unit_word(word: &str) -> String {
    let escaped = word
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%")
        .replace('$', "$$");
    format!("\"{escaped}\"")
}

#[cfg(unix)]
pub fn autostart_set(on: bool, exe: &Path, args: &[String]) -> Result<()> {
    let state = autostart_state();
    if !state.can {
        bail!(state.note.unwrap_or("That cannot be changed here."));
    }
    let (file, link) = autostart_files().context("no home folder")?;
    if !on {
        if let Some(link) = &link {
            let _ = fs::remove_file(link);
        }
        let _ = fs::remove_file(&file);
        return Ok(());
    }
    let words: Vec<String> = std::iter::once(exe.to_string_lossy().into_owned())
        .chain(args.iter().cloned())
        .collect();
    fs::create_dir_all(file.parent().context("no folder")?)?;
    match link {
        Some(link) => {
            let command: Vec<String> = words.iter().map(|w| unit_word(w)).collect();
            fs::write(
                &file,
                format!(
                    "{MARK}\n[Unit]\nDescription=yaplite, a small Discord web client\n\
                     After=network-online.target\n\n[Service]\nExecStart={}\nRestart=on-failure\n\n\
                     [Install]\nWantedBy=default.target\n",
                    command.join(" ")
                ),
            )?;
            fs::create_dir_all(link.parent().context("no folder")?)?;
            let _ = fs::remove_file(&link);
            std::os::unix::fs::symlink("../yaplite.service", &link)?;
        }
        None => {
            // The Exec key's own quoting: double quotes, with \ " ` $ escaped.
            let command: Vec<String> = words
                .iter()
                .map(|w| {
                    let e = w
                        .replace('\\', "\\\\")
                        .replace('"', "\\\"")
                        .replace('`', "\\`")
                        .replace('$', "\\$");
                    format!("\"{e}\"")
                })
                .collect();
            fs::write(
                &file,
                format!(
                    "{MARK}\n[Desktop Entry]\nType=Application\nName=yaplite\nExec={}\n\
                     Terminal=false\nX-GNOME-Autostart-enabled=true\n",
                    command.join(" ")
                ),
            )?;
        }
    }
    Ok(())
}

/// Windows: a value in the user's `Run` key, which Windows starts at login.
/// Written with the `reg` tool that ships with Windows. NOT TESTED: this
/// code was written on Linux.
#[cfg(windows)]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

#[cfg(windows)]
pub fn autostart_state() -> Autostart {
    let on = std::process::Command::new("reg")
        .args(["query", RUN_KEY, "/v", "yaplite"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    Autostart {
        can: true,
        on,
        note: None,
    }
}

#[cfg(windows)]
pub fn autostart_set(on: bool, exe: &Path, args: &[String]) -> Result<()> {
    let mut command = std::process::Command::new("reg");
    if on {
        let mut line = format!("\"{}\"", exe.display());
        for arg in args {
            line.push_str(&format!(" \"{arg}\""));
        }
        command.args([
            "add", RUN_KEY, "/v", "yaplite", "/t", "REG_SZ", "/d", &line, "/f",
        ]);
    } else {
        command.args(["delete", RUN_KEY, "/v", "yaplite", "/f"]);
    }
    let status = command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !status.success() && on {
        bail!("Windows would not take the entry");
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
pub fn autostart_state() -> Autostart {
    Autostart {
        can: false,
        on: false,
        note: Some("Not available on this system."),
    }
}

#[cfg(not(any(unix, windows)))]
pub fn autostart_set(_: bool, _: &Path, _: &[String]) -> Result<()> {
    bail!("Not available on this system.")
}

// ---------- the phone: a Cloudflare quick tunnel

/// A running tunnel, stopped when this is dropped.
pub struct Tunnel {
    child: Child,
    pub url: String,
}

impl Tunnel {
    /// Whether the program is still running.
    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

/// Why a tunnel did not start.
#[derive(Debug)]
pub enum TunnelError {
    /// `cloudflared` is not installed.
    Missing,
    Failed(String),
}

/// The `https://NAME.trycloudflare.com` in a line of cloudflared's log.
pub fn tunnel_url(line: &str) -> Option<String> {
    let start = line.find("https://")?;
    let rest = &line[start..];
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || "-.:/".contains(c)))
        .unwrap_or(rest.len());
    let url = &rest[..end];
    let host = url.strip_prefix("https://")?.split('/').next()?;
    (host.ends_with(".trycloudflare.com") && host.len() > ".trycloudflare.com".len())
        .then(|| format!("https://{host}"))
}

/// Starts a quick tunnel to `local` (`127.0.0.1:8095`) and waits for its
/// address. The program's output is read for it and then thrown away.
pub async fn tunnel_start(program: &str, local: &str) -> Result<Tunnel, TunnelError> {
    let mut child = Command::new(program)
        .args([
            "tunnel",
            "--no-autoupdate",
            "--url",
            &format!("http://{local}"),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                TunnelError::Missing
            } else {
                TunnelError::Failed(error.to_string())
            }
        })?;
    let stderr = child.stderr.take().expect("piped");
    let mut lines = BufReader::new(stderr).lines();
    let found = tokio::time::timeout(Duration::from_secs(45), async {
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(url) = tunnel_url(&line) {
                return Some(url);
            }
        }
        None
    })
    .await;
    let Ok(Some(url)) = found else {
        let _ = child.kill().await;
        return Err(TunnelError::Failed(
            "The tunnel gave no address. Try again in a minute.".into(),
        ));
    };
    // cloudflared stops when its log pipe is closed and written to; keep reading.
    tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
    Ok(Tunnel { child, url })
}

/// Whether a program is on the `PATH`.
pub fn installed(program: &str) -> bool {
    if program.contains(std::path::MAIN_SEPARATOR) {
        return Path::new(program).is_file();
    }
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths)
        .any(|dir| dir.join(program).is_file() || dir.join(format!("{program}.exe")).is_file())
}

// ---------- QR codes

/// A QR code as an SVG, black on white with a quiet border, sized by its
/// container. `None` when the text is too long for one.
pub fn qr_svg(text: &str) -> Option<String> {
    use std::fmt::Write as _;
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let side = code.width();
    let colors = code.to_colors();
    let quiet = 2;
    let total = side + 2 * quiet;
    let mut path = String::new();
    for y in 0..side {
        let mut x = 0;
        while x < side {
            if colors[y * side + x] == qrcode::Color::Dark {
                let from = x;
                while x < side && colors[y * side + x] == qrcode::Color::Dark {
                    x += 1;
                }
                let _ = write!(
                    path,
                    "M{} {}h{}v1h-{}z",
                    from + quiet,
                    y + quiet,
                    x - from,
                    x - from
                );
            } else {
                x += 1;
            }
        }
    }
    Some(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {total} {total}\" \
         shape-rendering=\"crispEdges\" role=\"img\" aria-label=\"QR code\">\
         <rect width=\"{total}\" height=\"{total}\" fill=\"#fff\"/><path d=\"{path}\" fill=\"#000\"/></svg>"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("yaplite-extras-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn finds_the_tunnels_address_in_the_log() {
        let line = "2026-12-05T10:00:00Z INF |  https://quiet-river-1234.trycloudflare.com  |";
        assert_eq!(
            tunnel_url(line).as_deref(),
            Some("https://quiet-river-1234.trycloudflare.com")
        );
        assert_eq!(
            tunnel_url("INF visit https://www.cloudflare.com/developer-terms"),
            None
        );
        assert_eq!(
            tunnel_url("https://api.trycloudflare.com/tunnel"),
            Some("https://api.trycloudflare.com".into())
        );
        assert_eq!(tunnel_url("nothing here"), None);
    }

    #[test]
    fn the_custom_stylesheet_is_written_read_and_cleared() {
        let dir = temp("css");
        let at = Where {
            data_dir: Some(dir.clone()),
            ..Where::default()
        };
        assert!(css_read(&at).is_none());
        css_write(&at, "body { color: red }").unwrap();
        let (text, name) = css_read(&at).unwrap();
        assert!(text.contains("color: red") && name.len() == 12);
        assert_eq!(css_own(&at), "body { color: red }");
        css_write(&at, "body { color: blue }").unwrap();
        assert_ne!(css_read(&at).unwrap().1, name);
        assert!(css_write(&at, &"a".repeat(CSS_MAX + 1)).is_err());
        css_write(&at, "  \n").unwrap();
        assert!(css_read(&at).is_none());
        // A file by hand next to the config is read too.
        let by_hand = temp("css-config");
        fs::create_dir_all(&by_hand).unwrap();
        fs::write(by_hand.join("custom.css"), "a { b: c }").unwrap();
        let at = Where {
            config_dir: Some(by_hand.clone()),
            data_dir: Some(dir.clone()),
            ..Where::default()
        };
        assert!(css_read(&at).unwrap().0.contains("a { b: c }"));
        let _ = fs::remove_dir_all(dir);
        let _ = fs::remove_dir_all(by_hand);
    }

    #[cfg(unix)]
    #[test]
    fn the_token_is_kept_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp("token");
        let file = token_save(&dir, "abc.def.ghi").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "abc.def.ghi");
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        token_save(&dir, "second").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "second");
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_qr_code_is_a_small_svg() {
        let svg = qr_svg("https://example.trycloudflare.com/login?key=0123456789abcdef").unwrap();
        assert!(svg.starts_with("<svg") && svg.ends_with("</svg>"));
        assert!(svg.len() < 8000, "{}", svg.len());
        assert!(!svg.contains("<script") && !svg.contains("style"));
        assert!(qr_svg(&"x".repeat(10_000)).is_none());
    }
}
