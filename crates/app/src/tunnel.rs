//! Public HTTPS access to the local MCP server through localhost.run's free SSH tunnel.
use russh::{
    client::{self, Handler},
    keys::{HashAlg, PublicKey},
    Channel, Error,
};
use std::{
    future::Future,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::io::copy_bidirectional;

const HOST: &str = "localhost.run";
const HOST_KEYS: [&str; 2] = [
    "SHA256:pG6qrBxubYfWa1Zadu/V0NUgjEDiBds/7e2xzte/QNM",
    "SHA256:FV8IMJ4IYjYUTnd6on7PqbRjaZf4c1EhhEBgeUdE94I",
];

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Off,
    Connecting,
    Online(String),
    Error(String),
}

pub struct Tunnel {
    pub status: Arc<Mutex<Status>>,
    stop: Option<Arc<AtomicBool>>,
}

impl Default for Tunnel {
    fn default() -> Self {
        Self {
            status: Arc::new(Mutex::new(Status::Off)),
            stop: None,
        }
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Clone)]
struct TunnelHandler {
    local_port: u16,
    status: Arc<Mutex<Status>>,
    link: Arc<Mutex<Option<String>>>,
    stop: Arc<AtomicBool>,
}

impl TunnelHandler {
    fn set_online(&self, url: String) {
        if self.stop.load(Ordering::Relaxed) {
            return;
        }
        if let Ok(mut link) = self.link.lock() {
            *link = Some(url.clone());
        }
        if let Ok(mut status) = self.status.lock() {
            *status = Status::Online(url);
        }
    }
}

impl Handler for TunnelHandler {
    type Error = Error;

    fn auth_banner(
        &mut self,
        banner: &str,
        _session: &mut client::Session,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send {
        if let Some(url) = public_url(banner) {
            self.set_online(url);
        }
        async { Ok(()) }
    }

    fn check_server_key(
        &mut self,
        key: &PublicKey,
    ) -> impl Future<Output = Result<bool, Self::Error>> + Send {
        let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
        let is_pinned = HOST_KEYS.contains(&fingerprint.as_str());
        async move { Ok(is_pinned) }
    }

    fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<russh::client::Msg>,
        _connected_address: &str,
        _connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        _session: &mut client::Session,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send {
        let port = self.local_port;
        async move {
            tokio::spawn(async move {
                let Ok(mut local) = tokio::net::TcpStream::connect(("127.0.0.1", port)).await
                else {
                    return;
                };
                let mut remote = channel.into_stream();
                let _ = copy_bidirectional(&mut remote, &mut local).await;
            });
            Ok(())
        }
    }
}

fn public_url(text: &str) -> Option<String> {
    text.split_whitespace()
        .map(|part| {
            part.trim_matches(|c: char| {
                !c.is_ascii_alphanumeric() && !matches!(c, '.' | '-' | ':' | '/' | '_')
            })
        })
        .find(|part| {
            part.starts_with("https://")
                && part.strip_prefix("https://").is_some_and(|host| {
                    host.ends_with(".lhr.life") || host.ends_with(".localhost.run")
                })
        })
        .map(str::to_string)
}

fn update_error(
    status: &Arc<Mutex<Status>>,
    stop: &AtomicBool,
    link: &Arc<Mutex<Option<String>>>,
    message: String,
) {
    if !stop.load(Ordering::Relaxed) {
        if let Ok(mut link) = link.lock() {
            *link = None;
        }
        if let Ok(mut status) = status.lock() {
            *status = Status::Error(message);
        }
    }
}

async fn run_tunnel(
    local_port: u16,
    status: Arc<Mutex<Status>>,
    link: Arc<Mutex<Option<String>>>,
    stop: Arc<AtomicBool>,
) {
    let config = Arc::new(client::Config {
        keepalive_interval: Some(Duration::from_secs(20)),
        keepalive_max: 3,
        inactivity_timeout: Some(Duration::from_secs(60)),
        ..Default::default()
    });
    let handler = TunnelHandler {
        local_port,
        status: status.clone(),
        link: link.clone(),
        stop: stop.clone(),
    };
    let connection = tokio::time::timeout(
        Duration::from_secs(20),
        client::connect(config, (HOST, 22), handler),
    )
    .await;
    let mut session = match connection {
        Ok(Ok(session)) => session,
        Ok(Err(error)) => {
            update_error(
                &status,
                &stop,
                &link,
                format!(
                    "SSH connection failed (network, service, or host-key verification): {error}"
                ),
            );
            return;
        }
        Err(_) => {
            update_error(
                &status,
                &stop,
                &link,
                format!("Timed out connecting to {HOST}."),
            );
            return;
        }
    };

    match tokio::time::timeout(Duration::from_secs(15), session.authenticate_none("nokey")).await {
        Ok(Ok(result)) if result.success() => {}
        Ok(Ok(_)) => {
            update_error(
                &status,
                &stop,
                &link,
                format!("{HOST} did not allow password-free tunnel access."),
            );
            return;
        }
        Ok(Err(error)) => {
            update_error(
                &status,
                &stop,
                &link,
                format!("SSH authentication failed: {error}"),
            );
            return;
        }
        Err(_) => {
            update_error(
                &status,
                &stop,
                &link,
                "SSH authentication timed out.".into(),
            );
            return;
        }
    }

    match tokio::time::timeout(
        Duration::from_secs(15),
        session.tcpip_forward("localhost", 80),
    )
    .await
    {
        Ok(Ok(_)) => {}
        Ok(Err(error)) => {
            update_error(
                &status,
                &stop,
                &link,
                format!("Could not request an HTTPS tunnel: {error}"),
            );
            return;
        }
        Err(_) => {
            update_error(
                &status,
                &stop,
                &link,
                "The HTTPS tunnel request timed out.".into(),
            );
            return;
        }
    }

    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if session.is_closed() {
            update_error(&status, &stop, &link, "The SSH tunnel disconnected.".into());
            return;
        }
        if matches!(status.lock().map(|s| s.clone()), Ok(Status::Online(_))) {
            tokio::time::sleep(Duration::from_millis(250)).await;
            continue;
        } else if tokio::time::Instant::now() >= deadline {
            update_error(
                &status,
                &stop,
                &link,
                format!("{HOST} did not provide a public HTTPS address."),
            );
            return;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

impl Tunnel {
    pub fn status(&self) -> Status {
        self.status.lock().map(|s| s.clone()).unwrap_or(Status::Off)
    }

    /// Starts a temporary HTTPS URL without an external executable or account.
    pub fn start(&mut self, local_port: u16, link: Arc<Mutex<Option<String>>>) {
        self.stop();
        if let Ok(mut status) = self.status.lock() {
            *status = Status::Connecting;
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = Some(stop.clone());
        let status = self.status.clone();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build();
            match runtime {
                Ok(runtime) => runtime.block_on(run_tunnel(
                    local_port,
                    status.clone(),
                    link.clone(),
                    stop.clone(),
                )),
                Err(error) => update_error(
                    &status,
                    &stop,
                    &link,
                    format!("Could not start tunnel runtime: {error}"),
                ),
            }
        });
    }

    pub fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
        if let Ok(mut status) = self.status.lock() {
            *status = Status::Off;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_the_documented_ed25519_host_key() {
        let key = PublicKey::from_openssh(
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILVqOuSMnyeGDVO1lG6EaG5In/dXABCchhmHKkuRU2s9",
        )
        .unwrap();
        assert_eq!(key.fingerprint(HashAlg::Sha256).to_string(), HOST_KEYS[0]);
    }

    #[test]
    fn finds_only_https_localhost_run_addresses() {
        assert_eq!(
            public_url("Forwarding HTTP traffic from https://quiet-shape.lhr.life"),
            Some("https://quiet-shape.lhr.life".into())
        );
        assert_eq!(public_url("https://untrusted.example/mcp"), None);
        assert_eq!(public_url("no URL yet"), None);
    }
}
