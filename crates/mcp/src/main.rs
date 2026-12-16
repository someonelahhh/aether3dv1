//! Headless Aether3D MCP server.  `aether3d-mcp stdio`  or  `aether3d-mcp http [127.0.0.1:7878]`
use aether3d_core::Document;
use aether3d_mcp::{serve_http, serve_stdio, Server};
use std::sync::{Arc, Mutex};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let root = std::env::var("AETHER3D_DIR").unwrap_or_else(|_| "aether3d_files".into());
    let srv = Server::new(Arc::new(Mutex::new(Document::new())), root.into());
    srv.set_token(std::env::var("AETHER3D_TOKEN").ok());
    if a.get(1).map(String::as_str) == Some("http") {
        let addr = a.get(2).map(String::as_str).unwrap_or("127.0.0.1:7878").parse().expect("bad address");
        eprintln!("aether3d MCP listening on http://{addr}/mcp");
        if let Err(e) = serve_http(srv, addr) { eprintln!("error: {e}"); std::process::exit(1); }
    } else {
        serve_stdio(&srv);
    }
}
