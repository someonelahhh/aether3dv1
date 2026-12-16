//! Screen-space transform gizmo (move / rotate / scale). Drawn with egui's painter, driven by touch/mouse drags.
use crate::edit::{EditState, GizmoMode};
use aether3d_core::Document;
use egui::{Color32, Painter, Stroke};
use glam::{Mat4, Vec2, Vec3};

pub struct View { pub vp: Mat4, pub eye: Vec3, pub w: f32, pub h: f32 }

impl View {
    pub fn to_screen(&self, p: Vec3) -> Option<Vec2> {
        let c = self.vp * p.extend(1.0);
        if c.w <= 1e-4 { return None; }
        Some(Vec2::new((c.x / c.w * 0.5 + 0.5) * self.w, (1.0 - (c.y / c.w * 0.5 + 0.5)) * self.h))
    }
    pub fn ray(&self, px: Vec2) -> (Vec3, Vec3) {
        let inv = self.vp.inverse();
        let (x, y) = (px.x / self.w * 2.0 - 1.0, 1.0 - px.y / self.h * 2.0);
        let (a, b) = (inv.project_point3(Vec3::new(x, y, 0.0)), inv.project_point3(Vec3::new(x, y, 1.0)));
        (a, (b - a).normalize())
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Op { Move(Vec3), Rot(usize, f32), Scale(Option<usize>, f32) }

fn axis_len(v: &View, pivot: Vec3) -> f32 { 0.15 * (v.eye - pivot).length() }

/// Pivot (world) and axis directions of the gizmo for the current selection, if any.
pub fn pivot_axes(d: &Document, mode: GizmoMode, edit: &EditState) -> Option<(Vec3, [Vec3; 3])> {
    let o = d.scene.objects.iter().find(|o| Some(o.id) == d.selected)?;
    let axes = if mode == GizmoMode::Scale {
        [0, 1, 2].map(|i| { let mut e = [0.0; 3]; e[i] = 1.0; Vec3::from(o.transform.rotate(e)) })
    } else { [Vec3::X, Vec3::Y, Vec3::Z] };
    let pivot = if edit.active { Vec3::from(o.transform.point(edit.centroid(o)?.to_array())) } else { Vec3::from(o.transform.position) };
    Some((pivot, axes))
}

/// Which handle (0..2 axes, 3 = uniform-scale centre) is under the pointer.
pub fn hit(v: &View, pivot: Vec3, axes: &[Vec3; 3], mode: GizmoMode, p: Vec2, radius: f32) -> Option<usize> {
    let o = v.to_screen(pivot)?;
    if mode == GizmoMode::Scale && (p - o).length() < radius * 0.7 { return Some(3); }
    let l = axis_len(v, pivot);
    (0..3).filter_map(|i| v.to_screen(pivot + axes[i] * l).map(|h| (i, (p - h).length())))
        .filter(|(_, d)| *d < radius).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i)
}

/// Converts a screen-space drag (pixels) on a handle into a transform operation.
pub fn drag(v: &View, pivot: Vec3, axes: &[Vec3; 3], mode: GizmoMode, axis: usize, delta: Vec2) -> Option<Op> {
    if axis == 3 { return Some(Op::Scale(None, (1.0 + (delta.x - delta.y) / 200.0).clamp(0.1, 10.0))); }
    let l = axis_len(v, pivot);
    let (o, h) = (v.to_screen(pivot)?, v.to_screen(pivot + axes[axis] * l)?);
    let sv = h - o;
    let px = sv.length();
    if px < 6.0 { return None; } // axis points at the camera: nothing sensible to drag
    let dir = sv / px;
    Some(match mode {
        GizmoMode::Move => Op::Move(axes[axis] * (delta.dot(dir) / px * l)),
        GizmoMode::Rotate => Op::Rot(axis, delta.dot(Vec2::new(-dir.y, dir.x)) * 0.5),
        GizmoMode::Scale => Op::Scale(Some(axis), (1.0 + delta.dot(dir) / px).clamp(0.1, 10.0)),
    })
}

pub fn draw(p: &Painter, v: &View, pivot: Vec3, axes: &[Vec3; 3], mode: GizmoMode, active: Option<usize>, ppp: f32) {
    let Some(o) = v.to_screen(pivot) else { return };
    let pt = |q: Vec2| egui::pos2(q.x / ppp, q.y / ppp);
    let cols = [Color32::from_rgb(235, 70, 70), Color32::from_rgb(90, 200, 90), Color32::from_rgb(80, 130, 240)];
    let l = axis_len(v, pivot);
    for i in 0..3 {
        let Some(h) = v.to_screen(pivot + axes[i] * l) else { continue };
        let col = if active == Some(i) { Color32::YELLOW } else { cols[i] };
        p.line_segment([pt(o), pt(h)], Stroke::new(3.0, col));
        match mode {
            GizmoMode::Move => { p.circle_filled(pt(h), 12.0, col); }
            GizmoMode::Rotate => { p.circle_stroke(pt(h), 12.0, Stroke::new(3.0, col)); }
            GizmoMode::Scale => { p.rect_filled(egui::Rect::from_center_size(pt(h), egui::vec2(22.0, 22.0)), 2.0, col); }
        }
    }
    if mode == GizmoMode::Scale {
        let col = if active == Some(3) { Color32::YELLOW } else { Color32::WHITE };
        p.rect_filled(egui::Rect::from_center_size(pt(o), egui::vec2(22.0, 22.0)), 2.0, col);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn view() -> View {
        let vp = Mat4::perspective_rh(0.9, 1.0, 0.05, 100.0) * Mat4::look_at_rh(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, Vec3::Y);
        View { vp, eye: Vec3::new(0.0, 0.0, 5.0), w: 800.0, h: 800.0 }
    }
    const AX: [Vec3; 3] = [Vec3::X, Vec3::Y, Vec3::Z];

    #[test]
    fn center_projects_to_screen_middle() {
        let s = view().to_screen(Vec3::ZERO).unwrap();
        assert!((s - Vec2::new(400.0, 400.0)).length() < 0.5);
        let (o, d) = view().ray(Vec2::new(400.0, 400.0));
        assert!(d.z < -0.99 && o.x.abs() < 1e-3);
    }
    #[test]
    fn dragging_x_handle_moves_along_x_in_world_units() {
        let v = view();
        let h = v.to_screen(Vec3::X * axis_len(&v, Vec3::ZERO)).unwrap();
        assert_eq!(hit(&v, Vec3::ZERO, &AX, GizmoMode::Move, h, 30.0), Some(0));
        assert_eq!(hit(&v, Vec3::ZERO, &AX, GizmoMode::Move, Vec2::new(10.0, 10.0), 30.0), None);
        // dragging exactly the handle's length in px moves one handle-length in world units
        let px = h.x - 400.0;
        match drag(&v, Vec3::ZERO, &AX, GizmoMode::Move, 0, Vec2::new(px, 0.0)).unwrap() {
            Op::Move(m) => assert!((m.x - axis_len(&v, Vec3::ZERO)).abs() < 1e-3 && m.y.abs() < 1e-6),
            o => panic!("{o:?}"),
        }
        // Z axis points at the camera -> not draggable
        assert!(drag(&v, Vec3::ZERO, &AX, GizmoMode::Move, 2, Vec2::new(20.0, 0.0)).is_none());
    }
}
