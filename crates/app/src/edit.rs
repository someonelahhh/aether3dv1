//! Mesh edit mode: element selection (vertex/edge/face), overlay drawing, edit operations.
use crate::gizmo::{Op, View};
use aether3d_core::{Document, Object};
use egui::{Color32, Painter, Pos2, Shape, Stroke};
use glam::{Vec2, Vec3};
use std::collections::BTreeSet;

#[derive(Clone, Copy, PartialEq, Eq)] pub enum GizmoMode { Move, Rotate, Scale }
#[derive(Clone, Copy, PartialEq, Eq)] pub enum SelMode { Vertex, Edge, Face }

pub struct EditState { pub active: bool, pub sel_mode: SelMode, pub additive: bool, pub sel: BTreeSet<u32>, pub obj: Option<u32>, pub msg: String }
impl Default for EditState {
    fn default() -> Self { Self { active: false, sel_mode: SelMode::Face, additive: false, sel: BTreeSet::new(), obj: None, msg: String::new() } }
}

const ORANGE: Color32 = Color32::from_rgb(255, 160, 30);

impl EditState {
    /// Faces whose vertices are all selected.
    pub fn faces(&self, m: &aether3d_core::PolyMesh) -> Vec<usize> {
        m.faces.iter().enumerate().filter(|(_, f)| f.iter().all(|v| self.sel.contains(v))).map(|(i, _)| i).collect()
    }
    pub fn centroid(&self, o: &Object) -> Option<Vec3> {
        let m = o.base();
        let pts: Vec<Vec3> = self.sel.iter().filter_map(|&i| m.verts.get(i as usize)).map(|v| Vec3::from(*v)).collect();
        (!pts.is_empty()).then(|| pts.iter().sum::<Vec3>() / pts.len() as f32)
    }
}

fn sel_obj(d: &mut Document) -> Option<&mut Object> {
    let id = d.selected?;
    d.scene.objects.iter_mut().find(|o| o.id == id)
}

fn seg_dist(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let t = if ab.length_squared() < 1e-6 { 0.0 } else { ((p - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0) };
    (p - (a + ab * t)).length()
}

/// Tap in edit mode: pick a vertex / edge / face depending on the selection mode.
pub fn tap(d: &mut Document, st: &mut EditState, v: &View, px: Vec2, ppp: f32) {
    let Some(o) = d.selected.and_then(|id| d.scene.objects.iter().find(|o| o.id == id)) else { return };
    let (m, t) = (o.base(), o.transform);
    let scr: Vec<Option<Vec2>> = m.verts.iter().map(|&q| v.to_screen(Vec3::from(t.point(q)))).collect();
    let hits: Vec<u32> = match st.sel_mode {
        SelMode::Vertex => scr.iter().enumerate().filter_map(|(i, s)| s.map(|s| (i as u32, (s - px).length())))
            .filter(|(_, dist)| *dist < 30.0 * ppp).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| vec![i]).unwrap_or_default(),
        SelMode::Edge => m.edges().into_iter().filter_map(|(a, b)| Some(((a, b), seg_dist(px, scr[a as usize]?, scr[b as usize]?))))
            .filter(|(_, dist)| *dist < 24.0 * ppp).min_by(|a, b| a.1.total_cmp(&b.1)).map(|((a, b), _)| vec![a, b]).unwrap_or_default(),
        SelMode::Face => {
            let (ro, rd) = v.ray(px);
            let (lo, ld) = t.ray_to_local(ro.to_array(), rd.to_array());
            m.ray_face(lo, ld).map(|f| m.faces[f].clone()).unwrap_or_default()
        }
    };
    if hits.is_empty() { if !st.additive { st.sel.clear(); } return; }
    if st.additive {
        if hits.iter().all(|h| st.sel.contains(h)) { for h in hits { st.sel.remove(&h); } } else { st.sel.extend(hits); }
    } else { st.sel = hits.into_iter().collect(); }
}

pub fn overlay(p: &Painter, d: &Document, st: &EditState, v: &View, ppp: f32, max_verts: usize) {
    let Some(o) = d.selected.and_then(|id| d.scene.objects.iter().find(|o| o.id == id)) else { return };
    let (m, t) = (o.base(), o.transform);
    let scr: Vec<Option<Vec2>> = m.verts.iter().map(|&q| v.to_screen(Vec3::from(t.point(q)))).collect();
    let pt = |q: Vec2| Pos2::new(q.x / ppp, q.y / ppp);
    let heavy = m.verts.len() > max_verts; // keep the UI smooth: only draw the selection on very dense meshes
    for f in st.faces(&m) {
        if let Some(pts) = m.faces[f].iter().map(|&i| scr[i as usize].map(pt)).collect::<Option<Vec<_>>>() {
            p.add(Shape::convex_polygon(pts, Color32::from_rgba_unmultiplied(255, 160, 30, 70), Stroke::NONE));
        }
    }
    for (a, b) in if heavy { Vec::new() } else { m.edges() } {
        if let (Some(x), Some(y)) = (scr[a as usize], scr[b as usize]) {
            let sel = st.sel.contains(&a) && st.sel.contains(&b);
            p.line_segment([pt(x), pt(y)], Stroke::new(if sel { 2.5 } else { 1.0 }, if sel { ORANGE } else { Color32::from_gray(190) }));
        }
    }
    for (i, s) in scr.iter().enumerate() {
        if let Some(s) = s {
            let sel = st.sel.contains(&(i as u32));
            if heavy && !sel { continue; }
            p.circle_filled(pt(*s), if sel { 6.0 } else { 3.5 }, if sel { ORANGE } else { Color32::WHITE });
        }
    }
}

pub fn extrude(d: &mut Document, st: &mut EditState) {
    let Some(faces) = d.selected.and_then(|id| d.scene.objects.iter().find(|o| o.id == id)).map(|o| st.faces(&o.base())) else { return };
    if faces.is_empty() { st.msg = "Select at least one face first (switch to Face mode and tap a face).".into(); return; }
    d.begin_change();
    let Some(o) = sel_obj(d) else { return };
    let m = o.ensure_mesh();
    let n = faces.iter().fold(Vec3::ZERO, |s, &f| s + Vec3::from(m.face_normal(f))).normalize_or_zero() * 0.25;
    match m.extrude(&faces) {
        Ok(new) => { for &v in &new { for k in 0..3 { m.verts[v as usize][k] += n[k]; } } st.sel = new.into_iter().collect(); st.msg = "Extruded. Drag the gizmo to set the depth.".into(); }
        Err(e) => st.msg = e,
    }
    d.touch();
}

pub fn delete(d: &mut Document, st: &mut EditState) {
    if st.sel.is_empty() { st.msg = "Nothing selected.".into(); return; }
    let Some(o) = d.selected.and_then(|id| d.scene.objects.iter().find(|o| o.id == id)) else { return };
    let faces = st.faces(&o.base());
    let verts: Vec<u32> = st.sel.iter().copied().collect();
    if st.sel_mode != SelMode::Vertex && faces.is_empty() { st.msg = "No complete face selected to delete.".into(); return; }
    d.begin_change();
    if let Some(o) = sel_obj(d) {
        let m = o.ensure_mesh();
        let r = if st.sel_mode == SelMode::Vertex { m.delete_verts(&verts) } else { m.delete_faces(&faces) };
        if let Err(e) = r { st.msg = e; }
    }
    st.sel.clear();
    d.touch();
}

/// Bakes one Catmull-Clark level into the base mesh.
pub fn subdivide(d: &mut Document, st: &mut EditState) {
    let Some(o) = d.selected.and_then(|id| d.scene.objects.iter().find(|o| o.id == id)) else { return };
    let this = o.estimate_tris();
    if d.scene.estimate_tris() - this + this * 5 > d.limits.max_tris {
        st.msg = format!("Device budget reached ({} triangles max on this device). Subdivide skipped.", d.limits.max_tris);
        return;
    }
    d.begin_change();
    if let Some(o) = sel_obj(d) { let m = o.ensure_mesh(); *m = m.catmull_clark(); }
    st.sel.clear();
    d.touch();
}

pub fn select_all(d: &Document, st: &mut EditState) {
    if let Some(o) = d.selected.and_then(|id| d.scene.objects.iter().find(|o| o.id == id)) { st.sel = (0..o.base().verts.len() as u32).collect(); }
}

/// Applies a gizmo drag step to the selected object (object mode) or the selected vertices (edit mode).
pub fn apply_op(d: &mut Document, st: &EditState, op: Op) {
    let Some(o) = sel_obj(d) else { return };
    if st.active {
        let t = o.transform;
        let sc = t.scale.map(|x| if x.abs() < 1e-6 { 1e-6 } else { x });
        let c = st.centroid(o);
        let m = o.ensure_mesh();
        match op {
            Op::Move(w) => {
                let l = t.unrotate(w.to_array());
                for &i in &st.sel { if let Some(v) = m.verts.get_mut(i as usize) { for k in 0..3 { v[k] += l[k] / sc[k]; } } }
            }
            Op::Scale(ax, f) => {
                let Some(c) = c else { return };
                for &i in &st.sel { if let Some(v) = m.verts.get_mut(i as usize) {
                    for k in 0..3 { if ax.map_or(true, |a| a == k) { v[k] = c[k] + (v[k] - c[k]) * f; } }
                } }
            }
            Op::Rot(..) => {}
        }
    } else {
        match op {
            Op::Move(w) => for k in 0..3 { o.transform.position[k] += w[k]; },
            Op::Rot(i, deg) => o.transform.rotation[i] += deg,
            Op::Scale(ax, f) => for k in 0..3 {
                if ax.map_or(true, |a| a == k) { let s = &mut o.transform.scale[k]; *s *= f; if s.abs() < 0.01 { *s = 0.01; } }
            },
        }
    }
    d.touch();
}
