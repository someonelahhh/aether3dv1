//! Public HTTPS link to the local MCP server through an ngrok tunnel (runs inside the app, no adb, no extra install).
use ngrok::config::ForwarderBuilder;
use ngrok::prelude::*;
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, PartialEq)]
pub enum Status { Off, Connecting, Online(String), Error(String) }

pub struct Tunnel { pub status: Arc<Mutex<Status>>, rt: Option<tokio::runtime::Runtime> }

impl Default for Tunnel { fn default() -> Self { Self { status: Arc::new(Mutex::new(Status::Off)), rt: None } } }

fn friendly(e: &str) -> String {
    let l = e.to_lowercase();
    if l.contains("auth") || l.contains("authtoken") || l.contains("err_ngrok_105") || l.contains("err_ngrok_107") { "ngrok rejected the authtoken. Copy it again from dashboard.ngrok.com > Your Authtoken.".into() }
    else if l.contains("domain") { format!("Domain problem: {e}") }
    else if l.contains("dns") || l.contains("connect") || l.contains("timed out") || l.contains("network") { format!("Cannot reach ngrok. Check your internet connection. ({e})") }
    else { e.to_string() }
}

impl Tunnel {
    pub fn status(&self) -> Status { self.status.lock().map(|s| s.clone()).unwrap_or(Status::Off) }

    /// Starts forwarding `local_port` to a public https URL. `on_online` receives the public base URL.
    pub fn start(&mut self, authtoken: String, domain: String, local_port: u16, link: Arc<Mutex<Option<String>>>) {
        self.stop();
        if let Ok(mut s) = self.status.lock() { *s = Status::Connecting; }
        let status = self.status.clone();
        let rt = match tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build() {
            Ok(rt) => rt,
            Err(e) => { if let Ok(mut s) = status.lock() { *s = Status::Error(e.to_string()); } return; }
        };
        rt.spawn(async move {
            let res: Result<(), Box<dyn std::error::Error + Send + Sync>> = async {
                let sess = ngrok::Session::builder().authtoken(authtoken.trim()).connect().await?;
                let mut ep = sess.http_endpoint();
                if !domain.trim().is_empty() { ep.domain(domain.trim()); }
                let fwd = ep.listen_and_forward(url::Url::parse(&format!("http://127.0.0.1:{local_port}"))?).await?;
                let url = fwd.url().to_string();
                if let Ok(mut l) = link.lock() { *l = Some(url.clone()); }
                if let Ok(mut s) = status.lock() { *s = Status::Online(url); }
                let _keep = (sess, fwd);
                std::future::pending::<()>().await;
                Ok(())
            }.await;
            if let Err(e) = res {
                if let Ok(mut l) = link.lock() { *l = None; }
                if let Ok(mut s) = status.lock() { *s = Status::Error(friendly(&e.to_string())); }
            }
        });
        self.rt = Some(rt);
    }

    pub fn stop(&mut self) {
        if let Some(rt) = self.rt.take() { rt.shutdown_background(); }
        if let Ok(mut s) = self.status.lock() { *s = Status::Off; }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn errors_are_explained() {
        assert!(super::friendly("authentication failed: ERR_NGROK_105").contains("authtoken"));
        assert!(super::friendly("dns error: failed to lookup").contains("internet"));
    }
}
