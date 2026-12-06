use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use yapfast_discord::service::Discord;
use yaplite::{
    app, auth,
    config::{self, Config, TokenSource},
    extras::Where,
    images, setup, token,
};

const USAGE: &str = "yaplite: a small, fast, text-only Discord web client you host yourself

usage: yaplite [--config FILE] [COMMAND]

commands:
  serve       serve the page (the default); --open opens it in your browser
  login-url   print the login address, which holds the secret: open it once per browser
  config      print the settings in use (never the token or the secret)
  help        this

The config file is FILE, else $YAPLITE_CONFIG, else ~/.config/yaplite/config.toml
when it exists; see yaplite.example.toml. Environment variables beat the file:
  YAPLITE_LISTEN       address and port to bind (default 127.0.0.1:8095)
  YAPLITE_PORT         only the port
  YAPLITE_PUBLIC_URL   where people open it, e.g. https://text.example.com
  YAPLITE_ORIGINS      more origins that may use it, comma separated
  YAPLITE_DATA_DIR     where the secret is kept (default ~/.config/yaplite)
  YAPLITE_SECRET_FILE  the gate's secret (default DATA_DIR/secret, made on first run)
  YAPLITE_TOKEN_FILE   a file (chmod 600) holding your Discord token
  YAPLITE_TOKEN        the token itself (read once, then taken out of the environment)
With none of these set (and none saved in DATA_DIR/token), the first start opens
a setup page in your browser and links your account by QR code.
  YAPLITE_LOG          error, warn, info (default), debug. RUST_LOG is ignored,
                       so the token cannot end up in a log

yaplite used to be called yaptext. The old YAPTEXT_* variables and the old
~/.config/yaptext folder are still used when the new ones are not set.";

/// What Yapfast's Discord code does besides messages, which a text client
/// leaves to Yapfast: it looks for games and answers Rich Presence apps on a
/// local socket, both to show the account as playing something.
const SWITCHES_OFF: [&str; 2] = ["YAPFAST_DISCORD_GAME_DETECTION", "YAPFAST_DISCORD_RPC"];

/// glibc's allocator, as a long-running server with short bursts wants it:
/// big short-lived buffers (a compressed answer, a picture) go straight to
/// the system and back, rather than raising the threshold and staying in a
/// heap, and two arenas serve the runtime's threads rather than one per
/// thread. Measured: 27 MB rather than 43 MB after 60 page loads.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn tune_allocator() {
    // SAFETY: plain settings calls, made before any other thread exists.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024);
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn tune_allocator() {}

fn main() -> Result<()> {
    tune_allocator();
    for name in SWITCHES_OFF {
        // SAFETY: the program has only this thread so far; the runtime starts below.
        unsafe { std::env::set_var(name, "0") };
    }
    let mut named: Option<PathBuf> = None;
    let mut command: Option<String> = None;
    let mut open = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--config" | "-c" => named = Some(args.next().context("--config needs a file")?.into()),
            "--open" => open = true,
            "--help" | "-h" | "help" => {
                println!("{USAGE}");
                return Ok(());
            }
            other if command.is_none() && !other.starts_with('-') => command = Some(arg),
            other => bail!("unknown argument {other:?}; see yaplite help"),
        }
    }
    let config = Config::load(named.as_deref(), &config::process_env)?;

    // RUST_LOG is ignored on purpose: the WebSocket and HTTP libraries log
    // whole frames and headers at trace level, and the gateway's first frame
    // holds the Discord token. Only this program's own level can be raised.
    let filter = tracing_subscriber::EnvFilter::try_new(format!(
        "off,yapfast_discord=warn,yaplite={}",
        config.log
    ))?;
    tracing_subscriber::fmt().with_env_filter(filter).init();
    for note in &config.notes {
        tracing::info!("old name from before yaptext became yaplite: {note}");
    }

    let secret = auth::load_or_create(&config.secret_file)?;
    match command.as_deref() {
        None | Some("serve") => {}
        Some("login-url") => {
            println!("{}/login?key={secret}", config.base_url());
            return Ok(());
        }
        Some("config") => {
            println!("{}", config.describe());
            return Ok(());
        }
        Some(other) => bail!("unknown command {other:?}; see yaplite help"),
    }
    // No login anywhere: the first-run page links the account. (The test
    // server stands in for a login, unless a test asks for the page.)
    let first_run = config.token == TokenSource::Missing
        && (yapfast_discord::client::test_server().is_none()
            || std::env::var_os("YAPLITE_FORCE_SETUP").is_some());
    // Read on this thread, before the runtime starts any other.
    let token = if first_run {
        None
    } else {
        Some(token::resolve(&config.token)?)
    };
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(run(config, secret, token, open))
}

/// What the settings panel needs to know of where things are.
fn places(config: &Config) -> (Where, Vec<String>) {
    let local = match config.listen {
        std::net::SocketAddr::V4(v4) if v4.ip().is_unspecified() => {
            format!("127.0.0.1:{}", v4.port())
        }
        std::net::SocketAddr::V6(v6) if v6.ip().is_unspecified() => format!("[::1]:{}", v6.port()),
        other => other.to_string(),
    };
    let config_dir = config
        .file
        .as_ref()
        .and_then(|file| file.parent())
        .filter(|dir| *dir != config.data_dir)
        .map(PathBuf::from);
    let at = Where {
        data_dir: Some(config.data_dir.clone()),
        config_dir,
        secret_file: Some(config.secret_file.clone()),
        local,
        config_file: config.file.clone(),
        cloudflared: std::env::var("YAPLITE_CLOUDFLARED").unwrap_or_default(),
    };
    let mut args = Vec::new();
    if let Some(file) = &config.file {
        args.push("--config".to_owned());
        args.push(file.display().to_string());
    }
    args.push("serve".to_owned());
    (at, args)
}

async fn run(config: Config, secret: String, token: Option<String>, open: bool) -> Result<()> {
    let auth = auth::Auth::new(&secret, config.origins.clone())?;
    // The TLS provider Yapfast installs, for the connection to Discord.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let (at, exe_args) = places(&config);
    let login = format!("{}/login?key={secret}", config.base_url());
    drop(secret);
    let token = match token {
        Some(token) => {
            if open && !setup::open_browser(&login) {
                eprintln!("yaplite: no browser could be opened; run: yaplite login-url");
            }
            token
        }
        None => {
            let listener = tokio::net::TcpListener::bind(config.listen)
                .await
                .with_context(|| format!("cannot listen on {}", config.listen))?;
            tracing::info!(listen = %config.listen, "no login yet: serving the setup page");
            if std::env::var_os("YAPLITE_NO_BROWSER").is_none() && !setup::open_browser(&login) {
                // Nothing to open it with: the person opens it themselves.
                eprintln!(
                    "yaplite: open this address in your browser to link your account:\n{login}"
                );
            }
            let setup = setup::Setup {
                auth: auth.clone(),
                at: at.clone(),
                exe_args: exe_args.clone(),
            };
            setup::run(listener, setup).await?
        }
    };
    let discord = Discord::start(token)?;
    let listener = tokio::net::TcpListener::bind(config.listen)
        .await
        .with_context(|| format!("cannot listen on {}", config.listen))?;
    if !config.listen.ip().is_loopback() {
        tracing::warn!(
            listen = %config.listen,
            "listening beyond this machine: put it behind HTTPS (a reverse proxy or a tunnel); anyone with the login address reads this account"
        );
    }
    tracing::info!(listen = %config.listen, "serving");
    let pictures = images::Cache::new(config.image_cache);
    let extras = app::Extras {
        #[cfg(feature = "calls")]
        calls: Some(yaplite::calls::Calls::start(discord.clone())),
    };
    axum::serve(
        listener,
        app::router_full(discord, auth, pictures, at, exe_args, extras),
    )
    .with_graceful_shutdown(yaplite::shutdown())
    .await?;
    Ok(())
}
