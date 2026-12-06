//! Where the Discord login comes from. It is read, never written, and never
//! printed, logged or sent to the page.

use std::{fs, path::Path};

use anyhow::{Context, Result, bail};

use crate::config::TokenSource;

/// The token from where the config says. `YAPLITE_TOKEN` is taken out of
/// the environment once read, so nothing started later inherits it; the
/// caller must still be on its only thread.
pub fn resolve(source: &TokenSource) -> Result<String> {
    match source {
        TokenSource::Env => {
            // YAPTEXT_TOKEN is the name from before the rename.
            let name = if std::env::var_os("YAPLITE_TOKEN").is_some() {
                "YAPLITE_TOKEN"
            } else {
                "YAPTEXT_TOKEN"
            };
            let text = std::env::var(name).with_context(|| format!("{name} is not text"))?;
            // SAFETY: called before the runtime starts, on the only thread.
            unsafe {
                std::env::remove_var("YAPLITE_TOKEN");
                std::env::remove_var("YAPTEXT_TOKEN");
            }
            yapfast_discord::token::clean(&text)
        }
        TokenSource::File(path) | TokenSource::Credential(path) => from_file(path),
        TokenSource::Yapfast => yapfast_discord::token::load()
            .context("no login in Yapfast's keyring: sign in with Yapfast on this machine first"),
        TokenSource::Missing if yapfast_discord::client::test_server().is_some() => {
            Ok(yapfast_discord::client::TEST_TOKEN.to_owned())
        }
        TokenSource::Missing => bail!(
            "no Discord token: put yours in a file only you can read (chmod 600) and set \
             token_file in the config or YAPLITE_TOKEN_FILE; see the README"
        ),
    }
}

/// A token file must be readable by its owner alone.
pub fn from_file(path: &Path) -> Result<String> {
    let open = crate::perm::open_mode(path)
        .with_context(|| format!("cannot read the token file {}", path.display()))?;
    if let Some(mode) = open {
        bail!(
            "the token file {} is readable by others (mode {:o}); run chmod 600 on it",
            path.display(),
            mode
        );
    }
    let text = fs::read_to_string(path)
        .with_context(|| format!("cannot read the token file {}", path.display()))?;
    yapfast_discord::token::clean(&text)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("yaplite-test-{}-{name}", std::process::id()));
        let _ = fs::remove_file(&dir);
        dir
    }

    #[test]
    fn reads_a_private_file_and_trims_it() {
        let path = temp("private");
        fs::write(&path, "  abc.def.ghi\n").unwrap();
        #[cfg(unix)]
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(from_file(&path).unwrap(), "abc.def.ghi");
        fs::remove_file(&path).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_file_others_can_read() {
        let path = temp("open");
        fs::write(&path, "abc.def.ghi").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        let error = from_file(&path).unwrap_err().to_string();
        assert!(error.contains("chmod 600"), "{error}");
        assert!(
            !error.contains("abc.def.ghi"),
            "the error never shows the token"
        );
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn refuses_an_empty_file() {
        let path = temp("empty");
        fs::write(&path, "\n").unwrap();
        #[cfg(unix)]
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(from_file(&path).is_err());
        fs::remove_file(&path).unwrap();
    }
}
