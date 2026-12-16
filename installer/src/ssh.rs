// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The SSH connection to the MPC (Developer mode), as a blocking `Remote`. User root. Tries no
//! password first, then an empty one, then the one the player typed, by password and by
//! keyboard-interactive. The MPC's host key is remembered on first use; a different key later
//! stops the connection (another device answering as the MPC).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client::{self, AuthResult, KeyboardInteractiveAuthResponse};
use russh::keys::{HashAlg, PublicKeyOrCertificate};
use russh::ChannelMsg;

use crate::steps::Remote;

pub enum ConnectError {
    /// The MPC wants a password (or another one).
    NeedPassword,
    Other(String),
}

struct Handler {
    host: String,
    known: PathBuf,
    refused: Arc<Mutex<Option<String>>>,
}

/// The remembered key of `host` in `text` ("host fingerprint" lines).
pub fn known_key(text: &str, host: &str) -> Option<String> {
    text.lines().find_map(|l| l.split_once(' ').filter(|(h, _)| *h == host).map(|(_, k)| k.trim().to_string()))
}

/// Appends `host fp\n` to `text`, inserting a newline first if `text` is non-empty and has none.
pub fn append_known_key(text: &str, host: &str, fp: &str) -> String {
    let sep = if text.is_empty() || text.ends_with('\n') { "" } else { "\n" };
    format!("{text}{sep}{host} {fp}\n")
}

impl client::Handler for Handler {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        // The MPC answers with a plain host key; a certificate is not something it sends.
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            *self.refused.lock().unwrap() = Some(format!("{} answered with a host certificate, not the MPC's own key.", self.host));
            return Ok(false);
        };
        let fp = key.fingerprint(HashAlg::Sha256).to_string();
        let text = std::fs::read_to_string(&self.known).unwrap_or_default();
        match known_key(&text, &self.host) {
            Some(k) if k == fp => Ok(true),
            Some(_) => {
                *self.refused.lock().unwrap() = Some(format!(
                    "{} answered with another key than last time. If you reset the MPC, remove its line from {} and try again.",
                    self.host,
                    self.known.display()
                ));
                Ok(false)
            }
            None => {
                if let Some(d) = self.known.parent() {
                    let _ = std::fs::create_dir_all(d);
                }
                let _ = std::fs::write(&self.known, append_known_key(&text, &self.host, &fp));
                Ok(true)
            }
        }
    }
}

/// Where the installer keeps what it remembers: the MPC's host key.
pub fn config_dir() -> PathBuf {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    };
    base.unwrap_or_else(std::env::temp_dir).join("Live OS Installer")
}

pub struct Ssh {
    rt: tokio::runtime::Runtime,
    session: client::Handle<Handler>,
}

async fn password(s: &mut client::Handle<Handler>, pw: &str) -> Result<bool, russh::Error> {
    if matches!(s.authenticate_password("root", pw).await?, AuthResult::Success) {
        return Ok(true);
    }
    let mut r = s.authenticate_keyboard_interactive_start("root", None).await?;
    for _ in 0..3 {
        match r {
            KeyboardInteractiveAuthResponse::Success => return Ok(true),
            KeyboardInteractiveAuthResponse::Failure { .. } => return Ok(false),
            KeyboardInteractiveAuthResponse::InfoRequest { ref prompts, .. } => {
                let answers = prompts.iter().map(|_| pw.to_string()).collect();
                r = s.authenticate_keyboard_interactive_respond(answers).await?;
            }
        }
    }
    Ok(false)
}

impl Ssh {
    pub fn connect(host: &str, pw: Option<&str>) -> Result<Ssh, ConnectError> {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().map_err(|e| ConnectError::Other(e.to_string()))?;
        let refused = Arc::new(Mutex::new(None));
        let handler = Handler { host: host.to_string(), known: config_dir().join("known_hosts"), refused: refused.clone() };
        let config = Arc::new(client::Config { inactivity_timeout: Some(Duration::from_secs(600)), ..Default::default() });
        let session = rt.block_on(async {
            let connect = client::connect(config, (host, 22), handler);
            let mut s = match tokio::time::timeout(Duration::from_secs(12), connect).await {
                Err(_) => return Err(ConnectError::Other(format!("{host} does not answer. Is the MPC on, on the same Wi-Fi, and in Developer mode?"))),
                Ok(Err(e)) => {
                    let why = refused.lock().unwrap().take();
                    return Err(ConnectError::Other(why.unwrap_or_else(|| match e {
                        russh::Error::IO(io) => format!("Cannot reach {host} ({io}). Is the MPC on, on the same Wi-Fi, and in Developer mode?"),
                        e => format!("Cannot connect to {host} ({e})."),
                    })));
                }
                Ok(Ok(s)) => s,
            };
            let ok = async {
                if matches!(s.authenticate_none("root").await?, AuthResult::Success) {
                    return Ok::<bool, russh::Error>(true);
                }
                password(&mut s, pw.unwrap_or("")).await
            };
            match ok.await {
                Ok(true) => Ok(s),
                Ok(false) => Err(ConnectError::NeedPassword),
                Err(e) => Err(ConnectError::Other(format!("Signing in to the MPC failed ({e})."))),
            }
        })?;
        Ok(Ssh { rt, session })
    }
}

impl Remote for Ssh {
    fn run(&mut self, cmd: &str, stdin: Option<&[u8]>, out: &mut dyn FnMut(&str)) -> Result<i32, String> {
        let session = &self.session;
        self.rt.block_on(async {
            let ch = session.channel_open_session().await.map_err(|e| format!("The connection to the MPC broke ({e})."))?;
            ch.exec(true, cmd).await.map_err(|e| e.to_string())?;
            // Written while the answers are read: writing all of stdin first stalled big copies
            // (~10 MB of a 20 MB package), the channel's own messages piling up unread.
            let (mut ch, tx) = ch.split();
            let data = stdin.map(<[u8]>::to_vec);
            let writer = tokio::spawn(async move {
                if let Some(data) = data {
                    tx.data(&data[..]).await.map_err(|e| format!("Copying broke off ({e})."))?;
                }
                tx.eof().await.map_err(|e| e.to_string())
            });
            let (mut code, mut pending) = (None, String::new());
            let mut take = |bytes: &[u8], pending: &mut String| {
                pending.push_str(&String::from_utf8_lossy(bytes));
                while let Some(i) = pending.find('\n') {
                    let line: String = pending.drain(..=i).collect();
                    out(line.trim_end());
                }
            };
            while let Some(msg) = ch.wait().await {
                match msg {
                    ChannelMsg::Data { data } => take(&data, &mut pending),
                    ChannelMsg::ExtendedData { data, .. } => take(&data, &mut pending),
                    ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status as i32),
                    _ => {}
                }
            }
            if !pending.trim().is_empty() {
                out(pending.trim_end());
            }
            // The command ended: a writer still waiting has nobody to write to (say, the copy's
            // `cat` failed); the exit status says what happened.
            if writer.is_finished() {
                writer.await.map_err(|e| e.to_string())??;
            } else {
                writer.abort();
                if code == Some(0) {
                    return Err("The MPC stopped reading before the copy was complete.".into());
                }
            }
            code.ok_or_else(|| "The MPC ended the command without an answer.".to_string())
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_known_key_is_found_by_host() {
        let t = "mpc-key-37.local SHA256:abc\n10.0.0.4 SHA256:def\n";
        assert_eq!(super::known_key(t, "10.0.0.4").as_deref(), Some("SHA256:def"));
        assert_eq!(super::known_key(t, "other"), None);
    }

    #[test]
    fn append_known_key_separates_when_trailing_newline_is_missing() {
        let without_nl = "mpc-key-37.local SHA256:abc";
        let updated = super::append_known_key(without_nl, "10.0.0.4", "SHA256:def");
        assert_eq!(updated, "mpc-key-37.local SHA256:abc\n10.0.0.4 SHA256:def\n");
        assert_eq!(super::known_key(&updated, "mpc-key-37.local").as_deref(), Some("SHA256:abc"));
        assert_eq!(super::known_key(&updated, "10.0.0.4").as_deref(), Some("SHA256:def"));

        let with_nl = "mpc-key-37.local SHA256:abc\n";
        assert_eq!(super::append_known_key(with_nl, "10.0.0.4", "SHA256:def"), "mpc-key-37.local SHA256:abc\n10.0.0.4 SHA256:def\n");

        assert_eq!(super::append_known_key("", "mpc-key-37.local", "SHA256:abc"), "mpc-key-37.local SHA256:abc\n");
    }
}

/// Against a real sshd: LIVEOS_TEST_SSH=host LIVEOS_TEST_SSH_PW=password cargo test -- --ignored
#[cfg(test)]
mod live {
    use super::*;

    #[test]
    #[ignore]
    fn connects_runs_and_feeds_stdin() {
        let host = std::env::var("LIVEOS_TEST_SSH").unwrap();
        let pw = std::env::var("LIVEOS_TEST_SSH_PW").ok();
        if pw.is_some() {
            assert!(matches!(Ssh::connect(&host, None), Err(ConnectError::NeedPassword)));
        }
        let Ok(mut s) = Ssh::connect(&host, pw.as_deref()) else { panic!("connect") };
        let mut lines = Vec::new();
        assert_eq!(s.run("echo one; echo two >&2; exit 3", None, &mut |l| lines.push(l.to_string())).unwrap(), 3);
        assert_eq!(lines, ["one", "two"]);
        // Bigger than a package (~20 MB): a copy that writes before it reads stalled at ~10 MB.
        let data: Vec<u8> = (0..30_000_000u32).map(|i| (i % 251) as u8).collect();
        let mut out = Vec::new();
        assert_eq!(s.run("wc -c", Some(&data), &mut |l| out.push(l.trim().to_string())).unwrap(), 0);
        assert_eq!(out, ["30000000"]);
    }
}
