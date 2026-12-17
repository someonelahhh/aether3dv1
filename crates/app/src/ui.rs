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
    pub projects: Vec<String>, pub project_name: String, pub show_welcome: bool, pub show_save: bool,
    pub saved_path: Option<PathBuf>,
}

impl AppCtx {
    pub fn new(data_dir: PathBuf, root: PathBuf, settings: Settings, server: Server) -> Self {
        Self {
            data_dir, root, settings, device: DeviceInfo::default(), profile: device::profile_for(Tier::Medium, 60.0), server,
            tunnel: Tunnel::default(), files: vec![], projects: vec![], project_name: "Untitled".into(),
            msg: String::new(), show_device: false, show_welcome: true, show_save: false, saved_path: None, profile_changed: false,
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
        self.settings.auto_link = true;
        self.save();
        if let Ok(mut link) = self.server.link.lock() { *link = None; }
        self.tunnel.start(crate::MCP_PORT, self.server.link.clone());
    }
    fn public_mcp_url(&self) -> Option<String> {
        if let Status::Online(u) = self.tunnel.status() { Some(format!("{}/mcp/{}", u.trim_end_matches('/'), self.settings.token)) } else { None }
    }
    fn local_mcp_url(&self) -> Option<String> {
        let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
        socket.connect("1.1.1.1:53").ok()?;
        let ip = socket.local_addr().ok()?.ip();
        (ip.is_ipv4() && !ip.is_loopback()).then(|| format!("http://{ip}:{}/mcp/{}", crate::MCP_PORT, self.settings.token))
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
                    if name.ends_with(".aether.json") || formats::FORMATS.contains(&formats::ext_of(&name).as_str()) { out.push((name, e.metadata().map(|m| m.len()).unwrap_or(0))); }
                }
            }
        }
        walk(&self.root, &self.root, &mut out, 0);
        out.sort();
        self.files = out;
        let dir = self.root.join("projects");
        self.projects = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                if path.is_file() {
                    path.file_name().map(|name| name.to_string_lossy().into_owned())
                        .filter(|name| name.ends_with(".aether.json"))
                } else {
                    None
                }
            })
            .collect();
        self.projects.sort();
    }

    fn save_project(&mut self, d: &Document) {
        let name: String = self.project_name.trim().chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else if c.is_whitespace() { '-' } else { '_' })
            .collect();
        let name = name.trim_matches('-');
        if name.is_empty() {
            self.msg = "Enter a project name using letters or numbers.".into();
            return;
        }
        let path = self.root.join("projects").join(format!("{name}.aether.json"));
        let result = std::fs::create_dir_all(path.parent().unwrap())
            .and_then(|_| std::fs::write(&path, d.to_json()));
        match result {
            Ok(()) => {
                self.msg = format!("Project saved: projects/{name}.aether.json");
                self.saved_path = Some(path);
                self.project_name = name.into();
                self.refresh_files();
                self.show_save = false;
            }
            Err(e) => self.msg = format!("Could not save project: {e}"),
        }
    }

    fn load_project(&mut self, d: &mut Document, name: &str) {
        let path = self.root.join("projects").join(name);
        let result = std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|contents| d.load_json(&contents));
        match result {
            Ok(()) => {
                self.msg = format!("Project opened: {name}");
                self.show_welcome = false;
            }
            Err(e) => self.msg = format!("Could not open project: {e}"),
        }
    }

    fn new_project(&mut self, d: &mut Document) {
        match d.edit(|scene| { scene.objects.clear(); scene.next_id = 0; Ok(()) }) {
            Ok(()) => {
                self.project_name = "Untitled".into();
                self.show_welcome = false;
                self.msg = "New project created.".into();
            }
            Err(e) => self.msg = format!("Could not create project: {e}"),
        }
    }
}

pub struct UiState { pub viewport: (f32, f32, f32, f32), pub tab: Tab, pub drawer_open: bool, editing: bool, pub mode: GizmoMode, pub edit: EditState, pub drag_axis: Option<usize>, pub app: AppCtx, pub hud: Hud, pub camera_step: (f32, f32, f32) }
impl UiState {
    pub fn new(app: AppCtx) -> Self { Self { viewport: (0.0, 0.0, 0.0, 0.0), tab: Tab::Outliner, drawer_open: true, editing: false, mode: GizmoMode::Move, edit: EditState::default(), drag_axis: None, app, hud: Hud::default(), camera_step: (0.0, 0.0, 0.0) } }
}

/// Space reserved for the Android status bar.
const TOP_INSET: f32 = if cfg!(target_os = "android") { 28.0 } else { 0.0 };

pub fn setup(ctx: &Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = Color32::from_rgb(20, 23, 30);
    visuals.window_fill = Color32::from_rgb(25, 29, 37);
    visuals.faint_bg_color = Color32::from_rgb(32, 37, 47);
    visuals.extreme_bg_color = Color32::from_rgb(13, 16, 21);
    visuals.selection.bg_fill = Color32::from_rgb(34, 91, 150);
    ctx.set_visuals(visuals);
    ctx.style_mut(|s| {
        s.spacing.interact_size.y = 34.0;
        s.spacing.item_spacing = egui::vec2(6.0, 6.0);
        s.spacing.button_padding = egui::vec2(9.0, 5.0);
        s.visuals.widgets.active.bg_fill = Color32::from_rgb(45, 112, 184);
        s.visuals.widgets.hovered.bg_fill = Color32::from_rgb(43, 52, 66);
        s.visuals.widgets.inactive.bg_fill = Color32::from_rgb(30, 35, 44);
        s.visuals.widgets.open.bg_fill = Color32::from_rgb(37, 45, 58);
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
    st.camera_step = (0.0, 0.0, 0.0);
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

    egui::TopBottomPanel::top("toolbar")
        .frame(egui::Frame::none().fill(Color32::from_rgb(20, 23, 30)).inner_margin(egui::Margin::symmetric(12.0, 4.0)))
        .show(ctx, |ui| {
            ui.add_space(TOP_INSET);
            ui.horizontal(|ui| {
                ui.label(RichText::new("A3D").strong().color(Color32::from_rgb(115, 177, 255)));
                ui.separator();
                egui::ScrollArea::horizontal().auto_shrink([false, false]).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if ui.button("Projects").clicked() { st.app.refresh_files(); st.app.show_welcome = true; }
                        if ui.button("Save").clicked() { st.app.show_save = true; }
                        ui.separator();
                        if st.edit.active {
                            if ui.button("Exit edit").clicked() { st.edit.active = false; }
                            ui.selectable_value(&mut st.edit.sel_mode, SelMode::Vertex, "Vertex");
                            ui.selectable_value(&mut st.edit.sel_mode, SelMode::Edge, "Edge");
                            ui.selectable_value(&mut st.edit.sel_mode, SelMode::Face, "Face");
                            ui.toggle_value(&mut st.edit.additive, "Multi");
                            if ui.button("All").clicked() { edit::select_all(d, &mut st.edit); }
                            if ui.button("None").clicked() { st.edit.sel.clear(); }
                            ui.separator();
                            mode_buttons(ui, st, false);
                            if ui.button("Extrude").clicked() { edit::extrude(d, &mut st.edit); }
                            if ui.button("Delete").clicked() { edit::delete(d, &mut st.edit); }
                            if ui.button("Subdivide").clicked() { edit::subdivide(d, &mut st.edit); }
                        } else {
                            ui.menu_button("+ Add", |ui| {
                                for name in Primitive::NAMES { if ui.button(name).clicked() { add(d, name); ui.close_menu(); } }
                            });
                            let has = d.selected.is_some();
                            mode_buttons(ui, st, true);
                            if ui.add_enabled(has, Button::new("Edit")).clicked() { st.edit.active = true; st.edit.sel.clear(); st.edit.msg.clear(); }
                            if ui.add_enabled(has, Button::new("Duplicate")).clicked() { duplicate(d); }
                            if ui.add_enabled(has, Button::new("Delete")).clicked() { delete(d); }
                        }
                        ui.separator();
                        if ui.add_enabled(d.can_undo(), Button::new("Undo")).clicked() { d.undo(); }
                        if ui.add_enabled(d.can_redo(), Button::new("Redo")).clicked() { d.redo(); }
                    });
                });
            });
        });

    let landscape = ctx.available_rect().width() > ctx.available_rect().height();
    if st.drawer_open && !landscape {
        let height = (ctx.available_rect().height() * 0.42).clamp(120.0, 250.0);
        egui::TopBottomPanel::bottom("panel").resizable(true).default_height(height).min_height(110.0).max_height(280.0)
            .frame(egui::Frame::none().fill(Color32::from_rgb(23, 27, 35)).inner_margin(egui::Margin::symmetric(12.0, 8.0)))
            .show(ctx, |ui| panel_contents(ui, d, st));
    }

    egui::TopBottomPanel::bottom("navigation").exact_height(58.0)
        .frame(egui::Frame::none().fill(Color32::from_rgb(17, 20, 26)).inner_margin(egui::Margin::symmetric(8.0, 4.0)))
        .show(ctx, |ui| bottom_navigation(ui, st));

    if st.drawer_open && landscape {
        let width = drawer_width(ctx.available_rect().width());
        egui::SidePanel::right("panel").resizable(true).default_width(width).min_width(180.0)
            .max_width((ctx.available_rect().width() - 260.0).clamp(180.0, 360.0))
            .frame(egui::Frame::none().fill(Color32::from_rgb(23, 27, 35)).inner_margin(egui::Margin::symmetric(12.0, 8.0)))
            .show(ctx, |ui| panel_contents(ui, d, st));
    }

    // FPS counter: always visible
    let avail = ctx.available_rect();
    let ppp0 = ctx.pixels_per_point();
    st.viewport = (avail.min.x * ppp0, avail.min.y * ppp0, avail.width() * ppp0, avail.height() * ppp0);
    egui::Area::new(egui::Id::new("camera_joystick"))
        .fixed_pos(egui::pos2(avail.left() + 18.0, (avail.bottom() - 142.0).max(avail.top() + 4.0)))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            let movement = joystick(ui, "MOVE", "drag view to look", 52.0);
            st.camera_step = (movement.x, 0.0, -movement.y);
        });
    if avail.width() >= 340.0 {
        egui::Area::new(egui::Id::new("hud")).fixed_pos(egui::pos2(avail.right() - 190.0, avail.top() + 6.0)).interactable(false).order(egui::Order::Foreground).show(ctx, |ui| {
            let h = st.hud;
            let col = if h.fps <= 0.0 { Color32::GRAY } else if h.fps >= h.target * 0.9 { Color32::from_rgb(110, 230, 120) } else if h.fps >= h.target * 0.6 { Color32::from_rgb(240, 210, 80) } else { Color32::from_rgb(240, 90, 80) };
            let fps = if h.fps > 0.0 { format!("{:>3.0} FPS", h.fps) } else { " -- FPS".to_string() };
            ui.label(RichText::new(format!("{fps} {:>4.1}ms\nres {:>3.0}%  {} tris", h.ms, h.scale * 100.0, if h.tris < 10_000 { h.tris.to_string() } else { format!("{:.1}k", h.tris as f32 / 1000.0) })).monospace().color(col).background_color(Color32::from_black_alpha(150)));
        });
    }

    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Background, egui::Id::new("overlay")));
    let ppp = ctx.pixels_per_point();
    if st.edit.active { edit::overlay(&painter, d, &st.edit, view, ppp, st.app.profile.overlay_verts); }
    if !(st.edit.active && st.edit.sel.is_empty()) {
        if let Some((pivot, axes)) = gizmo::pivot_axes(d, st.mode, &st.edit) { gizmo::draw(&painter, view, pivot, &axes, st.mode, st.drag_axis, ppp); }
    }

    if st.app.show_save {
        egui::Window::new("Save project").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
            ui.label("Choose a name. Your scene is saved on this device.");
            ui.add(egui::TextEdit::singleline(&mut st.app.project_name).hint_text("My project").desired_width(300.0));
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() { st.app.show_save = false; }
                if ui.button("Save").clicked() { st.app.save_project(d); }
            });
        });
    }

    if let Some(path) = st.app.saved_path.clone() {
        egui::Window::new("Export complete")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("✓  Saved successfully").size(21.0).strong().color(Color32::from_rgb(110, 230, 120)));
                    ui.add_space(8.0);
                    ui.label(path.display().to_string());
                    if cfg!(target_os = "android") {
                        ui.label(RichText::new("Android will open the system folder browser at this location.").weak());
                    }
                    ui.add_space(18.0);
                    if ui.add_sized([180.0, 44.0], Button::new("Buka")).clicked() {
                        match crate::platform::open_folder(path.parent().unwrap_or(&path)) {
                            Ok(()) => st.app.saved_path = None,
                            Err(e) => st.app.msg = format!("Could not open storage folder: {e}"),
                        }
                    }
                    if ui.small_button("Tutup").clicked() { st.app.saved_path = None; }
                });
            });
    }

    if st.app.show_welcome {
        welcome_screen(ctx, d, &mut st.app, &mut st.tab, &mut st.drawer_open);
    }

    if st.app.show_device && !st.app.show_welcome {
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

fn joystick(ui: &mut Ui, title: &str, subtitle: &str, radius: f32) -> egui::Vec2 {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(112.0, 136.0), egui::Sense::drag());
    ui.painter().text(rect.center_top() + egui::vec2(0.0, 4.0), egui::Align2::CENTER_TOP, title, egui::FontId::proportional(11.0), Color32::WHITE);
    let center = egui::pos2(rect.center().x, rect.bottom() - radius - 5.0);
    let base_radius = radius - 5.0;
    let stick = if response.dragged() {
        response.interact_pointer_pos()
            .map(|pos| {
                let offset = pos - center;
                let length = offset.length();
                if length > base_radius { offset * (base_radius / length) } else { offset }
            })
            .unwrap_or_default()
    } else {
        egui::Vec2::ZERO
    };
    ui.painter().circle_filled(center, base_radius, Color32::from_black_alpha(165));
    ui.painter().circle_stroke(center, base_radius, egui::Stroke::new(2.0, Color32::from_gray(115)));
    ui.painter().circle_filled(center + stick, 22.0, Color32::from_rgb(55, 119, 205));
    ui.painter().circle_stroke(center + stick, 22.0, egui::Stroke::new(2.0, Color32::from_rgb(175, 210, 255)));
    ui.painter().text(rect.center_bottom() - egui::vec2(0.0, 2.0), egui::Align2::CENTER_BOTTOM, subtitle, egui::FontId::proportional(9.0), Color32::from_gray(190));
    if response.dragged() { stick / base_radius } else { egui::Vec2::ZERO }
}

fn drawer_width(available: f32) -> f32 {
    (available * 0.34).clamp(180.0, 340.0).min((available - 260.0).max(180.0))
}

fn bottom_navigation(ui: &mut Ui, st: &mut UiState) {
    let tabs = [
        (Tab::Outliner, "Scene"),
        (Tab::Properties, "Props"),
        (Tab::Files, "Files"),
        (Tab::AiLink, "AI Link"),
        (Tab::Device, "Device"),
    ];
    let button_width = (ui.available_width() / tabs.len() as f32).max(56.0);
    ui.horizontal(|ui| {
        for (tab, label) in tabs {
            if ui.add_sized([button_width, 46.0], SelectableLabel::new(st.tab == tab, label)).clicked() {
                if st.drawer_open && st.tab == tab {
                    st.drawer_open = false;
                } else {
                    st.tab = tab;
                    st.drawer_open = true;
                }
            }
        }
    });
}

fn panel_contents(ui: &mut Ui, d: &mut Document, st: &mut UiState) {
    ui.horizontal(|ui| {
        let title = match st.tab {
            Tab::Outliner => "Scene",
            Tab::Properties => "Properties",
            Tab::Files => "Files",
            Tab::AiLink => "AI Link",
            Tab::Device => "Device",
        };
        ui.heading(RichText::new(title).size(18.0));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("×").clicked() { st.drawer_open = false; }
        });
    });
    if st.edit.active { ui.label(format!("{} vertices selected  {}", st.edit.sel.len(), st.edit.msg)); }
    ui.separator();
    egui::ScrollArea::vertical().id_source("drawer_content").auto_shrink([false, false]).show(ui, |ui| match st.tab {
        Tab::Outliner => outliner(ui, d),
        Tab::Properties => properties(ui, d, &mut st.editing, &mut st.edit.msg),
        Tab::Files => files_tab(ui, d, &mut st.app),
        Tab::AiLink => ai_tab(ui, &mut st.app),
        Tab::Device => device_tab(ui, &mut st.app),
    });
}

fn welcome_screen(ctx: &Context, d: &mut Document, app: &mut AppCtx, tab: &mut Tab, drawer_open: &mut bool) {
    let screen = ctx.screen_rect();
    egui::Area::new(egui::Id::new("welcome_screen"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            ui.set_min_size(screen.size());
            ui.set_max_size(screen.size());
            egui::Frame::none().fill(Color32::from_rgb(17, 20, 27)).inner_margin(egui::Margin::symmetric(20.0, 14.0)).show(ui, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.set_width((screen.width() - 40.0).max(240.0));
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("AETHER3D").strong().color(Color32::from_rgb(115, 177, 255)));
                        ui.separator();
                        ui.heading(RichText::new("Projects").size(25.0));
                        if ui.button("Import project").clicked() {
                            app.refresh_files();
                            app.show_welcome = false;
                            *tab = Tab::Files;
                            *drawer_open = true;
                            app.msg = "Choose an importable 3D file from the Files panel.".into();
                        }
                        if ui.button("+ New project").clicked() { app.new_project(d); }
                    });
                    ui.add_space(12.0);
                    ui.label(RichText::new("Continue working").strong());
                    ui.add_space(6.0);
                    egui::ScrollArea::horizontal().auto_shrink([false, true]).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            for name in app.projects.clone() {
                                egui::Frame::group(ui.style()).show(ui, |ui| {
                                    ui.set_min_width(190.0);
                                    if ui.add_sized([190.0, 76.0], Button::new(RichText::new("◈").size(34.0).color(Color32::from_rgb(115, 177, 255)))).clicked() {
                                        app.load_project(d, &name);
                                    }
                                    if ui.add_sized([190.0, 32.0], Button::new(RichText::new(name.trim_end_matches(".aether.json")).strong())).clicked() {
                                        app.load_project(d, &name);
                                    }
                                });
                            }
                            egui::Frame::group(ui.style()).show(ui, |ui| {
                                ui.set_min_width(190.0);
                                if ui.add_sized([190.0, 76.0], Button::new(RichText::new("+").size(34.0))).clicked() {
                                    app.new_project(d);
                                }
                                if ui.add_sized([190.0, 32.0], Button::new("Create new project")).clicked() {
                                    app.new_project(d);
                                }
                            });
                        });
                    });
                    if app.projects.is_empty() {
                        ui.add_space(6.0);
                        ui.label(RichText::new("No saved projects yet. Create a new project to get started.").weak());
                    }
                });
            });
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
                        a.saved_path = Some(a.root.join(&rel));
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
    ui.label("Choose a saved .aether.json project or a 3D file from the workspace folder:");
    let files = a.files.clone();
    if files.is_empty() { ui.label("(no importable files found yet)"); }
    for (name, size) in files {
        if ui.add_sized([ui.available_width(), 36.0], Button::new(format!("{name}  ({} KB)", size / 1024 + 1))).clicked() {
            let res = (|| -> Result<usize, String> {
                let p = a.root.join(&name);
                if std::fs::metadata(&p).map_err(|e| e.to_string())?.len() > 64 * 1024 * 1024 { return Err("file too large (max 64 MB)".into()); }
                let contents = std::fs::read(&p).map_err(|e| e.to_string())?;
                if name.ends_with(".aether.json") {
                    let before = d.scene.objects.len();
                    d.load_json(std::str::from_utf8(&contents).map_err(|e| e.to_string())?)?;
                    Ok(d.scene.objects.len().saturating_sub(before))
                } else {
                    let items = formats::import(&contents, &formats::ext_of(&name))?;
                    d.edit(|s| Ok(s.add_imported(items))).map(|ids| ids.len())
                }
            })();
            a.msg = match res { Ok(n) => format!("Imported {n} object(s) from {name}"), Err(e) => e };
        }
    }
}

fn ai_tab(ui: &mut Ui, a: &mut AppCtx) {
    ui.heading("Connect an AI app");
    ui.label("Aether3D hosts MCP itself. Use the same-Wi-Fi address below, or create a temporary public HTTPS link.");
    ui.add_space(8.0);
    let status = a.tunnel.status();
    match &status {
        Status::Off => { ui.label("Status: not connected"); }
        Status::Connecting => { ui.label("Status: connecting to free HTTPS relay…"); }
        Status::Online(_) => { ui.label(RichText::new("Status: connected").color(Color32::from_rgb(110, 230, 120))); }
        Status::Error(e) => { ui.label(RichText::new(format!("Connection error: {e}")).color(Color32::from_rgb(240, 90, 80))); }
    }
    if let Some(url) = a.local_mcp_url() {
        ui.label(RichText::new("Local network MCP URL").strong());
        ui.add(egui::Label::new(RichText::new(&url).monospace()).wrap(true));
        if ui.add_sized([ui.available_width(), 40.0], Button::new("Copy Wi-Fi MCP URL")).clicked() { let mut m = String::new(); copy(ui, &url, &mut m); a.msg = m; }
        ui.label("Works with an MCP client on the same Wi-Fi network. Anyone holding this URL can edit the scene.");
        ui.label(RichText::new("For clients requiring HTTPS, start the public link below.").weak());
    } else {
        ui.label("Could not detect a Wi-Fi address. Connect this device to a network, then reopen this tab.");
    }

    if let Some(url) = a.public_mcp_url() {
        ui.separator();
        ui.label(RichText::new("Public MCP URL").strong());
        ui.add(egui::Label::new(RichText::new(&url).monospace()).wrap(true));
        if ui.add_sized([ui.available_width(), 40.0], Button::new("Copy public link")).clicked() { let mut m = String::new(); copy(ui, &url, &mut m); a.msg = m; }
        ui.label("Keep it private: anyone with this URL can edit your scene.");
        if ui.button("Make a new link (disables the old one)").clicked() {
            a.settings.token = random_token();
            a.server.set_token(Some(a.settings.token.clone()));
            a.save();
            a.msg = "New link created. The old link no longer works.".into();
        }
        if ui.button("Stop sharing").clicked() {
            a.tunnel.stop();
            a.settings.auto_link = false;
            a.save();
            if let Ok(mut link) = a.server.link.lock() { *link = None; }
        }
    } else {
        ui.separator();
        ui.label(RichText::new("Free public HTTPS link").strong());
        if let Status::Error(ref error) = status {
            ui.label(RichText::new(error).color(Color32::from_rgb(240, 90, 80)));
        }
        ui.label("A temporary localhost.run domain is created automatically over an encrypted SSH tunnel. No account, API key, app install, or Cloudflare setup is needed.");
        ui.label(RichText::new("The free address is temporary and changes when restarted. Keep Aether3D open while it is in use.").weak());
        ui.add_enabled_ui(true, |ui| {
            if ui.checkbox(&mut a.settings.auto_link, "Start the tunnel automatically when Aether3D opens").changed() { a.save(); }
        });
        if ui.add_enabled(status != Status::Connecting, Button::new("Start free public link")).clicked() { a.start_tunnel(); }
    }
    ui.separator();
    ui.label("Keep Aether3D open while the AI works. The app must remain on the same Wi-Fi for the local link.");
    if !a.msg.is_empty() { ui.label(a.msg.clone()); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn test_dir() -> PathBuf {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        std::env::temp_dir().join(format!("aether3d_projects_{}_{}", std::process::id(), stamp))
    }

    #[test]
    fn saved_projects_can_be_reopened_and_new_projects_clear_the_scene() {
        let root = test_dir();
        let server = Server::new(Arc::new(Mutex::new(Document::new())), root.clone());
        let mut app = AppCtx::new(root.join("settings"), root.clone(), Settings::default(), server);
        let mut source = Document::new();
        source.edit(|scene| { scene.add(Primitive::Cube, None, Transform::default(), [0.8, 0.8, 0.8]); Ok(()) }).unwrap();

        app.project_name = "Workshop".into();
        app.save_project(&source);
        assert_eq!(app.projects, ["Workshop.aether.json"]);

        let mut reopened = Document::new();
        let saved_name = app.projects[0].clone();
        app.load_project(&mut reopened, &saved_name);
        assert_eq!(reopened.scene.objects.len(), 1);
        assert!(!app.show_welcome);

        app.new_project(&mut reopened);
        assert!(reopened.scene.objects.is_empty());
        assert!(!app.show_welcome);
        std::fs::remove_dir_all(root).unwrap();
    }
}
