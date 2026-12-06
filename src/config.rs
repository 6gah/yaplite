//! Settings: one optional TOML file, then environment variables over it, then
//! defaults. Nothing here holds the Discord token or the gate's secret; they
//! stay in their own files (or, for the token, one environment variable).

use std::{
    cell::RefCell,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

/// The port when nothing names one.
pub const PORT: u16 = 8095;
/// The pictures kept in memory, in MB, when nothing says otherwise.
const IMAGE_CACHE_MB: usize = 32;

/// The file as written. Unknown keys are an error, so a typo is not ignored.
#[derive(Deserialize, Default, Debug)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    listen: Option<String>,
    public_url: Option<String>,
    origins: Option<Vec<String>>,
    data_dir: Option<PathBuf>,
    secret_file: Option<PathBuf>,
    token_file: Option<PathBuf>,
    yapfast_login: Option<bool>,
    log: Option<String>,
    image_cache_mb: Option<usize>,
}

/// Where the Discord token is read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenSource {
    /// `YAPLITE_TOKEN`.
    Env,
    /// A file only its owner can read.
    File(PathBuf),
    /// systemd's `LoadCredential=discord-token:...`.
    Credential(PathBuf),
    /// The login Yapfast keeps in this machine's keyring (opt in).
    Yapfast,
    /// Nothing was set.
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub listen: SocketAddr,
    /// Where people open it, such as `https://text.example.com`.
    pub public_url: Option<String>,
    /// Origins that may use the socket and post, the public URL's among them.
    pub origins: Vec<String>,
    pub data_dir: PathBuf,
    pub secret_file: PathBuf,
    pub token: TokenSource,
    pub log: String,
    /// Bytes of pictures kept in memory.
    pub image_cache: usize,
    /// The file that was read, if any.
    pub file: Option<PathBuf>,
    /// Old (pre-rename) names that were used; the caller logs them.
    pub notes: Vec<String>,
}

/// Reads environment variables; a function so the tests can pass their own.
pub type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

pub fn process_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
}

impl Config {
    /// The config file named (`--config` or `YAPLITE_CONFIG`), else
    /// `$XDG_CONFIG_HOME/yaplite/config.toml` when it exists, else the old
    /// `.../yaptext/config.toml` when that exists, else none.
    pub fn load(named: Option<&Path>, env: Env) -> Result<Self> {
        let notes = RefCell::new(Vec::new());
        let legacy = with_legacy(env, &notes);
        let named = named
            .map(Path::to_path_buf)
            .or_else(|| legacy("YAPLITE_CONFIG").map(PathBuf::from));
        let path = match named {
            Some(path) => Some(path),
            None => {
                let home = config_home(&legacy)?;
                let default = home.join("yaplite").join("config.toml");
                let old = home.join("yaptext").join("config.toml");
                if default.exists() {
                    Some(default)
                } else if old.exists() {
                    notes
                        .borrow_mut()
                        .push(format!("using the old config {}", old.display()));
                    Some(old)
                } else {
                    None
                }
            }
        };
        let mut config = match path {
            Some(path) => {
                let text = std::fs::read_to_string(&path)
                    .with_context(|| format!("cannot read the config file {}", path.display()))?;
                Self::parse(&text, Some(&path), env)
                    .with_context(|| format!("in the config file {}", path.display()))?
            }
            None => Self::parse("", None, env)?,
        };
        let mut all = notes.take();
        all.append(&mut config.notes);
        config.notes = all;
        Ok(config)
    }

    /// The settings from a file's text (empty for none) and the environment.
    pub fn parse(text: &str, file: Option<&Path>, env: Env) -> Result<Self> {
        let raw: FileConfig = toml::from_str(text).map_err(|error| {
            // toml's message quotes the line; a config never holds secrets,
            // but say only what and where, to be safe.
            anyhow::anyhow!("{}", error.message())
        })?;
        let notes = RefCell::new(Vec::new());
        let env = with_legacy(env, &notes);
        let env: Env = &env;
        let base = file.and_then(Path::parent).map(Path::to_path_buf);
        let path = |value: PathBuf| expand(&value, base.as_deref(), env);

        let mut listen = match env("YAPLITE_LISTEN").or(raw.listen) {
            Some(text) => parse_listen(&text)?,
            None => SocketAddr::from((Ipv4Addr::LOCALHOST, PORT)),
        };
        if let Some(port) = env("YAPLITE_PORT") {
            listen.set_port(
                port.trim()
                    .parse()
                    .context("YAPLITE_PORT is not a port number")?,
            );
        }

        let public_url = env("YAPLITE_PUBLIC_URL")
            .or(raw.public_url)
            .map(|url| origin_of(&url).with_context(|| format!("public_url {url:?}")))
            .transpose()?;
        let listed = match env("YAPLITE_ORIGINS") {
            Some(text) => text.split(',').map(str::to_owned).collect(),
            None => raw.origins.unwrap_or_default(),
        };
        let mut origins = Vec::new();
        for origin in public_url.iter().cloned().chain(listed) {
            let origin = origin.trim();
            if origin.is_empty() {
                continue;
            }
            let origin = origin_of(origin).with_context(|| format!("origin {origin:?}"))?;
            if !origins.contains(&origin) {
                origins.push(origin);
            }
        }

        let data_dir = match env("YAPLITE_DATA_DIR").map(PathBuf::from).or(raw.data_dir) {
            Some(dir) => path(dir)?,
            None => {
                let home = config_home(env)?;
                let new = home.join("yaplite");
                let old = home.join("yaptext");
                if !new.exists() && old.exists() {
                    notes
                        .borrow_mut()
                        .push(format!("using the old data folder {}", old.display()));
                    old
                } else {
                    new
                }
            }
        };
        let secret_file = match env("YAPLITE_SECRET_FILE")
            .map(PathBuf::from)
            .or(raw.secret_file)
        {
            Some(file) => path(file)?,
            None => data_dir.join("secret"),
        };

        let yapfast = match env("YAPLITE_YAPFAST_LOGIN") {
            Some(value) => truthy(&value).context("YAPLITE_YAPFAST_LOGIN is not 0 or 1")?,
            None => raw.yapfast_login.unwrap_or(false),
        };
        let credential = env("CREDENTIALS_DIRECTORY")
            .map(|dir| PathBuf::from(dir).join("discord-token"))
            .filter(|file| file.exists());
        let token = if env("YAPLITE_TOKEN").is_some() {
            TokenSource::Env
        } else if let Some(file) = env("YAPLITE_TOKEN_FILE")
            .map(PathBuf::from)
            .or(raw.token_file)
        {
            TokenSource::File(path(file)?)
        } else if let Some(file) = credential {
            TokenSource::Credential(file)
        } else if yapfast {
            TokenSource::Yapfast
        } else if data_dir.join("token").is_file() {
            // What the first-run page saved.
            TokenSource::File(data_dir.join("token"))
        } else {
            TokenSource::Missing
        };

        let log = env("YAPLITE_LOG")
            .or(raw.log)
            .unwrap_or_else(|| "info".into());
        let log = log.trim().to_owned();
        if !["error", "warn", "info", "debug", "trace"].contains(&log.as_str()) {
            bail!("log is {log:?}: one of error, warn, info, debug, trace");
        }

        let image_cache_mb = match env("YAPLITE_IMAGE_CACHE_MB") {
            Some(text) => text
                .trim()
                .parse()
                .context("YAPLITE_IMAGE_CACHE_MB is not a number")?,
            None => raw.image_cache_mb.unwrap_or(IMAGE_CACHE_MB),
        };
        if image_cache_mb > 4096 {
            bail!("image_cache_mb is {image_cache_mb}: at most 4096");
        }

        Ok(Self {
            listen,
            public_url,
            origins,
            data_dir,
            secret_file,
            token,
            log,
            image_cache: image_cache_mb * 1024 * 1024,
            file: file.map(Path::to_path_buf),
            notes: notes.take(),
        })
    }

    /// The address to open: the public URL, else this machine's.
    pub fn base_url(&self) -> String {
        if let Some(url) = &self.public_url {
            return url.clone();
        }
        let host = match self.listen {
            SocketAddr::V4(v4) if v4.ip().is_unspecified() => {
                SocketAddr::from((Ipv4Addr::LOCALHOST, v4.port()))
            }
            SocketAddr::V6(v6) if v6.ip().is_unspecified() => {
                SocketAddr::from((Ipv4Addr::LOCALHOST, v6.port()))
            }
            other => other,
        };
        format!("http://{host}")
    }

    /// What `yaplite config` prints: everything but secrets, which are
    /// only named by where they come from.
    pub fn describe(&self) -> String {
        let token = match &self.token {
            TokenSource::Env => "the YAPLITE_TOKEN environment variable".to_owned(),
            TokenSource::File(file) => format!("the file {}", file.display()),
            TokenSource::Credential(file) => format!("the systemd credential {}", file.display()),
            TokenSource::Yapfast => "Yapfast's login in this machine's keyring".to_owned(),
            TokenSource::Missing => "NOT SET (see README: token)".to_owned(),
        };
        let file = self
            .file
            .as_ref()
            .map_or("none".to_owned(), |file| file.display().to_string());
        format!(
            "config file   {file}\nlisten        {}\npublic url    {}\norigins       {}\ndata dir      {}\nsecret file   {}\ntoken from    {token}\nlog           {}\nimage cache   {} MB",
            self.listen,
            self.public_url.as_deref().unwrap_or("none"),
            if self.origins.is_empty() {
                "(the request's own host only)".to_owned()
            } else {
                self.origins.join(", ")
            },
            self.data_dir.display(),
            self.secret_file.display(),
            self.log,
            self.image_cache / (1024 * 1024),
        )
    }
}

/// `env`, but a `YAPLITE_X` that is unset falls back to the old `YAPTEXT_X`,
/// and each use of an old name is noted once.
fn with_legacy<'a>(
    env: Env<'a>,
    notes: &'a RefCell<Vec<String>>,
) -> impl Fn(&str) -> Option<String> + 'a {
    move |name: &str| {
        env(name).or_else(|| {
            let rest = name.strip_prefix("YAPLITE_")?;
            let old = format!("YAPTEXT_{rest}");
            let value = env(&old)?;
            let mut notes = notes.borrow_mut();
            let note = format!("{old} is the old name; use {name}");
            if !notes.contains(&note) {
                notes.push(note);
            }
            Some(value)
        })
    }
}

fn config_home(env: Env) -> Result<PathBuf> {
    if let Some(dir) = env("XDG_CONFIG_HOME") {
        return Ok(PathBuf::from(dir));
    }
    // Windows keeps per-user data in %APPDATA%, inside the user's profile.
    if cfg!(windows) {
        if let Some(dir) = env("APPDATA") {
            return Ok(PathBuf::from(dir));
        }
    }
    let home = env("HOME")
        .or_else(|| env("USERPROFILE"))
        .context("HOME is not set; set YAPLITE_DATA_DIR")?;
    Ok(PathBuf::from(home).join(".config"))
}

/// `~/x` from HOME, a relative path from the config file's folder.
fn expand(path: &Path, base: Option<&Path>, env: Env) -> Result<PathBuf> {
    if let Ok(rest) = path.strip_prefix("~") {
        let home = env("HOME")
            .or_else(|| env("USERPROFILE"))
            .context("HOME is not set, so ~ means nothing")?;
        return Ok(PathBuf::from(home).join(rest));
    }
    Ok(match base {
        Some(base) if path.is_relative() => base.join(path),
        _ => path.to_path_buf(),
    })
}

fn parse_listen(text: &str) -> Result<SocketAddr> {
    let text = text.trim();
    if let Some(port) = text.strip_prefix("localhost:") {
        let port = port.parse().context("listen: the port is not a number")?;
        return Ok(SocketAddr::from((Ipv4Addr::LOCALHOST, port)));
    }
    text.parse()
        .with_context(|| format!("listen is {text:?}: an address and port, such as 127.0.0.1:8095"))
}

fn truthy(text: &str) -> Result<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        _ => bail!("not a yes or no"),
    }
}

/// `scheme://host[:port]` of an http(s) address; a path other than `/` is
/// refused, since the page is served from the root.
pub fn origin_of(url: &str) -> Result<String> {
    let url = url.trim();
    let (scheme, rest) = url
        .split_once("://")
        .context("an address starting with https:// or http://")?;
    if scheme != "https" && scheme != "http" {
        bail!("an address starting with https:// or http://");
    }
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    if !path.is_empty() {
        bail!("only a host, no path: yaplite is served from /");
    }
    let plain = !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'[' | b']'));
    if !plain {
        bail!("the host has characters a host cannot have");
    }
    Ok(format!("{scheme}://{}", host.to_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |name: &str| map.get(name).cloned()
    }

    fn parse(text: &str, pairs: &[(&str, &str)]) -> Result<Config> {
        let env = env(&[&[("HOME", "/home/u")], pairs].concat());
        Config::parse(text, Some(Path::new("/etc/yaplite/config.toml")), &env)
    }

    #[test]
    fn defaults_bind_localhost_and_keep_files_in_the_config_folder() {
        let config = parse("", &[]).unwrap();
        assert_eq!(config.listen, "127.0.0.1:8095".parse().unwrap());
        assert_eq!(config.data_dir, PathBuf::from("/home/u/.config/yaplite"));
        assert_eq!(
            config.secret_file,
            PathBuf::from("/home/u/.config/yaplite/secret")
        );
        assert_eq!(config.token, TokenSource::Missing);
        assert!(config.origins.is_empty() && config.public_url.is_none());
        assert_eq!(config.log, "info");
        assert_eq!(config.image_cache, 32 * 1024 * 1024);
        assert_eq!(config.base_url(), "http://127.0.0.1:8095");
    }

    #[test]
    fn a_login_saved_by_the_first_run_page_is_the_last_resort() {
        let dir = std::env::temp_dir().join(format!("yaplite-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let data = dir.to_str().unwrap();
        assert_eq!(
            parse("", &[("YAPLITE_DATA_DIR", data)]).unwrap().token,
            TokenSource::Missing
        );
        std::fs::write(dir.join("token"), "abc").unwrap();
        assert_eq!(
            parse("", &[("YAPLITE_DATA_DIR", data)]).unwrap().token,
            TokenSource::File(dir.join("token"))
        );
        // Anything set on purpose comes first.
        let given = parse("", &[("YAPLITE_DATA_DIR", data), ("YAPLITE_TOKEN", "t")]).unwrap();
        assert_eq!(given.token, TokenSource::Env);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_full_file_is_read() {
        let config = parse(
            r#"
            listen = "0.0.0.0:9000"
            public_url = "https://Text.Example.com/"
            origins = ["https://other.example", "https://text.example.com"]
            data_dir = "state"
            token_file = "~/discord-token"
            log = "debug"
            image_cache_mb = 8
            "#,
            &[],
        )
        .unwrap();
        assert_eq!(config.listen, "0.0.0.0:9000".parse().unwrap());
        assert_eq!(
            config.public_url.as_deref(),
            Some("https://text.example.com")
        );
        assert_eq!(
            config.origins,
            ["https://text.example.com", "https://other.example"],
            "the public URL is an origin, once"
        );
        assert_eq!(
            config.data_dir,
            PathBuf::from("/etc/yaplite/state"),
            "relative to the file"
        );
        assert_eq!(
            config.secret_file,
            PathBuf::from("/etc/yaplite/state/secret")
        );
        assert_eq!(
            config.token,
            TokenSource::File(PathBuf::from("/home/u/discord-token"))
        );
        assert_eq!(config.log, "debug");
        assert_eq!(config.image_cache, 8 * 1024 * 1024);
        assert_eq!(config.base_url(), "https://text.example.com");
    }

    #[test]
    fn the_environment_wins_over_the_file() {
        let file = r#"listen = "127.0.0.1:9000"
token_file = "/a"
origins = ["https://a.example"]"#;
        let config = parse(
            file,
            &[
                ("YAPLITE_PORT", "18195"),
                ("YAPLITE_TOKEN_FILE", "/b"),
                ("YAPLITE_ORIGINS", "https://b.example, https://c.example/"),
                ("YAPLITE_DATA_DIR", "/data"),
            ],
        )
        .unwrap();
        assert_eq!(config.listen, "127.0.0.1:18195".parse().unwrap());
        assert_eq!(config.token, TokenSource::File("/b".into()));
        assert_eq!(config.origins, ["https://b.example", "https://c.example"]);
        assert_eq!(config.secret_file, PathBuf::from("/data/secret"));
        let env_token = parse(file, &[("YAPLITE_TOKEN", "x.y.z")]).unwrap();
        assert_eq!(env_token.token, TokenSource::Env);
        assert!(
            !env_token.describe().contains("x.y.z"),
            "the token is never shown"
        );
    }

    #[test]
    fn the_keyring_is_used_only_when_asked() {
        assert_eq!(
            parse("yapfast_login = true", &[]).unwrap().token,
            TokenSource::Yapfast
        );
        assert_eq!(
            parse("", &[("YAPLITE_YAPFAST_LOGIN", "1")]).unwrap().token,
            TokenSource::Yapfast
        );
        assert_eq!(
            parse("yapfast_login = true", &[("YAPLITE_YAPFAST_LOGIN", "no")])
                .unwrap()
                .token,
            TokenSource::Missing
        );
        assert_eq!(
            parse("yapfast_login = true\ntoken_file = \"/t\"", &[])
                .unwrap()
                .token,
            TokenSource::File("/t".into()),
            "a file comes first"
        );
    }

    #[test]
    fn mistakes_are_errors() {
        for bad in [
            "listen = \"8095\"",
            "listen = \"example.com:80\"",
            "public_url = \"text.example.com\"",
            "public_url = \"https://text.example.com/app\"",
            "public_url = \"ftp://text.example.com\"",
            "origins = [\"https://a b\"]",
            "log = \"loud\"",
            "image_cache_mb = 999999",
            "lisen = \"127.0.0.1:1\"",
            "listen = 8095",
            "not toml at all",
        ] {
            assert!(parse(bad, &[]).is_err(), "{bad}");
        }
        assert!(parse("", &[("YAPLITE_PORT", "http")]).is_err());
        assert!(parse("", &[("YAPLITE_YAPFAST_LOGIN", "maybe")]).is_err());
    }

    #[test]
    fn listen_takes_localhost_and_ipv6() {
        assert_eq!(
            parse("listen = \"localhost:1234\"", &[]).unwrap().listen,
            "127.0.0.1:1234".parse().unwrap()
        );
        let v6 = parse("listen = \"[::]:8095\"", &[]).unwrap();
        assert_eq!(v6.listen, "[::]:8095".parse().unwrap());
        assert_eq!(v6.base_url(), "http://127.0.0.1:8095");
    }

    #[test]
    fn a_systemd_credential_is_found() {
        let dir = std::env::temp_dir().join(format!("yaplite-cred-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("discord-token"), "t").unwrap();
        let config = parse("", &[("CREDENTIALS_DIRECTORY", dir.to_str().unwrap())]).unwrap();
        assert_eq!(
            config.token,
            TokenSource::Credential(dir.join("discord-token"))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_missing_named_file_is_an_error_and_no_file_is_fine() {
        let env = env(&[("HOME", "/nonexistent-home")]);
        assert!(Config::load(Some(Path::new("/nonexistent/yaplite.toml")), &env).is_err());
        let config = Config::load(None, &env).unwrap();
        assert_eq!(config.file, None);
    }

    #[test]
    fn old_env_names_still_work_and_are_noted() {
        let config = parse(
            "",
            &[
                ("YAPTEXT_PORT", "18195"),
                ("YAPTEXT_PUBLIC_URL", "https://old.example"),
                ("YAPTEXT_TOKEN_FILE", "/old-token"),
            ],
        )
        .unwrap();
        assert_eq!(config.listen.port(), 18195);
        assert_eq!(config.public_url.as_deref(), Some("https://old.example"));
        assert_eq!(config.token, TokenSource::File("/old-token".into()));
        assert_eq!(config.notes.len(), 3, "{:?}", config.notes);
        assert!(config.notes.iter().all(|note| note.contains("old name")));
        let env = parse("", &[("YAPTEXT_TOKEN", "x.y.z")]).unwrap();
        assert_eq!(env.token, TokenSource::Env);
    }

    #[test]
    fn a_new_env_name_beats_the_old_one_and_notes_nothing() {
        let config = parse("", &[("YAPLITE_PORT", "18196"), ("YAPTEXT_PORT", "18195")]).unwrap();
        assert_eq!(config.listen.port(), 18196);
        assert!(config.notes.is_empty());
        assert!(parse("", &[]).unwrap().notes.is_empty());
        assert!(parse("", &[("YAPTEXT_PORT", "http")]).is_err());
    }

    fn folders(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("yaplite-cfg-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_old_config_folder_is_used_until_a_new_one_exists() {
        let home = folders("old-folder");
        let old = home.join("yaptext");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("config.toml"), "log = \"debug\"\n").unwrap();
        let xdg = home.to_str().unwrap().to_owned();
        let env = env(&[("XDG_CONFIG_HOME", &xdg), ("HOME", "/home/u")]);
        let config = Config::load(None, &env).unwrap();
        assert_eq!(config.log, "debug");
        assert_eq!(config.data_dir, old);
        assert_eq!(config.secret_file, old.join("secret"));
        assert_eq!(config.notes.len(), 2, "{:?}", config.notes);

        // Once the new folder exists, it wins, config and all.
        let new = home.join("yaplite");
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(new.join("config.toml"), "log = \"warn\"\n").unwrap();
        let config = Config::load(None, &env).unwrap();
        assert_eq!(config.log, "warn");
        assert_eq!(config.data_dir, new);
        assert!(config.notes.is_empty());
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn neither_folder_means_the_new_name() {
        let home = folders("no-folder");
        let xdg = home.to_str().unwrap().to_owned();
        let env = env(&[("XDG_CONFIG_HOME", &xdg), ("HOME", "/home/u")]);
        let config = Config::load(None, &env).unwrap();
        assert_eq!(config.data_dir, home.join("yaplite"));
        assert!(config.file.is_none() && config.notes.is_empty());
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn the_old_config_env_name_names_the_file() {
        let home = folders("old-env-config");
        let file = home.join("c.toml");
        std::fs::write(&file, "log = \"error\"\n").unwrap();
        let path = file.to_str().unwrap().to_owned();
        let env = env(&[("YAPTEXT_CONFIG", &path), ("HOME", "/home/u")]);
        let config = Config::load(None, &env).unwrap();
        assert_eq!(config.log, "error");
        assert!(
            config
                .notes
                .iter()
                .any(|note| note.contains("YAPTEXT_CONFIG"))
        );
        std::fs::remove_dir_all(&home).unwrap();
    }
}
