fn main() {
    let data = std::path::PathBuf::from(std::env::var("AETHER3D_DIR").unwrap_or_else(|_| "aether3d_files".into()));
    let backend = aether3d_app::start_backend(data.clone(), data.join("workspace"));
    aether3d_app::run(winit::event_loop::EventLoop::new().unwrap(), backend);
}
