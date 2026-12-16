use super::{ExportObj, Imported, f32le, rd, u32le};
use crate::{PolyMesh, Transform, V3};

fn cross_norm(a: V3, b: V3, c: V3) -> V3 {
    let (u, v) = ([b[0] - a[0], b[1] - a[1], b[2] - a[2]], [c[0] - a[0], c[1] - a[1], c[2] - a[2]]);
    let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
    let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-12);
    [n[0] / l, n[1] / l, n[2] / l]
}

/// Binary STL, world-space triangles (STL has no transforms or colors).
pub fn export(objs: &[ExportObj]) -> Vec<u8> {
    let mut tris: Vec<[V3; 3]> = vec![];
    for o in objs {
        let w: Vec<V3> = o.mesh.verts.iter().map(|p| o.transform.point(*p)).collect();
        for f in &o.mesh.faces { for i in 1..f.len() - 1 { tris.push([w[f[0] as usize], w[f[i] as usize], w[f[i + 1] as usize]]); } }
    }
    let mut out = vec![0u8; 80];
    out[..8].copy_from_slice(b"Aether3D");
    out.extend((tris.len() as u32).to_le_bytes());
    for t in tris {
        for v in cross_norm(t[0], t[1], t[2]).iter().chain(t.iter().flatten()) { out.extend(v.to_le_bytes()); }
        out.extend([0u8, 0u8]);
    }
    out
}

pub fn import(b: &[u8]) -> Result<Vec<Imported>, String> {
    let mut tris: Vec<[V3; 3]> = vec![];
    let binary = b.len() >= 84 && 84 + 50 * u32le(b, 80)? as usize == b.len();
    if binary {
        for i in 0..u32le(b, 80)? as usize {
            let o = 84 + i * 50 + 12;
            let mut t = [[0.0f32; 3]; 3];
            for (v, vert) in t.iter_mut().enumerate() { for (k, x) in vert.iter_mut().enumerate() { *x = f32le(b, o + v * 12 + k * 4)?; } }
            tris.push(t);
        }
    } else {
        let text = String::from_utf8_lossy(b);
        if !text.trim_start().starts_with("solid") { return Err("not an STL file".into()); }
        let pts: Vec<V3> = text.lines().filter_map(|l| {
            let mut it = l.split_whitespace();
            if it.next()? != "vertex" { return None; }
            let c: Vec<f32> = it.filter_map(|x| x.parse().ok()).collect();
            (c.len() == 3).then(|| [c[0], c[1], c[2]])
        }).collect();
        tris = pts.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
    }
    let _ = rd;
    let mut m = PolyMesh::default();
    for (i, t) in tris.iter().enumerate() { for v in t { m.verts.push(*v); } let b = (i * 3) as u32; m.faces.push(vec![b, b + 1, b + 2]); }
    m.weld(1e-5);
    Ok(vec![Imported { name: "stl_mesh".into(), mesh: m, transform: Transform::default(), color: None }])
}
