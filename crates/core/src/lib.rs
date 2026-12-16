//! Aether3D core: scene graph, primitives, undo/redo, OBJ export. (MIT)
mod mesh;
pub mod formats;
pub mod generate;
pub use mesh::{Modifier, PolyMesh};
use serde::{Deserialize, Serialize};

pub type V3 = [f32; 3];

fn norm(v: V3) -> V3 {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-9);
    [v[0] / l, v[1] / l, v[2] / l]
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Primitive { Cube, Plane, Sphere, Cylinder, Cone, Custom }

#[derive(Clone, Default, Debug)]
pub struct Mesh { pub positions: Vec<V3>, pub normals: Vec<V3>, pub indices: Vec<u32> }

impl Primitive {
    pub const NAMES: [&'static str; 5] = ["cube", "plane", "sphere", "cylinder", "cone"];

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.to_lowercase().as_str() {
            "cube" | "box" => Self::Cube, "plane" => Self::Plane, "sphere" => Self::Sphere,
            "cylinder" => Self::Cylinder, "cone" => Self::Cone, _ => return None,
        })
    }
    /// Triangle mesh of the plain primitive (sphere smooth-shaded, the rest flat).
    pub fn mesh(self) -> Mesh { PolyMesh::primitive(self).triangulate(self == Self::Sphere) }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transform { pub position: V3, pub rotation: V3, pub scale: V3 }
impl Default for Transform {
    fn default() -> Self { Self { position: [0.; 3], rotation: [0.; 3], scale: [1.; 3] } }
}

impl Transform {
    /// Euler XYZ in degrees (rotate about X, then Y, then Z).
    pub fn rotate(&self, v: V3) -> V3 { self.rot(v, false) }
    pub fn unrotate(&self, v: V3) -> V3 { self.rot(v, true) }
    fn rot(&self, v: V3, inv: bool) -> V3 {
        let [rx, ry, rz] = self.rotation.map(f32::to_radians);
        let sg = if inv { -1.0 } else { 1.0 };
        let step = |v: V3, axis: usize, a: f32| -> V3 {
            let (s, c) = (a * sg).sin_cos();
            match axis {
                0 => [v[0], v[1] * c - v[2] * s, v[1] * s + v[2] * c],
                1 => [v[0] * c + v[2] * s, v[1], -v[0] * s + v[2] * c],
                _ => [v[0] * c - v[1] * s, v[0] * s + v[1] * c, v[2]],
            }
        };
        if inv { step(step(step(v, 2, rz), 1, ry), 0, rx) } else { step(step(step(v, 0, rx), 1, ry), 2, rz) }
    }
    /// Transforms a world-space ray into this object's local space (t values stay comparable).
    pub fn ray_to_local(&self, origin: V3, dir: V3) -> (V3, V3) {
        let sc = self.scale.map(|x| if x.abs() < 1e-6 { 1e-6 } else { x });
        let lo = self.unrotate(std::array::from_fn(|i| origin[i] - self.position[i]));
        let ld = self.unrotate(dir);
        (std::array::from_fn(|i| lo[i] / sc[i]), std::array::from_fn(|i| ld[i] / sc[i]))
    }
    /// Rotation-only basis: columns are the images of the X, Y, Z axes.
    pub fn rotation_cols(&self) -> [V3; 3] { [0, 1, 2].map(|i| { let mut e = [0.0; 3]; e[i] = 1.0; self.rotate(e) }) }
    /// Column-major 4x4 (`m[col][row]`) = T * R * S.
    pub fn to_matrix(&self) -> [[f32; 4]; 4] {
        let c = self.rotation_cols();
        let col = |i: usize| [c[i][0] * self.scale[i], c[i][1] * self.scale[i], c[i][2] * self.scale[i], 0.0];
        [col(0), col(1), col(2), [self.position[0], self.position[1], self.position[2], 1.0]]
    }
    /// Decomposes a column-major matrix (shear is ignored).
    pub fn from_matrix(m: [[f32; 4]; 4]) -> Transform {
        let c: [V3; 3] = [0, 1, 2].map(|i| [m[i][0], m[i][1], m[i][2]]);
        let len = |v: V3| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        let mut s = c.map(len);
        let det = c[0][0] * (c[1][1] * c[2][2] - c[1][2] * c[2][1]) - c[1][0] * (c[0][1] * c[2][2] - c[0][2] * c[2][1]) + c[2][0] * (c[0][1] * c[1][2] - c[0][2] * c[1][1]);
        if det < 0.0 { s[0] = -s[0]; }
        let r: [V3; 3] = [0, 1, 2].map(|i| { let d = if s[i].abs() < 1e-9 { 1.0 } else { s[i] }; [c[i][0] / d, c[i][1] / d, c[i][2] / d] });
        // R = Rz * Ry * Rx, R[row][col] = r[col][row]
        let sy = -r[0][2];
        let ry = sy.clamp(-1.0, 1.0).asin();
        let (rx, rz) = if sy.abs() < 0.99999 { (r[1][2].atan2(r[2][2]), r[0][1].atan2(r[0][0])) } else { ((-r[2][1]).atan2(r[1][1]), 0.0) };
        Transform { position: [m[3][0], m[3][1], m[3][2]], rotation: [rx.to_degrees(), ry.to_degrees(), rz.to_degrees()], scale: s.map(|x| if x.abs() < 1e-9 { 1.0 } else { x }) }
    }
    pub fn point(&self, p: V3) -> V3 {
        let r = self.rotate(std::array::from_fn(|i| p[i] * self.scale[i]));
        std::array::from_fn(|i| r[i] + self.position[i])
    }
    pub fn normal(&self, n: V3) -> V3 {
        let s = self.scale.map(|x| if x.abs() < 1e-6 { 1e-6 } else { x });
        norm(self.rotate(std::array::from_fn(|i| n[i] / s[i])))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Object {
    pub id: u32, pub name: String, pub kind: Primitive, pub transform: Transform, pub color: V3,
    #[serde(default)] pub smooth: bool,
    /// Baked/edited geometry. `None` = the plain primitive.
    #[serde(default)] pub mesh: Option<PolyMesh>,
    #[serde(default)] pub modifiers: Vec<Modifier>,
}

impl Object {
    /// Cheap triangle-count estimate after modifiers (no mesh evaluation).
    pub fn estimate_tris(&self) -> usize {
        let base = match &self.mesh { Some(m) => m.faces.iter().map(|f| f.len().saturating_sub(2)).sum(), None => PolyMesh::primitive(self.kind).faces.iter().map(|f| f.len().saturating_sub(2)).sum::<usize>() };
        self.modifiers.iter().fold(base, |t, m| match *m {
            Modifier::Mirror { .. } => t * 2,
            Modifier::Array { count, .. } => t.saturating_mul(count.clamp(1, 50) as usize),
            Modifier::Subdivide { levels } => (0..levels.min(4)).fold(t, |t, _| t.saturating_mul(5)),
        })
    }
    pub fn base(&self) -> PolyMesh { self.mesh.clone().unwrap_or_else(|| PolyMesh::primitive(self.kind)) }
    pub fn ensure_mesh(&mut self) -> &mut PolyMesh { let k = self.kind; self.mesh.get_or_insert_with(|| PolyMesh::primitive(k)) }
    /// Base mesh with the modifier stack applied.
    pub fn evaluated(&self) -> PolyMesh { self.modifiers.iter().fold(self.base(), |m, md| md.apply(&m)) }
    pub fn render_mesh(&self) -> Mesh { self.evaluated().triangulate(self.smooth) }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Scene { pub objects: Vec<Object>, pub next_id: u32 }

impl Scene {
    pub fn estimate_tris(&self) -> usize { self.objects.iter().map(|o| o.estimate_tris()).fold(0, usize::saturating_add) }
    pub fn add(&mut self, kind: Primitive, name: Option<String>, transform: Transform, color: V3) -> u32 {
        self.next_id += 1;
        let id = self.next_id;
        let name = name.unwrap_or_else(|| format!("{:?}.{:03}", kind, id));
        self.objects.push(Object { id, name, kind, transform, color, smooth: kind == Primitive::Sphere, mesh: None, modifiers: vec![] });
        id
    }
    pub fn get_mut(&mut self, id: u32) -> Result<&mut Object, String> {
        self.objects.iter_mut().find(|o| o.id == id).ok_or_else(|| format!("no object with id {id}"))
    }
    pub fn remove(&mut self, id: u32) -> Result<(), String> {
        let n = self.objects.len();
        self.objects.retain(|o| o.id != id);
        if self.objects.len() == n { Err(format!("no object with id {id}")) } else { Ok(()) }
    }
    /// Nearest object hit by a world-space ray (tested against each object's local bounding box).
    pub fn pick(&self, origin: V3, dir: V3) -> Option<u32> {
        let mut best: Option<(f32, u32)> = None;
        for o in &self.objects {
            let (lo, ld) = o.transform.ray_to_local(origin, dir);
            let (mn, mx) = o.evaluated().bounds();
            let c: V3 = std::array::from_fn(|i| (mn[i] + mx[i]) * 0.5);
            let h: V3 = std::array::from_fn(|i| ((mx[i] - mn[i]) * 0.5).max(0.02));
            let lo: V3 = std::array::from_fn(|i| lo[i] - c[i]);
            let (mut t0, mut t1, mut miss) = (0.0f32, f32::MAX, false);
            for i in 0..3 {
                if ld[i].abs() < 1e-9 { if lo[i].abs() > h[i] { miss = true; break; } continue; }
                let (a, b) = ((-h[i] - lo[i]) / ld[i], (h[i] - lo[i]) / ld[i]);
                let (a, b) = if a < b { (a, b) } else { (b, a) };
                t0 = t0.max(a); t1 = t1.min(b);
            }
            if !miss && t0 <= t1 && best.map_or(true, |(bt, _)| t0 < bt) { best = Some((t0, o.id)); }
        }
        best.map(|b| b.1)
    }
    pub fn duplicate(&mut self, id: u32, offset: V3) -> Result<u32, String> {
        let mut o = self.get_mut(id)?.clone();
        for i in 0..3 { o.transform.position[i] += offset[i]; }
        Ok(self.add(o.kind, Some(format!("{}.copy", o.name)), o.transform, o.color))
    }
}

/// Scene + undo/redo history. `version` increments on every change (renderers poll it).
/// Per-device budget so huge scenes (e.g. generated by an AI agent) cannot freeze a weak phone.
#[derive(Clone, Copy, Debug)]
pub struct Limits { pub max_tris: usize, pub max_objects: usize }
impl Default for Limits { fn default() -> Self { Self { max_tris: 2_000_000, max_objects: 5_000 } } }

pub struct Document { pub limits: Limits, pub scene: Scene, pub version: u64, pub selected: Option<u32>, undo: Vec<Scene>, redo: Vec<Scene> }

impl Default for Document { fn default() -> Self { Self::new() } }

impl Document {
    pub fn new() -> Self { Self { limits: Limits::default(), scene: Scene::default(), version: 1, selected: None, undo: vec![], redo: vec![] } }
    fn fix_selection(&mut self) {
        if let Some(id) = self.selected { if !self.scene.objects.iter().any(|o| o.id == id) { self.selected = None; } }
    }
    pub fn select(&mut self, id: Option<u32>) -> Result<(), String> {
        if let Some(i) = id { if !self.scene.objects.iter().any(|o| o.id == i) { return Err(format!("no object with id {i}")); } }
        if self.selected != id { self.selected = id; self.version += 1; }
        Ok(())
    }
    /// Live-edit support for sliders/drags: call `begin_change` once (records undo), then mutate `scene` and call `touch`.
    pub fn begin_change(&mut self) {
        self.undo.push(self.scene.clone());
        if self.undo.len() > 100 { self.undo.remove(0); }
        self.redo.clear();
    }
    pub fn touch(&mut self) { self.version += 1; }
    pub fn can_undo(&self) -> bool { !self.undo.is_empty() }
    pub fn can_redo(&self) -> bool { !self.redo.is_empty() }

    /// Runs an edit atomically: on Err the scene is restored and history untouched.
    pub fn edit<R>(&mut self, f: impl FnOnce(&mut Scene) -> Result<R, String>) -> Result<R, String> {
        let snap = self.scene.clone();
        match f(&mut self.scene) {
            Ok(r) => {
                let (before, after) = (snap.estimate_tris(), self.scene.estimate_tris());
                let (nb, na) = (snap.objects.len(), self.scene.objects.len());
                if (after > self.limits.max_tris && after > before) || (na > self.limits.max_objects && na > nb) {
                    self.scene = snap;
                    return Err(format!("device budget exceeded (about {after} triangles / {na} objects; this device allows {} / {}). Simplify the scene or lower subdivision.", self.limits.max_tris, self.limits.max_objects));
                }
                self.undo.push(snap);
                if self.undo.len() > 100 { self.undo.remove(0); }
                self.redo.clear(); self.version += 1; self.fix_selection(); Ok(r)
            }
            Err(e) => { self.scene = snap; Err(e) }
        }
    }
    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo.pop() else { return false };
        self.redo.push(std::mem::replace(&mut self.scene, prev)); self.version += 1; self.fix_selection(); true
    }
    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else { return false };
        self.undo.push(std::mem::replace(&mut self.scene, next)); self.version += 1; self.fix_selection(); true
    }
    pub fn to_json(&self) -> String { serde_json::to_string_pretty(&self.scene).unwrap_or_default() }
    pub fn load_json(&mut self, s: &str) -> Result<(), String> {
        let sc: Scene = serde_json::from_str(s).map_err(|e| format!("invalid scene file: {e}"))?;
        self.edit(|cur| { *cur = sc; Ok(()) })
    }
    /// Wavefront OBJ with transforms baked in.
    pub fn to_obj(&self) -> String { String::from_utf8_lossy(&formats::obj::export(&formats::export_objects(&self.scene))).into_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn winding_matches_normals() {
        for name in Primitive::NAMES {
            let m = Primitive::parse(name).unwrap().mesh();
            for t in m.indices.chunks(3) {
                let p: Vec<V3> = t.iter().map(|&i| m.positions[i as usize]).collect();
                let (a, b): (V3, V3) = (std::array::from_fn(|i| p[1][i] - p[0][i]), std::array::from_fn(|i| p[2][i] - p[0][i]));
                let c = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
                if c.iter().map(|x| x * x).sum::<f32>() < 1e-10 { continue; } // degenerate (cone apex)
                let n = m.normals[t[0] as usize];
                assert!(c[0] * n[0] + c[1] * n[1] + c[2] * n[2] > 0.0, "{name}: inward-facing triangle");
            }
        }
    }

    #[test]
    fn undo_redo_and_atomic_edit() {
        let mut d = Document::new();
        let id = d.edit(|s| Ok(s.add(Primitive::Cube, None, Transform::default(), [1.; 3]))).unwrap();
        assert!(d.edit(|s| { s.remove(id)?; s.remove(999) }).is_err());
        assert_eq!(d.scene.objects.len(), 1); // rolled back
        assert!(d.undo()); assert!(d.scene.objects.is_empty());
        assert!(d.redo()); assert_eq!(d.scene.objects.len(), 1);
    }

    #[test]
    fn obj_export_and_roundtrip() {
        let mut d = Document::new();
        d.edit(|s| Ok(s.add(Primitive::Cube, Some("my cube".into()), Transform { position: [1., 2., 3.], ..Default::default() }, [1.; 3]))).unwrap();
        let obj = d.to_obj();
        assert!(obj.contains("o my_cube") && obj.contains("v 1.5 2.5 3.5") && obj.matches("\nf ").count() == 6);
        let mut d2 = Document::new(); d2.load_json(&d.to_json()).unwrap();
        assert_eq!(d2.scene.objects.len(), 1);
    }

    #[test]
    fn picking_and_selection() {
        let mut s = Scene::default();
        let a = s.add(Primitive::Cube, None, Transform::default(), [1.; 3]);
        let b = s.add(Primitive::Cube, None, Transform { position: [0., 0., -3.], ..Default::default() }, [1.; 3]);
        assert_eq!(s.pick([0., 0., 5.], [0., 0., -1.]), Some(a));
        assert_eq!(s.pick([0., 0., -10.], [0., 0., 1.]), Some(b));
        assert_eq!(s.pick([3., 0., 5.], [0., 0., -1.]), None);
        // asymmetric: box moved to x=5, rotated and stretched
        let o = s.get_mut(a).unwrap();
        o.transform = Transform { position: [5., 0., 0.], rotation: [0., 90., 0.], scale: [1., 1., 4.] };
        // after a 90° Y turn the stretched local z-axis lies along world x (x = 3..7)
        assert_eq!(s.pick([6.5, 0., 5.], [0., 0., -1.]), Some(a));
        assert_eq!(s.pick([7.5, 0., 5.], [0., 0., -1.]), None);
        assert_eq!(s.pick([5., 3., 5.], [0., 0., -1.]), None); // passes above the box
        let mut d = Document::new();
        let id = d.edit(|s| Ok(s.add(Primitive::Cone, None, Transform::default(), [1.; 3]))).unwrap();
        d.select(Some(id)).unwrap();
        assert!(d.select(Some(99)).is_err());
        d.edit(|s| s.remove(id)).unwrap();
        assert_eq!(d.selected, None);
    }
}
