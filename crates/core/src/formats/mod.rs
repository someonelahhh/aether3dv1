//! Import/export: OBJ, STL, glTF/GLB, FBX (binary) and USD (ASCII).
use crate::{PolyMesh, Primitive, Scene, Transform, V3};

pub mod fbx;
pub mod gltf;
pub mod obj;
pub mod stl;
pub mod usd;

pub const FORMATS: [&str; 7] = ["glb", "gltf", "fbx", "obj", "stl", "usd", "usda"];
pub const BLEND_MSG: &str = ".blend is Blender's private binary format and cannot be read or written reliably outside Blender. Export GLB, FBX, OBJ or USD instead (Blender opens all of them via File > Import), or convert with tools/to_blend.py.";

pub type Mat4 = [[f32; 4]; 4]; // column-major: m[col][row]

pub struct Imported { pub name: String, pub mesh: PolyMesh, pub transform: Transform, pub color: Option<V3> }
pub struct ExportObj { pub name: String, pub transform: Transform, pub color: V3, pub mesh: PolyMesh, pub smooth: bool }

pub fn export_objects(scene: &Scene) -> Vec<ExportObj> {
    scene.objects.iter()
        .map(|o| ExportObj { name: o.name.clone(), transform: o.transform, color: o.color, mesh: o.evaluated(), smooth: o.smooth })
        .filter(|e| !e.mesh.faces.is_empty()).collect()
}

pub fn ext_of(name: &str) -> String { name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default() }

pub fn import(bytes: &[u8], ext: &str) -> Result<Vec<Imported>, String> {
    let items = match ext {
        "obj" => obj::import(bytes)?,
        "stl" => stl::import(bytes)?,
        "glb" | "gltf" => gltf::import(bytes)?,
        "fbx" => fbx::import(bytes)?,
        "usd" | "usda" => usd::import(bytes)?,
        "blend" => return Err(BLEND_MSG.into()),
        e => return Err(format!("unsupported format '.{e}' (supported: {})", FORMATS.join(", "))),
    };
    if items.is_empty() { Err("no meshes found in file".into()) } else { Ok(items) }
}

pub fn export(scene: &Scene, ext: &str) -> Result<Vec<u8>, String> {
    if ext == "blend" { return Err(BLEND_MSG.into()); }
    let objs = export_objects(scene);
    if objs.is_empty() { return Err("scene has nothing to export".into()); }
    Ok(match ext {
        "obj" => obj::export(&objs),
        "stl" => stl::export(&objs),
        "glb" => gltf::export(&objs, true),
        "gltf" => gltf::export(&objs, false),
        "fbx" => fbx::export(&objs),
        "usd" | "usda" => usd::export(&objs),
        e => return Err(format!("unsupported format '.{e}' (supported: {})", FORMATS.join(", "))),
    })
}

impl Scene {
    /// Adds imported meshes as editable objects; returns their ids.
    pub fn add_imported(&mut self, items: Vec<Imported>) -> Vec<u32> {
        items.into_iter().map(|it| {
            let id = self.add(Primitive::Custom, Some(it.name), it.transform, it.color.unwrap_or([0.8, 0.8, 0.8]));
            if let Some(o) = self.objects.iter_mut().find(|o| o.id == id) { o.mesh = Some(it.mesh); }
            id
        }).collect()
    }
}

pub(crate) fn mat_mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut c = [[0.0f32; 4]; 4];
    for col in 0..4 { for row in 0..4 { c[col][row] = (0..4).map(|k| a[k][row] * b[col][k]).sum(); } }
    c
}
pub(crate) const IDENTITY: Mat4 = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.], [0., 0., 0., 1.]];

/// Quaternion (x,y,z,w) from rotation columns.
pub(crate) fn quat_from_cols(c: [V3; 3]) -> [f32; 4] {
    let (m00, m01, m02, m10, m11, m12, m20, m21, m22) = (c[0][0], c[1][0], c[2][0], c[0][1], c[1][1], c[2][1], c[0][2], c[1][2], c[2][2]);
    let tr = m00 + m11 + m22;
    let (x, y, z, w) = if tr > 0.0 { let s = (tr + 1.0).sqrt() * 2.0; ((m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, 0.25 * s) }
    else if m00 > m11 && m00 > m22 { let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0; (0.25 * s, (m01 + m10) / s, (m02 + m20) / s, (m21 - m12) / s) }
    else if m11 > m22 { let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0; ((m01 + m10) / s, 0.25 * s, (m12 + m21) / s, (m02 - m20) / s) }
    else { let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0; ((m02 + m20) / s, (m12 + m21) / s, 0.25 * s, (m10 - m01) / s) };
    let l = (x * x + y * y + z * z + w * w).sqrt().max(1e-9);
    [x / l, y / l, z / l, w / l]
}
pub(crate) fn quat_to_cols(q: [f32; 4]) -> [V3; 3] {
    let [x, y, z, w] = q;
    [[1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y + z * w), 2.0 * (x * z - y * w)],
     [2.0 * (x * y - z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z + x * w)],
     [2.0 * (x * z + y * w), 2.0 * (y * z - x * w), 1.0 - 2.0 * (x * x + y * y)]]
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
pub(crate) fn b64_encode(d: &[u8]) -> String {
    let mut s = String::with_capacity(d.len() * 4 / 3 + 4);
    for c in d.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 { if i <= c.len() { s.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char); } else { s.push('='); } }
    }
    s
}
pub(crate) fn b64_decode(s: &str) -> Result<Vec<u8>, String> {
    let (mut out, mut acc, mut bits) = (Vec::with_capacity(s.len() * 3 / 4), 0u32, 0);
    for ch in s.bytes().filter(|b| !b.is_ascii_whitespace() && *b != b'=') {
        let v = B64.iter().position(|&x| x == ch).ok_or("bad base64 data")? as u32;
        acc = acc << 6 | v; bits += 6;
        if bits >= 8 { bits -= 8; out.push((acc >> bits) as u8); acc &= (1 << bits) - 1; }
    }
    Ok(out)
}

pub(crate) fn rd<'a>(d: &'a [u8], pos: usize, n: usize) -> Result<&'a [u8], String> {
    d.get(pos..pos.checked_add(n).ok_or("file truncated")?).ok_or_else(|| "file truncated".to_string())
}
pub(crate) fn u32le(d: &[u8], pos: usize) -> Result<u32, String> { Ok(u32::from_le_bytes(rd(d, pos, 4)?.try_into().unwrap())) }
pub(crate) fn f32le(d: &[u8], pos: usize) -> Result<f32, String> { Ok(f32::from_le_bytes(rd(d, pos, 4)?.try_into().unwrap())) }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn base64_and_quat_roundtrip() {
        for n in 0..9 { let d: Vec<u8> = (0..n as u8).map(|x| x.wrapping_mul(37)).collect(); assert_eq!(b64_decode(&b64_encode(&d)).unwrap(), d); }
        let t = Transform { position: [1., 2., 3.], rotation: [30., -50., 120.], scale: [1., 1., 1.] };
        let q = quat_from_cols(t.rotation_cols());
        let back = quat_to_cols(q);
        for i in 0..3 { for k in 0..3 { assert!((back[i][k] - t.rotation_cols()[i][k]).abs() < 1e-5); } }
    }
    #[test]
    fn matrix_roundtrip_including_mirror() {
        for t in [Transform { position: [1., -2., 3.], rotation: [20., 40., -70.], scale: [1.0, 2.0, 0.5] },
                  Transform { position: [0., 0., 0.], rotation: [0., 90., 0.], scale: [3., 3., 3.] },
                  Transform { position: [0., 1., 0.], rotation: [10., 20., 30.], scale: [-1.0, 1.0, 1.0] }] {
            let (m, r) = (t.to_matrix(), Transform::from_matrix(t.to_matrix()).to_matrix());
            for c in 0..4 { for k in 0..4 { assert!((m[c][k] - r[c][k]).abs() < 1e-4, "{t:?}"); } }
        }
    }
}

#[cfg(test)]
pub(crate) fn sample_scene() -> Scene {
    let mut s = Scene::default();
    s.add(Primitive::Cube, Some("Box A".into()), Transform { position: [1.0, 2.0, 3.0], rotation: [10.0, 35.0, -20.0], scale: [1.0, 2.0, 0.5] }, [1.0, 0.25, 0.1]);
    s.add(Primitive::Sphere, Some("Ball".into()), Transform { position: [-2.0, 0.0, 0.0], ..Default::default() }, [0.1, 0.4, 0.9]);
    s.add(Primitive::Cone, None, Transform::default(), [0.2, 0.8, 0.2]);
    s
}
#[cfg(test)]
pub(crate) fn check_roundtrip(ext: &str, expect_objects: usize, tol: f32) {
    let sc = sample_scene();
    let bytes = export(&sc, ext).unwrap();
    let items = import(&bytes, ext).unwrap();
    assert_eq!(items.len(), expect_objects, "{ext}: object count");
    // total world-space bounding box must match the original scene
    let bb = |pts: Vec<V3>| { let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]); for p in pts { for k in 0..3 { lo[k] = lo[k].min(p[k]); hi[k] = hi[k].max(p[k]); } } (lo, hi) };
    let orig = bb(sc.objects.iter().flat_map(|o| o.evaluated().verts.into_iter().map(move |v| o.transform.point(v))).collect());
    let got = bb(items.iter().flat_map(|i| i.mesh.verts.iter().map(|v| i.transform.point(*v))).collect::<Vec<_>>());
    for k in 0..3 { assert!((orig.0[k] - got.0[k]).abs() < tol && (orig.1[k] - got.1[k]).abs() < tol, "{ext}: bounds {orig:?} vs {got:?}"); }
}
