//! Touch-friendly editor UI (egui): toolbar, outliner, properties, edit tools, files, AI link, device check, FPS HUD.
use crate::device::{self, DeviceInfo, Profile, Tier};
use crate::edit::{self, EditState, GizmoMode, SelMode};
use crate::gizmo::{self, View};
use crate::settings::{random_token, Preset, Settings};
use crate::tunnel::{Status, Tunnel};
use aether3d_core::{formats, Document, Modifier, Primitive, Transform};
use aether3d_mcp::Server;
use egui::{Align2, Button, Color32, Context, DragValue, Key, RichText, SelectableLabel, Ui};
use std::path::PathBuf;

#[derive(PartialEq, Clone, Copy)]
pub enum Tab { Outliner, Properties, Files, AiLink, Device }

#[derive(Default, Clone, Copy)]
pub struct Hud { pub fps: f32, pub ms: f32, pub scale: f32, pub tris: usize, pub target: f32 }

pub struct AppCtx {
    pub data_dir: PathBuf, pub root: PathBuf, pub settings: Settings,
    pub device: DeviceInfo, pub profile: Profile, pub server: Server, pub tunnel: Tunnel,
    pub files: Vec<(String, u64)>, pub msg: String, pub show_device: bool, pub profile_changed: bool,
    pub authtoken_input: String, pub domain_input: String,
}

impl AppCtx {
    pub fn new(data_dir: PathBuf, root: PathBuf, settings: Settings, server: Server) -> Self {
        Self {
            authtoken_input: settings.ngrok_authtoken.clone(), domain_input: settings.ngrok_domain.clone(),
            data_dir, root, settings, device: DeviceInfo::default(), profile: device::profile_for(Tier::Medium, 60.0), server,
            tunnel: Tunnel::default(), files: vec![], msg: String::new(), show_device: false, profile_changed: false,
        }
    }
    pub fn set_device(&mut self, d: DeviceInfo) {
        self.device = d;
        self.profile = device::resolve(self.settings.preset, &self.device);
        self.show_device = !self.settings.first_run_done;
        self.profile_changed = true;
    }
    fn save(&self) { self.settings.save(&self.data_dir); }
    pub fn start_tunnel(&mut self) {
        self.settings.ngrok_authtoken = self.authtoken_input.trim().to_string();
        self.settings.ngrok_domain = self.domain_input.trim().to_string();
        self.save();
        self.tunnel.start(self.settings.ngrok_authtoken.clone(), self.settings.ngrok_domain.clone(), crate::MCP_PORT, self.server.link.clone());
    }
    fn mcp_url(&self) -> Option<String> {
        if let Status::Online(u) = self.tunnel.status() { Some(format!("{}/mcp/{}", u.trim_end_matches('/'), self.settings.token)) } else { None }
    }
    pub fn refresh_files(&mut self) {
        let mut out = vec![];
        fn walk(dir: &std::path::Path, root: &std::path::Path, out: &mut Vec<(String, u64)>, depth: usize) {
            let Ok(rd) = std::fs::read_dir(dir) else { return };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() { if depth < 3 { walk(&p, root, out, depth + 1); } }
                else if let Ok(rel) = p.strip_prefix(root) {
                    let name = rel.to_string_lossy().to_string();
                    if formats::FORMATS.contains(&formats::ext_of(&name).as_str()) { out.push((name, e.metadata().map(|m| m.len()).unwrap_or(0))); }
                }
            }
        }
        walk(&self.root, &self.root, &mut out, 0);
        out.sort();
        self.files = out;
    }
}

pub struct UiState { pub viewport: (f32, f32, f32, f32), pub tab: Tab, editing: bool, pub mode: GizmoMode, pub edit: EditState, pub drag_axis: Option<usize>, pub camera_stick: [f32; 2], pub app: AppCtx, pub hud: Hud }
impl UiState {
    pub fn new(app: AppCtx) -> Self { Self { viewport: (0.0, 0.0, 0.0, 0.0), tab: Tab::Outliner, editing: false, mode: GizmoMode::Move, edit: EditState::default(), drag_axis: None, camera_stick: [0.0; 2], app, hud: Hud::default() } }
}

/// Space reserved for the Android status bar.
const TOP_INSET: f32 = if cfg!(target_os = "android") { 28.0 } else { 0.0 };

pub fn setup(ctx: &Context) {
    ctx.style_mut(|s| {
        s.spacing.interact_size.y = 38.0;
        s.spacing.item_spacing = egui::vec2(8.0, 8.0);
        s.spacing.button_padding = egui::vec2(10.0, 6.0);
    });
}

fn add(d: &mut Document, name: &str) {
    let Some(k) = Primitive::parse(name) else { return };
    if let Ok(id) = d.edit(|s| Ok(s.add(k, None, Transform::default(), [0.8, 0.8, 0.8]))) { let _ = d.select(Some(id)); }
}
fn duplicate(d: &mut Document) {
    let Some(id) = d.selected else { return };
    if let Ok(n) = d.edit(|s| s.duplicate(id, [1.0, 0.0, 0.0])) { let _ = d.select(Some(n)); }
}
fn delete(d: &mut Document) {
    if let Some(id) = d.selected { let _ = d.edit(|s| s.remove(id)); }
}

fn mode_buttons(ui: &mut Ui, st: &mut UiState, allow_rotate: bool) {
    ui.selectable_value(&mut st.mode, GizmoMode::Move, "Move");
    if allow_rotate { ui.selectable_value(&mut st.mode, GizmoMode::Rotate, "Rotate"); }
    ui.selectable_value(&mut st.mode, GizmoMode::Scale, "Scale");
}

pub fn layout(ctx: &Context, d: &mut Document, st: &mut UiState, view: &View) {
    if !ctx.wants_keyboard_input() {
        if ctx.input(|i| i.key_pressed(Key::Delete)) { if st.edit.active { edit::delete(d, &mut st.edit) } else { delete(d) } }
        if ctx.input(|i| i.modifiers.command && i.key_pressed(Key::Z)) { d.undo(); }
    }
    if !ctx.input(|i| i.pointer.any_down()) { st.editing = false; }

    if d.selected.is_none() { st.edit.active = false; }
    if st.edit.obj != d.selected { st.edit.obj = d.selected; st.edit.sel.clear(); }
    if st.edit.active {
        if let Some(o) = d.selected.and_then(|id| d.scene.objects.iter().find(|o| o.id == id)) {
            let n = o.mesh.as_ref().map_or_else(|| aether3d_core::PolyMesh::primitive(o.kind).verts.len(), |m| m.verts.len());
            st.edit.sel.retain(|&v| (v as usize) < n);
        }
        if st.mode == GizmoMode::Rotate { st.mode = GizmoMode::Move; }
    }

    egui::TopBottomPanel::top("toolbar").show(ctx, |ui| {
        ui.add_space(TOP_INSET);
        egui::ScrollArea::horizontal().id_source("toolbar-scroll").show(ui, |ui| ui.horizontal(|ui| {
            if st.edit.active {
                if ui.button("Exit Edit").clicked() { st.edit.active = false; }
                ui.separator();
                ui.selectable_value(&mut st.edit.sel_mode, SelMode::Vertex, "Vertex");
                ui.selectable_value(&mut st.edit.sel_mode, SelMode::Edge, "Edge");
                ui.selectable_value(&mut st.edit.sel_mode, SelMode::Face, "Face");
                ui.toggle_value(&mut st.edit.additive, "Multi");
                if ui.button("All").clicked() { edit::select_all(d, &mut st.edit); }
                if ui.button("None").clicked() { st.edit.sel.clear(); }
                ui.separator();
                mode_buttons(ui, st, false);
                ui.separator();
                if ui.button("Extrude").clicked() { edit::extrude(d, &mut st.edit); }
                if ui.button("Delete").clicked() { edit::delete(d, &mut st.edit); }
                if ui.button("Subdivide").clicked() { edit::subdivide(d, &mut st.edit); }
            } else {
                ui.menu_button("+ Add", |ui| {
                    for name in Primitive::NAMES { if ui.button(name).clicked() { add(d, name); ui.close_menu(); } }
                });
                let has = d.selected.is_some();
                ui.separator();
                mode_buttons(ui, st, true);
                ui.separator();
                if ui.add_enabled(has, Button::new("Edit Mesh")).clicked() { st.edit.active = true; st.edit.sel.clear(); st.edit.msg.clear(); }
                if ui.add_enabled(has, Button::new("Duplicate")).clicked() { duplicate(d); }
                if ui.add_enabled(has, Button::new("Delete")).clicked() { delete(d); }
            }
            ui.separator();
            if ui.add_enabled(d.can_undo(), Button::new("Undo")).clicked() { d.undo(); }
            if ui.add_enabled(d.can_redo(), Button::new("Redo")).clicked() { d.redo(); }
        }));
    });

    let panel_max = (ctx.input(|i| i.screen_rect().height()) * 0.44).clamp(72.0, 240.0);
    egui::TopBottomPanel::bottom("panel").resizable(true).default_height(panel_max).min_height(64.0).max_height(panel_max).show(ctx, |ui| {
        egui::ScrollArea::horizontal().id_source("tabs").show(ui, |ui| ui.horizontal(|ui| {
            ui.selectable_value(&mut st.tab, Tab::Outliner, "Outliner");
            ui.selectable_value(&mut st.tab, Tab::Properties, "Properties");
            ui.selectable_value(&mut st.tab, Tab::Files, "Files");
            ui.selectable_value(&mut st.tab, Tab::AiLink, "AI Link");
            ui.selectable_value(&mut st.tab, Tab::Device, "Device");
        }));
        if st.edit.active { ui.label(format!("{} vertices selected  {}", st.edit.sel.len(), st.edit.msg)); }
        ui.separator();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match st.tab {
            Tab::Outliner => outliner(ui, d),
            Tab::Properties => properties(ui, d, &mut st.editing, &mut st.edit.msg),
            Tab::Files => files_tab(ui, d, &mut st.app),
            Tab::AiLink => ai_tab(ui, &mut st.app),
            Tab::Device => device_tab(ui, &mut st.app),
        });
    });

    // FPS counter: always visible
    let avail = ctx.available_rect();
    let ppp0 = ctx.pixels_per_point();
    st.viewport = (avail.min.x * ppp0, avail.min.y * ppp0, avail.width() * ppp0, avail.height() * ppp0);
    camera_joystick(ctx, avail, &mut st.camera_stick);
    egui::Area::new(egui::Id::new("hud")).fixed_pos(egui::pos2(avail.right() - 215.0, avail.top() + 6.0)).interactable(false).order(egui::Order::Foreground).show(ctx, |ui| {
        let h = st.hud;
        let col = if h.fps <= 0.0 { Color32::GRAY } else if h.fps >= h.target * 0.9 { Color32::from_rgb(110, 230, 120) } else if h.fps >= h.target * 0.6 { Color32::from_rgb(240, 210, 80) } else { Color32::from_rgb(240, 90, 80) };
        let fps = if h.fps > 0.0 { format!("{:>3.0} FPS", h.fps) } else { " -- FPS".to_string() };
        ui.label(RichText::new(format!("{fps} {:>4.1}ms\nres {:>3.0}%  {} tris", h.ms, h.scale * 100.0, if h.tris < 10_000 { h.tris.to_string() } else { format!("{:.1}k", h.tris as f32 / 1000.0) })).monospace().color(col).background_color(Color32::from_black_alpha(150)));
    });

    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Background, egui::Id::new("overlay")));
    let ppp = ctx.pixels_per_point();
    if st.edit.active { edit::overlay(&painter, d, &st.edit, view, ppp, st.app.profile.overlay_verts); }
    if !(st.edit.active && st.edit.sel.is_empty()) {
        if let Some((pivot, axes)) = gizmo::pivot_axes(d, st.mode, &st.edit) { gizmo::draw(&painter, view, pivot, &axes, st.mode, st.drag_axis, ppp); }
    }

    if st.app.show_device {
        egui::Window::new("Device check").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
            device_summary(ui, &st.app);
            ui.add_space(6.0);
            if ui.add_sized([ui.available_width(), 42.0], Button::new("Optimize automatically and continue")).clicked() {
                st.app.show_device = false;
                st.app.settings.first_run_done = true;
                st.app.save();
            }
        });
    }
}

fn camera_joystick(ctx: &Context, viewport: egui::Rect, stick: &mut [f32; 2]) {
    if viewport.width() < 140.0 || viewport.height() < 140.0 {
        *stick = [0.0; 2];
        return;
    }

    let size = egui::vec2(112.0, 112.0);
    let pos = egui::pos2(viewport.left() + 12.0, viewport.bottom() - size.y - 12.0);
    egui::Area::new(egui::Id::new("camera-joystick"))
        .fixed_pos(pos)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            let (rect, response) = ui.allocate_exact_size(size, egui::Sense::drag());
            let center = rect.center();
            let radius = 44.0;
            if response.dragged() {
                if let Some(pointer) = ctx.input(|i| i.pointer.interact_pos()) {
                    let raw = pointer - center;
                    let delta = if raw.length() > radius { raw.normalized() * radius } else { raw };
                    *stick = [delta.x / radius, delta.y / radius];
                }
            } else if response.drag_stopped() || !ctx.input(|i| i.pointer.any_down()) {
                *stick = [0.0; 2];
            }

            let painter = ui.painter();
            painter.circle_filled(center, radius + 8.0, Color32::from_black_alpha(90));
            painter.circle_stroke(center, radius, egui::Stroke::new(2.0_f32, Color32::from_gray(190)));
            let knob = center + egui::vec2(stick[0], stick[1]) * radius;
            painter.circle_filled(knob, 19.0, Color32::from_rgba_unmultiplied(90, 160, 230, 220));
            painter.text(
                egui::pos2(center.x, rect.bottom() - 3.0),
                egui::Align2::CENTER_BOTTOM,
                "CAMERA",
                egui::FontId::proportional(10.0),
                Color32::WHITE,
            );
        });
}

fn device_summary(ui: &mut Ui, a: &AppCtx) {
    let (d, p) = (&a.device, &a.profile);
    let name = if d.model.is_empty() || d.model == "desktop" { "This device".to_string() } else { d.model.clone() };
    ui.label(RichText::new(format!("{name}  -  tier: {}", p.tier.name())).strong());
    ui.label(format!("RAM {} MB, {} CPU cores", d.ram_mb, d.cores));
    ui.label(format!("GPU {} ({}, {})", d.gpu, d.backend, d.gpu_type));
    ui.label(format!("Screen {}x{} @ {:.0} Hz, Android API {} {}", d.screen.0, d.screen.1, d.refresh_hz, d.android_sdk, d.soc));
    ui.separator();
    ui.label("Optimizations applied:");
    ui.label(format!("- render resolution {:.0}% to {:.0}% (adapts live to keep FPS up)", p.scale_min * 100.0, p.scale_max * 100.0));
    ui.label(format!("- frame rate target {:.0} FPS", p.target_fps));
    ui.label(format!("- scene budget {}k triangles, {} objects (protects against lag)", p.max_tris / 1000, p.max_objects));
    ui.label(format!("- edit overlay limited above {} vertices", p.overlay_verts));
}

fn device_tab(ui: &mut Ui, a: &mut AppCtx) {
    device_summary(ui, a);
    ui.separator();
    ui.label("Quality preset");
    let before = a.settings.preset;
    ui.horizontal_wrapped(|ui| {
        for (p, n) in [(Preset::Auto, "Auto"), (Preset::Low, "Low"), (Preset::Medium, "Medium"), (Preset::High, "High")] { ui.selectable_value(&mut a.settings.preset, p, n); }
    });
    if a.settings.preset != before {
        a.profile = device::resolve(a.settings.preset, &a.device);
        a.profile_changed = true;
        a.save();
    }
    if ui.button("Re-run device check").clicked() { a.profile = device::resolve(a.settings.preset, &a.device); a.profile_changed = true; a.show_device = true; }
}

fn outliner(ui: &mut Ui, d: &mut Document) {
    if d.scene.objects.is_empty() {
        ui.label("Scene is empty. Tap + Add, import a file, or ask your AI agent over MCP.");
        return;
    }
    let rows: Vec<(u32, String)> = d.scene.objects.iter().map(|o| (o.id, format!("{}  ({:?})", o.name, o.kind))).collect();
    for (id, label) in rows {
        let sel = d.selected == Some(id);
        if ui.add_sized([ui.available_width(), 38.0], SelectableLabel::new(sel, label)).clicked() {
            let _ = d.select(if sel { None } else { Some(id) });
        }
    }
}

fn vec3_row(ui: &mut Ui, label: &str, v: &mut [f32; 3], speed: f64) -> bool {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).monospace());
        let mut c = false;
        for x in v.iter_mut() { c |= ui.add(DragValue::new(x).speed(speed).max_decimals(3)).changed(); }
        c
    }).inner
}

fn properties(ui: &mut Ui, d: &mut Document, editing: &mut bool, msg: &mut String) {
    let Some(id) = d.selected else { ui.label("Nothing selected. Tap an object in the viewport or outliner."); return };
    let Some(src) = d.scene.objects.iter().find(|o| o.id == id) else { return };
    let (mut name, mut tr, mut color, mut mods) = (src.name.clone(), src.transform, src.color, src.modifiers.clone());
    let old_mods = mods.clone();
    let counts = { let m = src.evaluated(); (m.verts.len(), m.faces.len()) };

    let r = ui.horizontal(|ui| { ui.label("Name"); ui.text_edit_singleline(&mut name) }).inner;
    if r.gained_focus() { d.begin_change(); }
    let mut changed = false;
    changed |= vec3_row(ui, "Position", &mut tr.position, 0.05);
    changed |= vec3_row(ui, "Rotation", &mut tr.rotation, 1.0);
    changed |= vec3_row(ui, "Scale   ", &mut tr.scale, 0.02);
    ui.horizontal(|ui| { ui.label("Color"); changed |= ui.color_edit_button_rgb(&mut color).changed(); });
    ui.label(format!("{} vertices, {} faces (after modifiers)", counts.0, counts.1));

    ui.separator();
    ui.horizontal(|ui| {
        ui.label("Modifiers");
        ui.menu_button("+ Modifier", |ui| {
            for (label, m) in [("Mirror", Modifier::Mirror { axis: 0 }), ("Array", Modifier::Array { count: 3, offset: [1.5, 0.0, 0.0] }), ("Subdivide", Modifier::Subdivide { levels: 1 })] {
                if ui.button(label).clicked() { mods.push(m); changed = true; ui.close_menu(); }
            }
        });
    });
    let mut remove = None;
    for (i, m) in mods.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            match m {
                Modifier::Mirror { axis } => { ui.label("Mirror axis (0=X 1=Y 2=Z)"); changed |= ui.add(DragValue::new(axis).clamp_range(0..=2)).changed(); }
                Modifier::Array { count, offset } => {
                    ui.label("Array");
                    changed |= ui.add(DragValue::new(count).clamp_range(1..=50)).changed();
                    for x in offset.iter_mut() { changed |= ui.add(DragValue::new(x).speed(0.05)).changed(); }
                }
                Modifier::Subdivide { levels } => { ui.label("Subdivide levels"); changed |= ui.add(DragValue::new(levels).clamp_range(1..=4)).changed(); }
            }
            if ui.button("Remove").clicked() { remove = Some(i); }
        });
    }
    if let Some(i) = remove { mods.remove(i); changed = true; }
    if !mods.is_empty() && ui.button("Apply modifiers (bake into mesh)").clicked() {
        let _ = d.edit(|s| { let o = s.get_mut(id)?; o.mesh = Some(o.evaluated()); o.modifiers.clear(); Ok(()) });
        return;
    }

    if changed && !*editing { d.begin_change(); *editing = true; }
    if changed || r.changed() {
        let before = d.scene.estimate_tris();
        if let Ok(o) = d.scene.get_mut(id) { o.name = name; o.transform = tr; o.color = color; o.modifiers = mods; }
        let after = d.scene.estimate_tris();
        if after > d.limits.max_tris && after > before { // device budget: undo this modifier change
            if let Ok(o) = d.scene.get_mut(id) { o.modifiers = old_mods; }
            *msg = format!("Device budget reached ({} triangles max). Change reverted.", d.limits.max_tris);
        }
        d.touch();
    }
}

fn copy(ui: &Ui, text: &str, msg: &mut String) {
    ui.output_mut(|o| o.copied_text = text.to_string());
    crate::platform::copy_text(text);
    *msg = "Copied to clipboard.".into();
}

fn files_tab(ui: &mut Ui, d: &mut Document, a: &mut AppCtx) {
    if !a.msg.is_empty() { // result of the last action, shown first so it is never off-screen
        ui.label(RichText::new(a.msg.clone()).color(Color32::from_rgb(240, 210, 80)));
        if let Some(i) = a.msg.find("Download link: ") {
            let link = a.msg[i + 15..].trim().to_string();
            if ui.button("Copy download link").clicked() { let mut m = String::new(); copy(ui, &link, &mut m); a.msg = m; }
        }
        ui.separator();
    }
    ui.label(RichText::new("Export").strong());
    ui.label("Saved to the app's workspace folder.");
    ui.horizontal_wrapped(|ui| {
        for ext in ["glb", "gltf", "fbx", "obj", "stl", "usd"] {
            if ui.button(ext.to_uppercase()).clicked() {
                let rel = format!("exports/scene.{ext}");
                match formats::export(&d.scene, ext).and_then(|b| { let p = a.root.join(&rel); if let Some(dir) = p.parent() { let _ = std::fs::create_dir_all(dir); } std::fs::write(&p, &b).map(|_| b.len()).map_err(|e| e.to_string()) }) {
                    Ok(n) => {
                        a.msg = format!("Exported {rel} ({} KB) to {}", n / 1024 + 1, a.root.display());
                        if let (Some(base), t) = (a.server.link.lock().ok().and_then(|l| l.clone()), a.settings.token.clone()) { a.msg += &format!("\nDownload link: {}/files/{t}/{rel}", base.trim_end_matches('/')); }
                    }
                    Err(e) => a.msg = e,
                }
                a.refresh_files();
            }
        }
        if ui.button("BLEND").clicked() { a.msg = formats::BLEND_MSG.into(); }
    });
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(RichText::new("Import").strong());
        if ui.button("Refresh").clicked() { a.refresh_files(); }
    });
    ui.label("Put .glb .gltf .fbx .obj .stl .usda files in the workspace folder (or upload through the AI link), then tap one:");
    let files = a.files.clone();
    if files.is_empty() { ui.label("(no importable files found yet)"); }
    for (name, size) in files {
        if ui.add_sized([ui.available_width(), 36.0], Button::new(format!("{name}  ({} KB)", size / 1024 + 1))).clicked() {
            let res = (|| -> Result<usize, String> {
                let p = a.root.join(&name);
                if std::fs::metadata(&p).map_err(|e| e.to_string())?.len() > 64 * 1024 * 1024 { return Err("file too large (max 64 MB)".into()); }
                let items = formats::import(&std::fs::read(&p).map_err(|e| e.to_string())?, &formats::ext_of(&name))?;
                d.edit(|s| Ok(s.add_imported(items))).map(|ids| ids.len())
            })();
            a.msg = match res { Ok(n) => format!("Imported {n} object(s) from {name}"), Err(e) => e };
        }
    }
}

fn ai_tab(ui: &mut Ui, a: &mut AppCtx) {
    ui.label("Connect an MCP client to this app. A browser is only for checking the server status, not for editing the scene.");
    ui.add_space(4.0);
    let local_url = format!("http://127.0.0.1:{}/mcp/{}", crate::MCP_PORT, a.settings.token);
    ui.label("MCP link for clients on this device:");
    ui.add(egui::Label::new(RichText::new(&local_url).monospace()).wrap(true));
    if ui.add_sized([ui.available_width(), 40.0], Button::new("Copy local MCP link")).clicked() {
        let mut m = String::new();
        copy(ui, &local_url, &mut m);
        a.msg = m;
    }
    ui.label("Opening the link in a browser shows a status page; configure your MCP client with the link above.");
    let status = a.tunnel.status();
    match &status {
        Status::Off => { ui.label("Status: off"); }
        Status::Connecting => { ui.label("Status: connecting..."); }
        Status::Online(_) => { ui.label(RichText::new("Status: online").color(Color32::from_rgb(110, 230, 120))); }
        Status::Error(e) => { ui.label(RichText::new(format!("Error: {e}")).color(Color32::from_rgb(240, 90, 80))); }
    }
    if let Some(url) = a.mcp_url() {
        ui.label("Your private link (paste it in the AI app as a custom MCP connector):");
        ui.add(egui::Label::new(RichText::new(&url).monospace()).wrap(true));
        if ui.add_sized([ui.available_width(), 40.0], Button::new("Copy link")).clicked() { let mut m = String::new(); copy(ui, &url, &mut m); a.msg = m; }
        ui.label("Anyone with this link can edit your scene. Keep it private.");
        if ui.button("Make a new link (disables the old one)").clicked() {
            a.settings.token = random_token();
            a.server.set_token(Some(a.settings.token.clone()));
            a.save();
            a.msg = "New link created. The old link no longer works.".into();
        }
        if ui.button("Stop sharing").clicked() { a.tunnel.stop(); *a.server.link.lock().unwrap() = None; }
    } else {
        ui.separator();
        ui.label("For access from another device, the current public tunnel provider is ngrok and requires its authtoken.");
        ui.label("Paste your ngrok authtoken here:");
        ui.add(egui::TextEdit::singleline(&mut a.authtoken_input).password(true).hint_text("ngrok authtoken").desired_width(f32::INFINITY));
        ui.label("3. (Optional) your free static domain from ngrok, so the link never changes:");
        ui.add(egui::TextEdit::singleline(&mut a.domain_input).hint_text("name.ngrok-free.app").desired_width(f32::INFINITY));
        if ui.checkbox(&mut a.settings.auto_link, "Start automatically when the app opens").changed() { a.save(); }
        let busy = status == Status::Connecting;
        if ui.add_enabled(!busy && !a.authtoken_input.trim().is_empty(), Button::new("Create link")).clicked() { a.start_tunnel(); }
    }
    ui.separator();
    ui.label("Keep this app open while the AI works (the link pauses if Android closes the app).");
    if !a.msg.is_empty() { ui.label(a.msg.clone()); }
}
