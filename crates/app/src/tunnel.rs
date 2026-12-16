//! Public HTTPS link to the local MCP server through a Cloudflare Quick Tunnel.
use std::{
    io::{BufRead, BufReader, Read},
    process::{Child, Command, Stdio},
    sync::{mpsc::{self, Sender}, Arc, Mutex},
    thread,
};

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Off,
    Connecting,
    Online(String),
    Error(String),
}

pub struct Tunnel {
    pub status: Arc<Mutex<Status>>,
    child: Option<Arc<Mutex<Child>>>,
}

impl Default for Tunnel {
    fn default() -> Self {
        Self {
            status: Arc::new(Mutex::new(Status::Off)),
            child: None,
        }
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.stop();
    }
}

fn cloudflare_url(line: &str) -> Option<String> {
    line.split_whitespace()
        .map(|part| part.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '.' && c != '-' && c != ':'))
        .find(|part| part.starts_with("https://") && part.ends_with(".trycloudflare.com"))
        .map(str::to_string)
}

fn forward_lines<R: Read + Send + 'static>(stream: R, sender: Sender<String>) {
    thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => if sender.send(line.trim().to_string()).is_err() { return; },
            }
        }
        let _ = sender.send(String::new());
    });
}

fn friendly(e: &str) -> String {
    if e.contains("cloudflared executable not found") {
        "cloudflared is not installed or is not on PATH. Install it, then restart the link.".into()
    } else {
        format!("Cloudflare tunnel stopped: {e}")
    }
}

impl Tunnel {
    pub fn status(&self) -> Status {
        self.status.lock().map(|s| s.clone()).unwrap_or(Status::Off)
    }

    /// Starts a free, temporary Cloudflare URL. `cloudflared` must be installed on PATH.
    pub fn start(&mut self, local_port: u16, link: Arc<Mutex<Option<String>>>) {
        self.stop();
        if let Ok(mut s) = self.status.lock() {
            *s = Status::Connecting;
        }
        let status = self.status.clone();
        let target = format!("http://127.0.0.1:{local_port}");
        let mut child = match Command::new("cloudflared")
            .args([
                "tunnel",
                "--no-autoupdate",
                "--url",
                &target,
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(e) => {
                if let Ok(mut s) = status.lock() {
                    *s = Status::Error(friendly(&format!(
                        "cloudflared executable not found: {e}"
                    )));
                }
                return;
            }
        };
        let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
            if let Ok(mut s) = status.lock() {
                *s = Status::Error("Could not read cloudflared output.".into());
            }
            return;
        };
        let child = Arc::new(Mutex::new(child));
        self.child = Some(child.clone());
        thread::spawn(move || {
            let (tx, rx) = mpsc::channel();
            forward_lines(stdout, tx.clone());
            forward_lines(stderr, tx.clone());
            drop(tx);
            let mut online = false;
            let mut closed = 0;
            let mut recent_output = Vec::new();
            while closed < 2 {
                let Ok(line) = rx.recv() else { break };
                if line.is_empty() {
                    closed += 1;
                } else {
                    recent_output.push(line.clone());
                    if recent_output.len() > 5 {
                        recent_output.remove(0);
                    }
                    if let Some(url) = cloudflare_url(&line) {
                        if let Ok(mut l) = link.lock() {
                            *l = Some(url.clone());
                        }
                        if let Ok(mut s) = status.lock() {
                            *s = Status::Online(url);
                        }
                        online = true;
                    }
                }
            }

            if let Ok(mut child) = child.lock() {
                let _ = child.wait();
            }
            if let Ok(mut l) = link.lock() {
                *l = None;
            }
            if let Ok(mut s) = status.lock() {
                if *s != Status::Off {
                    *s = Status::Error(if online {
                        "The Cloudflare tunnel process exited.".into()
                    } else {
                        let details = recent_output.join(" ").chars().take(400).collect::<String>();
                        if details.is_empty() {
                            "cloudflared exited before providing a public URL.".into()
                        } else {
                            format!("cloudflared exited before providing a public URL: {details}")
                        }
                    });
                }
            }
        });
    }

    pub fn stop(&mut self) {
        if let Some(child) = self.child.take() {
            if let Ok(mut child) = child.lock() {
                let _ = child.kill();
            }
        }
        if let Ok(mut s) = self.status.lock() {
            *s = Status::Off;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_quick_tunnel_url() {
        assert_eq!(
            super::cloudflare_url("Visit it at: https://quiet-shape.trycloudflare.com"),
            Some("https://quiet-shape.trycloudflare.com".into())
        );
        assert_eq!(super::cloudflare_url("no URL yet"), None);
    }

    #[test]
    fn explains_missing_cloudflared() {
        assert!(super::friendly("cloudflared executable not found").contains("not installed"));
    }
}
