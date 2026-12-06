//! yaplite: a small, fast, text-only Discord web client you host yourself.
//! One Discord session (Yapfast's own code), one page, a small JSON API and
//! a socket.

pub mod app;
pub mod auth;
pub mod backend;
#[cfg(feature = "calls")]
pub mod calls;
pub mod config;
pub mod extras;
pub mod images;
pub mod lists;
pub mod page;
pub mod panel;
pub mod people;
mod perm;
pub mod render;
pub mod setup;
pub mod token;

#[cfg(test)]
mod testkit;

/// Ends on Ctrl-C or on a stop from systemd or Docker.
pub async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let Ok(mut terminate) = signal(SignalKind::terminate()) else {
            let _ = tokio::signal::ctrl_c().await;
            return;
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}
