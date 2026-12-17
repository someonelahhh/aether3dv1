//! Aether3D viewport (wgpu + winit). Same code runs on desktop and Android.
//! The MCP server edits the shared Document; the renderer re-uploads when `version` changes.
use aether3d_core::{Document, Limits, Mesh, Object};
use aether3d_mcp::{serve_http, Server, Shared};
use glam::{Mat4, Vec2, Vec3};
use ui::UiState;
use std::{collections::{HashMap, HashSet}, hash::{Hash, Hasher}, path::PathBuf, sync::{Arc, Mutex}, time::{Duration, Instant}};
use wgpu::util::DeviceExt;
mod device;
mod edit;
mod gizmo;
mod platform;
mod settings;
mod tunnel;
mod ui;
use winit::{event::*, event_loop::{ControlFlow, EventLoop}, window::{Window, WindowBuilder}};

pub const MCP_PORT: u16 = 7878;

const SHADER: &str = r#"
struct U { vp: mat4x4<f32>, light: vec4<f32> };
@group(0) @binding(0) var<uniform> u: U;
struct VIn { @location(0) p: vec3<f32>, @location(1) n: vec3<f32>, @location(2) c: vec3<f32> };
struct VOut { @builtin(position) pos: vec4<f32>, @location(0) n: vec3<f32>, @location(1) c: vec3<f32> };
@vertex fn vs(v: VIn) -> VOut { var o: VOut; o.pos = u.vp * vec4(v.p, 1.0); o.n = v.n; o.c = v.c; return o; }
@fragment fn fs(v: VOut) -> @location(0) vec4<f32> {
    let l = max(dot(normalize(v.n), normalize(u.light.xyz)), 0.0);
    return vec4(v.c * (0.25 + 0.75 * l), 1.0);
}"#;

const BLIT: &str = r#"
@group(0) @binding(0) var t: texture_2d<f32>;
@group(0) @binding(1) var s: sampler;
struct O { @builtin(position) p: vec4<f32>, @location(0) uv: vec2<f32> };
@vertex fn vs(@builtin(vertex_index) i: u32) -> O {
    var o: O;
    let x = f32((i << 1u) & 2u); let y = f32(i & 2u);
    o.uv = vec2(x, 1.0 - y); o.p = vec4(x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0, 1.0);
    return o;
}
@fragment fn fs(i: O) -> @location(0) vec4<f32> { return textureSample(t, s, i.uv); }"#;

#[repr(C)] #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Vertex { p: [f32; 3], n: [f32; 3], c: [f32; 3] }
#[repr(C)] #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniforms { vp: [[f32; 4]; 4], light: [f32; 4] }

struct Cam { yaw: f32, pitch: f32, dist: f32, target: Vec3 }
impl Cam {
    fn offset(&self) -> Vec3 { Vec3::new(self.yaw.cos() * self.pitch.cos(), self.pitch.sin(), self.yaw.sin() * self.pitch.cos()) * self.dist }
    fn eye(&self) -> Vec3 { self.target + self.offset() }
    /// Projection that frames the scene in the free area (x, y, w, h in pixels) between the toolbar and the bottom panel.
    fn vp(&self, w: f32, h: f32, r: (f32, f32, f32, f32)) -> Mat4 {
        let (rx, ry, rw, rh) = if r.2 > 8.0 && r.3 > 8.0 { r } else { (0.0, 0.0, w, h) };
        let (cx, cy) = ((rx + rw / 2.0) / w * 2.0 - 1.0, 1.0 - (ry + rh / 2.0) / h * 2.0);
        let fit = Mat4::from_translation(Vec3::new(cx, cy, 0.0)) * Mat4::from_scale(Vec3::new(rw / w, rh / h, 1.0));
        fit * Mat4::perspective_rh(0.9, rw / rh, 0.05, 500.0) * Mat4::look_at_rh(self.eye(), self.target, Vec3::Y)
    }
    fn view(&self, w: f32, h: f32, r: (f32, f32, f32, f32)) -> gizmo::View { gizmo::View { vp: self.vp(w, h, r), eye: self.eye(), w, h } }
    fn orbit(&mut self, dx: f64, dy: f64) { self.yaw -= dx as f32 * 0.01; self.pitch = (self.pitch + dy as f32 * 0.01).clamp(-1.5, 1.5); }
    fn zoom(&mut self, f: f32) { self.dist = (self.dist * f).clamp(0.5, 200.0); }
    fn pan(&mut self, dx: f64, dy: f64, viewport_height: f32) {
        let forward = -self.offset().normalize();
        let right = forward.cross(Vec3::Y).normalize_or_zero();
        let up = right.cross(forward).normalize_or_zero();
        let units_per_pixel = 2.0 * self.dist * 0.9_f32.tan() / viewport_height.max(1.0);
        self.target += right * (-dx as f32 * units_per_pixel) + up * (dy as f32 * units_per_pixel);
    }
    fn move_local(&mut self, right: f32, up: f32, forward: f32) {
        self.move_direction(right, up, forward, 1.0);
    }
    fn move_direction(&mut self, right: f32, up: f32, forward: f32, seconds: f32) {
        let direction = -self.offset().normalize();
        let side = direction.cross(Vec3::Y).normalize_or_zero();
        let vertical = side.cross(direction).normalize_or_zero();
        let length = (right * right + up * up + forward * forward).sqrt().max(1.0);
        let speed = (self.dist * 0.8).max(0.5) * seconds.clamp(0.0, 0.1) / length;
        let movement = (side * right + vertical * up + direction * forward) * speed;
        self.target += movement;
    }
}

struct Egui { ctx: egui::Context, state: egui_winit::State, rend: egui_wgpu::Renderer }
struct Offscreen { view: wgpu::TextureView, depth: wgpu::TextureView, bind: wgpu::BindGroup }

struct Gfx {
    win: Arc<Window>, surf: wgpu::Surface<'static>, dev: wgpu::Device, q: wgpu::Queue, cfg: wgpu::SurfaceConfiguration,
    pipe: wgpu::RenderPipeline, ubuf: wgpu::Buffer, bind: wgpu::BindGroup, depth: wgpu::TextureView,
    blit_pipe: wgpu::RenderPipeline, blit_bgl: wgpu::BindGroupLayout, sampler: wgpu::Sampler,
    off: Option<Offscreen>, scale: f32,
    mesh: Option<(wgpu::Buffer, wgpu::Buffer, u32)>, ver: u64, tris: usize, cache: HashMap<u32, (u64, Mesh)>,
    eg: Egui, info: device::DeviceInfo,
}

fn depth_view(dev: &wgpu::Device, w: u32, h: u32) -> wgpu::TextureView {
    dev.create_texture(&wgpu::TextureDescriptor {
        label: None, size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1,
        dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT, view_formats: &[],
    }).create_view(&Default::default())
}

/// Fingerprint of everything that changes an object's mesh (not its transform or color).
fn geom_hash(o: &Object) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    format!("{:?}{:?}", o.kind, o.modifiers).hash(&mut h);
    o.smooth.hash(&mut h);
    if let Some(m) = &o.mesh {
        for v in &m.verts { for k in v { k.to_bits().hash(&mut h); } }
        for f in &m.faces { f.hash(&mut h); }
    }
    h.finish()
}

impl Gfx {
    fn new(win: Arc<Window>) -> Self {
        let inst = wgpu::Instance::default();
        let surf = inst.create_surface(win.clone()).expect("surface");
        let ad = pollster::block_on(inst.request_adapter(&wgpu::RequestAdapterOptions { compatible_surface: Some(&surf), ..Default::default() })).expect("no GPU adapter");
        let (dev, q) = pollster::block_on(ad.request_device(&wgpu::DeviceDescriptor {
            label: None, required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(ad.limits()),
        }, None)).expect("device");
        let size = win.inner_size();
        let refresh = win.current_monitor().and_then(|m| m.refresh_rate_millihertz()).map(|m| m as f32 / 1000.0);
        let info = device::probe(&ad.get_info(), &ad.limits(), refresh, (size.width, size.height));
        let mut cfg = surf.get_default_config(&ad, size.width.max(1), size.height.max(1)).expect("surface config");
        if let Some(f) = surf.get_capabilities(&ad).formats.iter().copied().find(|f| f.is_srgb()) { cfg.format = f; }
        surf.configure(&dev, &cfg);

        let ubuf = dev.create_buffer(&wgpu::BufferDescriptor { label: None, size: std::mem::size_of::<Uniforms>() as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let bgl = dev.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0, visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None }] });
        let bind = dev.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &bgl, entries: &[wgpu::BindGroupEntry { binding: 0, resource: ubuf.as_entire_binding() }] });
        let sh = dev.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let layout = dev.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[&bgl], push_constant_ranges: &[] });
        let attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x3];
        let pipe = dev.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None, layout: Some(&layout),
            vertex: wgpu::VertexState { module: &sh, entry_point: "vs", buffers: &[wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Vertex>() as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attrs }] },
            fragment: Some(wgpu::FragmentState { module: &sh, entry_point: "fs", targets: &[Some(cfg.format.into())] }),
            primitive: wgpu::PrimitiveState { cull_mode: Some(wgpu::Face::Back), ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState { format: wgpu::TextureFormat::Depth32Float, depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Less, stencil: Default::default(), bias: Default::default() }),
            multisample: Default::default(), multiview: None,
        });
        // blit pipeline: upscales the reduced-resolution scene to the screen
        let blit_bgl = dev.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &[
            wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::FRAGMENT, count: None,
                ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false } },
            wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, count: None, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering) }] });
        let bsh = dev.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(BLIT.into()) });
        let blayout = dev.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[&blit_bgl], push_constant_ranges: &[] });
        let blit_pipe = dev.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None, layout: Some(&blayout),
            vertex: wgpu::VertexState { module: &bsh, entry_point: "vs", buffers: &[] },
            fragment: Some(wgpu::FragmentState { module: &bsh, entry_point: "fs", targets: &[Some(cfg.format.into())] }),
            primitive: Default::default(), depth_stencil: None, multisample: Default::default(), multiview: None,
        });
        let sampler = dev.create_sampler(&wgpu::SamplerDescriptor { mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        let depth = depth_view(&dev, cfg.width, cfg.height);

        let ctx = egui::Context::default();
        ui::setup(&ctx);
        let state = egui_winit::State::new(ctx.clone(), egui::ViewportId::ROOT, &*win, None, None);
        let rend = egui_wgpu::Renderer::new(&dev, cfg.format, None, 1);
        Self { win, surf, dev, q, cfg, pipe, ubuf, bind, depth, blit_pipe, blit_bgl, sampler, off: None, scale: 1.0,
               mesh: None, ver: 0, tris: 0, cache: HashMap::new(), eg: Egui { ctx, state, rend }, info }
    }

    fn rebuild_offscreen(&mut self) {
        self.off = (self.scale < 0.999).then(|| {
            let (w, h) = (((self.cfg.width as f32 * self.scale) as u32).max(16), ((self.cfg.height as f32 * self.scale) as u32).max(16));
            let tex = self.dev.create_texture(&wgpu::TextureDescriptor {
                label: None, size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1,
                dimension: wgpu::TextureDimension::D2, format: self.cfg.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING, view_formats: &[],
            });
            let view = tex.create_view(&Default::default());
            let bind = self.dev.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &self.blit_bgl, entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) }] });
            Offscreen { depth: depth_view(&self.dev, w, h), view, bind }
        });
    }
    fn set_scale(&mut self, scale: f32) {
        if (self.scale - scale).abs() < 1e-3 && (self.off.is_some() == (scale < 0.999)) { return; }
        self.scale = scale;
        self.rebuild_offscreen();
    }

    fn resize(&mut self, w: u32, h: u32) {
        if w == 0 || h == 0 { return; }
        self.cfg.width = w; self.cfg.height = h;
        self.surf.configure(&self.dev, &self.cfg);
        self.depth = depth_view(&self.dev, w, h);
        self.rebuild_offscreen();
    }

    /// Rebuilds GPU buffers when the document changed. Meshes are cached per object, so moving things never re-runs modifiers.
    fn sync(&mut self, doc: &Document) {
        if doc.version == self.ver { return; }
        self.ver = doc.version;
        let (mut v, mut idx) = (Vec::new(), Vec::<u32>::new());
        for o in &doc.scene.objects {
            let h = geom_hash(o);
            if self.cache.get(&o.id).map_or(true, |(ch, _)| *ch != h) { self.cache.insert(o.id, (h, o.render_mesh())); }
            let m = &self.cache[&o.id].1;
            let base = v.len() as u32;
            let c: [f32; 3] = if doc.selected == Some(o.id) { std::array::from_fn(|i| o.color[i] * 0.5 + [0.5, 0.32, 0.05][i]) } else { o.color };
            for (p, n) in m.positions.iter().zip(&m.normals) { v.push(Vertex { p: o.transform.point(*p), n: o.transform.normal(*n), c }); }
            idx.extend(m.indices.iter().map(|i| i + base));
        }
        if self.cache.len() != doc.scene.objects.len() {
            let ids: HashSet<u32> = doc.scene.objects.iter().map(|o| o.id).collect();
            self.cache.retain(|id, _| ids.contains(id));
        }
        self.tris = idx.len() / 3;
        self.mesh = (!idx.is_empty()).then(|| (
            self.dev.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&v), usage: wgpu::BufferUsages::VERTEX }),
            self.dev.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&idx), usage: wgpu::BufferUsages::INDEX }),
            idx.len() as u32));
    }

    fn draw(&mut self, cam: &Cam, doc: &Shared, st: &mut UiState) {
        let frame = match self.surf.get_current_texture() { Ok(f) => f, Err(_) => { self.surf.configure(&self.dev, &self.cfg); return; } };
        let view = frame.texture.create_view(&Default::default());
        let out = {
            let mut d = doc.lock().unwrap_or_else(|e| e.into_inner());
            let input = self.eg.state.take_egui_input(&self.win);
            let v = cam.view(self.cfg.width as f32, self.cfg.height as f32, st.viewport);
            st.hud.tris = self.tris;
            let out = self.eg.ctx.run(input, |ctx| ui::layout(ctx, &mut d, st, &v));
            self.sync(&d);
            out
        };
        let u = Uniforms { vp: cam.vp(self.cfg.width as f32, self.cfg.height as f32, st.viewport).to_cols_array_2d(), light: [0.4, 0.8, 0.5, 0.0] };
        self.q.write_buffer(&self.ubuf, 0, bytemuck::bytes_of(&u));
        let mut enc = self.dev.create_command_encoder(&Default::default());
        {
            let (target, depth) = match &self.off { Some(o) => (&o.view, &o.depth), None => (&view, &self.depth) };
            let mut p = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: target, resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.05, g: 0.06, b: 0.08, a: 1.0 }), store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }), stencil_ops: None }),
                timestamp_writes: None, occlusion_query_set: None,
            });
            p.set_pipeline(&self.pipe);
            p.set_bind_group(0, &self.bind, &[]);
            if let Some((vb, ib, n)) = &self.mesh {
                p.set_vertex_buffer(0, vb.slice(..));
                p.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                p.draw_indexed(0..*n, 0, 0..1);
            }
        }
        if let Some(o) = &self.off {
            let mut p = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &view, resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: None, timestamp_writes: None, occlusion_query_set: None,
            });
            p.set_pipeline(&self.blit_pipe);
            p.set_bind_group(0, &o.bind, &[]);
            p.draw(0..3, 0..1);
        }
        let ppp = out.pixels_per_point;
        let tris = self.eg.ctx.tessellate(out.shapes, ppp);
        for (id, delta) in &out.textures_delta.set { self.eg.rend.update_texture(&self.dev, &self.q, *id, delta); }
        let sd = egui_wgpu::ScreenDescriptor { size_in_pixels: [self.cfg.width, self.cfg.height], pixels_per_point: ppp };
        let extra = self.eg.rend.update_buffers(&self.dev, &self.q, &mut enc, &tris, &sd);
        {
            let mut p = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &view, resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: None, timestamp_writes: None, occlusion_query_set: None,
            });
            self.eg.rend.render(&mut p, &tris, &sd);
        }
        for id in &out.textures_delta.free { self.eg.rend.free_texture(id); }
        self.q.submit(extra.into_iter().chain(std::iter::once(enc.finish())));
        frame.present();
        self.eg.state.handle_platform_output(&self.win, out.platform_output);
    }
}

pub struct Backend { pub doc: Shared, pub server: Server, pub settings: settings::Settings, pub data_dir: PathBuf, pub root: PathBuf }

/// Loads settings, creates an empty scene and starts the token-protected MCP server on port 7878.
pub fn start_backend(data_dir: PathBuf, root: PathBuf) -> Backend {
    let settings = settings::Settings::load(&data_dir);
    let _ = std::fs::create_dir_all(&root);
    let d = Document::new();
    let doc: Shared = Arc::new(Mutex::new(d));
    let server = Server::new(doc.clone(), root.clone());
    server.set_token(Some(settings.token.clone()));
    let srv = server.clone();
    std::thread::spawn(move || { if let Err(e) = serve_http(srv, std::net::SocketAddr::from(([0, 0, 0, 0], MCP_PORT))) { log::error!("MCP server: {e}"); } });
    Backend { doc, server, settings, data_dir, root }
}

/// Tap-vs-drag tracking shared by mouse and touch.
#[derive(Default)]
struct Input { touches: HashMap<u64, (f64, f64)>, mdown: bool, panning: bool, mpos: (f64, f64), press: bool, moved: f64, drag: bool }
impl Input {
    fn begin(&mut self) { self.press = true; self.moved = 0.0; }
    fn track(&mut self, dx: f64, dy: f64) { self.moved += dx.hypot(dy); }
    fn end(&mut self) -> bool { std::mem::take(&mut self.press) && self.moved < 18.0 }
}

fn tap_at(g: &Gfx, st: &mut UiState, cam: &Cam, doc: &Shared, p: (f64, f64)) {
    let view = cam.view(g.cfg.width as f32, g.cfg.height as f32, st.viewport);
    let (ppp, px) = (g.win.scale_factor() as f32, Vec2::new(p.0 as f32, p.1 as f32));
    let mut d = doc.lock().unwrap_or_else(|e| e.into_inner());
    if st.edit.active { edit::tap(&mut d, &mut st.edit, &view, px, ppp); return; }
    let (o, dir) = view.ray(px);
    let hit = d.scene.pick(o.to_array(), dir.to_array());
    let _ = d.select(hit); // tapping empty space deselects
}

fn camera_touch_in_view(g: &Gfx, st: &UiState, p: (f64, f64)) -> bool {
    touch_in_camera_view(st.viewport, g.win.scale_factor() as f64, p)
}

fn touch_in_camera_view(viewport: (f32, f32, f32, f32), scale: f64, p: (f64, f64)) -> bool {
    let (x, y) = p;
    let (vx, vy, vw, vh) = viewport;
    let in_view = x >= vx as f64 && x < (vx + vw) as f64 && y >= vy as f64 && y < (vy + vh) as f64;
    let hud = (
        (vx + vw - 190.0 * scale as f32) as f64,
        (vy + 6.0 * scale as f32) as f64,
        190.0 * scale,
        54.0 * scale,
    );
    let joystick = (
        (vx + 18.0 * scale as f32) as f64,
        (vy + vh - 142.0 * scale as f32) as f64,
        112.0 * scale,
        136.0 * scale,
    );
    let in_control = |rect: (f64, f64, f64, f64)| {
        x >= rect.0 && x < rect.0 + rect.2 && y >= rect.1 && y < rect.1 + rect.3
    };
    let hud_visible = vw >= 340.0 * scale as f32;
    in_view && !in_control(joystick) && !(hud_visible && in_control(hud))
}

fn gizmo_begin(g: &Gfx, st: &mut UiState, cam: &Cam, doc: &Shared, p: (f64, f64)) -> bool {
    let view = cam.view(g.cfg.width as f32, g.cfg.height as f32, st.viewport);
    let (ppp, px) = (g.win.scale_factor() as f32, Vec2::new(p.0 as f32, p.1 as f32));
    let mut d = doc.lock().unwrap_or_else(|e| e.into_inner());
    if st.edit.active && st.edit.sel.is_empty() { return false; }
    let Some((pivot, axes)) = gizmo::pivot_axes(&d, st.mode, &st.edit) else { return false };
    match gizmo::hit(&view, pivot, &axes, st.mode, px, 28.0 * ppp) {
        Some(ax) => { d.begin_change(); st.drag_axis = Some(ax); true }
        None => false,
    }
}

fn gizmo_move(g: &Gfx, st: &mut UiState, cam: &Cam, doc: &Shared, delta: (f64, f64)) {
    let Some(ax) = st.drag_axis else { return };
    let view = cam.view(g.cfg.width as f32, g.cfg.height as f32, st.viewport);
    let mut d = doc.lock().unwrap_or_else(|e| e.into_inner());
    let Some((pivot, axes)) = gizmo::pivot_axes(&d, st.mode, &st.edit) else { return };
    if let Some(op) = gizmo::drag(&view, pivot, &axes, st.mode, ax, Vec2::new(delta.0 as f32, delta.1 as f32)) { edit::apply_op(&mut d, &st.edit, op); }
}

/// Applies the current performance profile: scene budget, render scale controller, frame pacing.
fn apply_profile(st: &UiState, doc: &Shared, perf: &mut Option<device::Perf>, gfx: &mut Option<Gfx>, interval: &mut Duration) {
    let p = st.app.profile;
    doc.lock().unwrap_or_else(|e| e.into_inner()).limits = Limits { max_tris: p.max_tris, max_objects: p.max_objects };
    match perf { Some(pf) => pf.retune(&p), None => *perf = Some(device::Perf::new(&p)) }
    *interval = Duration::from_secs_f32(0.93 / p.target_fps);
    if let (Some(g), Some(pf)) = (gfx.as_mut(), perf.as_ref()) { g.set_scale(pf.scale); }
}

pub fn run(el: EventLoop<()>, backend: Backend) {
    let Backend { doc, server, settings, data_dir, root } = backend;
    let mut st = UiState::new(ui::AppCtx::new(data_dir, root, settings, server));
    let mut gfx: Option<Gfx> = None;
    let mut cam = Cam { yaw: 0.8, pitch: 0.5, dist: 4.0, target: Vec3::ZERO };
    let mut inp = Input::default();
    let mut perf: Option<device::Perf> = None;
    let (mut last, mut next, mut interval) = (Instant::now(), Instant::now(), Duration::from_millis(16));
    el.run(move |ev, elwt| {
        match ev {
            Event::Resumed if gfx.is_none() => {
                let w = Arc::new(WindowBuilder::new().with_title("Aether3D")
                    .with_inner_size(winit::dpi::LogicalSize::new(1280.0, 720.0))
                    .build(elwt).expect("window"));
                let g = Gfx::new(w);
                if st.app.device.gpu.is_empty() {
                    st.app.set_device(g.info.clone());
                    st.app.refresh_files();
                    if st.app.settings.auto_link { st.app.start_tunnel(); }
                }
                gfx = Some(g);
                apply_profile(&st, &doc, &mut perf, &mut gfx, &mut interval);
            }
            Event::Suspended => gfx = None,
            Event::AboutToWait => match &gfx {
                Some(g) => {
                    let now = Instant::now();
                    if now >= next { g.win.request_redraw(); next = (next + interval).max(now); }
                    elwt.set_control_flow(ControlFlow::WaitUntil(next));
                }
                None => elwt.set_control_flow(ControlFlow::Wait),
            },
            Event::WindowEvent { event, .. } => {
                // egui sees every event first; `on_ui` is true when the pointer is on a panel/widget.
                let on_ui = gfx.as_mut().map(|g| {
                    g.eg.state.on_window_event(&g.win, &event).consumed || g.eg.ctx.is_pointer_over_area()
                }).unwrap_or(false);
                match event {
                    WindowEvent::CloseRequested => elwt.exit(),
                    WindowEvent::Resized(s) => if let Some(g) = &mut gfx { g.resize(s.width, s.height); },
                    WindowEvent::RedrawRequested => {
                        if st.app.profile_changed { st.app.profile_changed = false; apply_profile(&st, &doc, &mut perf, &mut gfx, &mut interval); }
                        let now = Instant::now();
                        let dt = now.duration_since(last).as_secs_f32().min(0.5);
                        last = now;
                        if let (Some(g), Some(pf)) = (&mut gfx, &mut perf) {
                            if let Some(sc) = pf.tick(dt) { g.set_scale(sc); }
                            st.hud = ui::Hud { fps: pf.fps, ms: pf.ms, scale: pf.scale, tris: g.tris, target: st.app.profile.target_fps };
                            g.draw(&cam, &doc, &mut st);
                            let (right, up, forward) = st.camera_step;
                            if right != 0.0 || up != 0.0 || forward != 0.0 {
                                cam.move_direction(right, up, forward, interval.as_secs_f32());
                            }
                        }
                    }
                    WindowEvent::MouseInput { state, button: MouseButton::Left, .. } => match state {
                        ElementState::Pressed if !on_ui => {
                            inp.mdown = true;
                            let p = inp.mpos;
                            if gfx.as_ref().map_or(false, |g| gizmo_begin(g, &mut st, &cam, &doc, p)) { inp.drag = true; } else { inp.begin(); }
                        }
                        ElementState::Released if inp.mdown => {
                            inp.mdown = false;
                            if inp.drag { inp.drag = false; st.drag_axis = None; }
                            else if inp.end() && !on_ui { let p = inp.mpos; if let Some(g) = &gfx { tap_at(g, &mut st, &cam, &doc, p); } }
                        }
                        _ => {}
                    },
                    WindowEvent::MouseInput { state, button: MouseButton::Right | MouseButton::Middle, .. } => {
                        inp.panning = state == ElementState::Pressed && !on_ui;
                    }
                    WindowEvent::CursorMoved { position, .. } => {
                        let (dx, dy) = (position.x - inp.mpos.0, position.y - inp.mpos.1);
                        if inp.mdown { inp.track(dx, dy); }
                        if inp.mdown && inp.drag && !on_ui { if let Some(g) = &gfx { gizmo_move(g, &mut st, &cam, &doc, (dx, dy)); } }
                        else if inp.panning && !on_ui {
                            let height = gfx.as_ref().map_or(720.0, |g| g.cfg.height as f32);
                            cam.pan(dx, dy, height);
                        }
                        else if inp.mdown && !inp.drag && !on_ui { cam.orbit(dx, dy); }
                        inp.mpos = (position.x, position.y);
                    }
                    WindowEvent::MouseWheel { delta, .. } if !on_ui => {
                        let y = match delta { MouseScrollDelta::LineDelta(_, y) => y, MouseScrollDelta::PixelDelta(p) => p.y as f32 / 40.0 };
                        cam.zoom(1.0 - y * 0.1);
                    }
                    WindowEvent::KeyboardInput { event, .. } if !on_ui && event.state == ElementState::Pressed && !event.repeat => {
                        use winit::keyboard::{KeyCode, PhysicalKey};
                        match event.physical_key {
                            PhysicalKey::Code(KeyCode::KeyW) => cam.move_local(0.0, 0.0, 1.0),
                            PhysicalKey::Code(KeyCode::KeyS) => cam.move_local(0.0, 0.0, -1.0),
                            PhysicalKey::Code(KeyCode::KeyA) => cam.move_local(-1.0, 0.0, 0.0),
                            PhysicalKey::Code(KeyCode::KeyD) => cam.move_local(1.0, 0.0, 0.0),
                            PhysicalKey::Code(KeyCode::KeyQ) => cam.move_local(0.0, -1.0, 0.0),
                            PhysicalKey::Code(KeyCode::KeyE) => cam.move_local(0.0, 1.0, 0.0),
                            _ => {}
                        }
                    }
                    WindowEvent::Touch(t) => {
                        let p = (t.location.x, t.location.y);
                        match t.phase {
                            TouchPhase::Started => {
                                if gfx.as_ref().is_some_and(|g| camera_touch_in_view(g, &st, p)) {
                                    if inp.touches.is_empty() {
                                        if gfx.as_ref().is_some_and(|g| gizmo_begin(g, &mut st, &cam, &doc, p)) { inp.drag = true; } else { inp.begin(); }
                                    } else { inp.press = false; }
                                    inp.touches.insert(t.id, p);
                                }
                            }
                            TouchPhase::Moved => if let Some(old) = inp.touches.get(&t.id).copied() {
                                inp.touches.insert(t.id, p);
                                inp.track(p.0 - old.0, p.1 - old.1);
                                if inp.drag { if let Some(g) = &gfx { gizmo_move(g, &mut st, &cam, &doc, (p.0 - old.0, p.1 - old.1)); } }
                                else if inp.touches.len() == 1 { cam.orbit(p.0 - old.0, p.1 - old.1); }
                                else if inp.touches.len() == 2 {
                                    let other = inp.touches.iter().find(|(k, _)| **k != t.id).map(|(_, v)| *v).unwrap();
                                    let d = |a: (f64, f64), b: (f64, f64)| ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
                                    let (d0, d1) = (d(old, other), d(p, other));
                                    let old_center = ((old.0 + other.0) * 0.5, (old.1 + other.1) * 0.5);
                                    let new_center = ((p.0 + other.0) * 0.5, (p.1 + other.1) * 0.5);
                                    if d1 > 1.0 { cam.zoom((d0 / d1) as f32); }
                                    let height = gfx.as_ref().map_or(720.0, |g| g.cfg.height as f32);
                                    cam.pan(new_center.0 - old_center.0, new_center.1 - old_center.1, height);
                                }
                            },
                            TouchPhase::Ended | TouchPhase::Cancelled => if inp.touches.remove(&t.id).is_some() && inp.touches.is_empty() {
                                if inp.drag { inp.drag = false; st.drag_axis = None; }
                                else if inp.end() && t.phase == TouchPhase::Ended { if let Some(g) = &gfx { tap_at(g, &mut st, &cam, &doc, p); } }
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }).unwrap();
}

#[cfg(test)]
mod camera_tests {
    use super::*;

    fn camera() -> Cam {
        Cam { yaw: 0.8, pitch: 0.5, dist: 4.0, target: Vec3::ZERO }
    }

    #[test]
    fn pan_and_local_movement_translate_the_camera_target() {
        let mut cam = camera();
        cam.pan(30.0, -12.0, 720.0);
        assert!(cam.target.length() > 0.0);
        let before = cam.target;
        cam.move_local(0.0, 0.0, 1.0);
        assert_ne!(cam.target, before);
    }

    #[test]
    fn touch_camera_gesture_stays_out_of_panels_and_controls() {
        let view = (100.0, 50.0, 1000.0, 600.0);
        assert!(touch_in_camera_view(view, 2.0, (500.0, 300.0)));
        assert!(!touch_in_camera_view(view, 2.0, (90.0, 300.0)));
        assert!(!touch_in_camera_view(view, 2.0, (248.0, 502.0)));
        assert!(!touch_in_camera_view(view, 2.0, (750.0, 70.0)));
    }
}

#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    use winit::platform::android::EventLoopBuilderExtAndroid;
    android_logger::init_once(android_logger::Config::default().with_max_level(log::LevelFilter::Info));
    let data_dir = app.internal_data_path().unwrap_or_else(|| PathBuf::from("/data/local/tmp")).join("aether3d");
    // app-specific external folder: visible in the Files app, needs no storage permission
    let root = app.external_data_path().unwrap_or_else(|| data_dir.join("workspace"));
    let backend = start_backend(data_dir, root);
    let el = winit::event_loop::EventLoopBuilder::new().with_android_app(app).build().unwrap();
    run(el, backend);
}
