//! Procedural mesh generators used by MCP tools (all outward-facing CCW, +Y up).
use crate::{PolyMesh, V3};
use std::f32::consts::TAU;

pub const MAX_SEGMENTS: u32 = 128;
pub const MAX_GRID: u32 = 256;

/// Revolve a (radius, y) profile (listed bottom to top) around the Y axis. Rings with radius 0 collapse to a point.
pub fn lathe(profile: &[[f32; 2]], segments: u32, caps: bool) -> Result<PolyMesh, String> {
    if profile.len() < 2 || profile.len() > 256 { return Err("profile needs 2..256 points".into()); }
    if !(3..=MAX_SEGMENTS).contains(&segments) { return Err(format!("segments must be 3..{MAX_SEGMENTS}")); }
    if profile.iter().flatten().any(|v| !v.is_finite()) || profile.iter().any(|p| p[0] < 0.0) { return Err("profile radii must be finite and >= 0".into()); }
    let mut m = PolyMesh::default();
    let mut rings: Vec<Vec<u32>> = vec![];
    for p in profile {
        if p[0] < 1e-6 { m.verts.push([0.0, p[1], 0.0]); rings.push(vec![(m.verts.len() - 1) as u32; segments as usize]); }
        else {
            rings.push((0..segments).map(|j| { let t = TAU * j as f32 / segments as f32; m.verts.push([p[0] * t.cos(), p[1], p[0] * t.sin()]); (m.verts.len() - 1) as u32 }).collect());
        }
    }
    for i in 0..rings.len() - 1 {
        for j in 0..segments as usize {
            let k = (j + 1) % segments as usize;
            let f = vec![rings[i + 1][j], rings[i + 1][k], rings[i][k], rings[i][j]];
            let mut c = f.clone(); c.dedup(); while c.len() > 1 && c.first() == c.last() { c.pop(); }
            if c.len() >= 3 { m.faces.push(c); }
        }
    }
    if caps {
        let (first, last) = (&rings[0], &rings[rings.len() - 1]);
        if profile[0][0] >= 1e-6 { m.faces.push(first.clone()); }
        if profile[profile.len() - 1][0] >= 1e-6 { m.faces.push(last.iter().rev().copied().collect()); }
    }
    Ok(m)
}

fn area_y(p: &[[f32; 2]]) -> f32 { (0..p.len()).map(|i| { let (a, b) = (p[i], p[(i + 1) % p.len()]); (a[1] - b[1]) * (a[0] + b[0]) }).sum() }

/// Ear clipping for a simple polygon in the XZ plane, counter-clockwise when seen from +Y (positive `area_y`).
fn ear_clip(p: &[[f32; 2]]) -> Vec<[usize; 3]> {
    let cr = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| (b[1] - a[1]) * (c[0] - a[0]) - (b[0] - a[0]) * (c[1] - a[1]);
    let (mut idx, mut out): (Vec<usize>, Vec<[usize; 3]>) = ((0..p.len()).collect(), vec![]);
    let mut guard = 0;
    while idx.len() > 3 && guard < p.len() * p.len() {
        guard += 1;
        let n = idx.len();
        let ear = (0..n).find(|&i| {
            let (a, b, c) = (idx[(i + n - 1) % n], idx[i], idx[(i + 1) % n]);
            if cr(p[a], p[b], p[c]) <= 1e-9 { return false; }
            !idx.iter().any(|&q| q != a && q != b && q != c && cr(p[a], p[b], p[q]) >= 0.0 && cr(p[b], p[c], p[q]) >= 0.0 && cr(p[c], p[a], p[q]) >= 0.0)
        });
        match ear { Some(i) => { out.push([idx[(i + n - 1) % n], idx[i], idx[(i + 1) % n]]); idx.remove(i); } None => break }
    }
    if idx.len() == 3 { out.push([idx[0], idx[1], idx[2]]); }
    out
}

/// Extrude a simple (possibly concave) 2D outline given as [x, z] points upward from y=0 to y=height.
pub fn prism(outline: &[[f32; 2]], height: f32) -> Result<PolyMesh, String> {
    if !(3..=512).contains(&outline.len()) { return Err("outline needs 3..512 points".into()); }
    if outline.iter().flatten().any(|v| !v.is_finite()) || !height.is_finite() || height <= 0.0 { return Err("outline and height must be finite, height > 0".into()); }
    let mut o = outline.to_vec();
    if area_y(&o).abs() < 1e-9 { return Err("outline has zero area".into()); }
    if area_y(&o) < 0.0 { o.reverse(); }
    let n = o.len() as u32;
    let mut m = PolyMesh::default();
    for p in &o { m.verts.push([p[0], 0.0, p[1]]); }
    for p in &o { m.verts.push([p[0], height, p[1]]); }
    for i in 0..n { let j = (i + 1) % n; m.faces.push(vec![i, j, n + j, n + i]); }
    for t in ear_clip(&o) {
        m.faces.push(vec![n + t[0] as u32, n + t[1] as u32, n + t[2] as u32]);
        m.faces.push(vec![t[2] as u32, t[1] as u32, t[0] as u32]);
    }
    Ok(m)
}

pub fn torus(major: f32, minor: f32, major_seg: u32, minor_seg: u32) -> Result<PolyMesh, String> {
    if !(3..=MAX_SEGMENTS).contains(&major_seg) || !(3..=MAX_SEGMENTS).contains(&minor_seg) { return Err(format!("segments must be 3..{MAX_SEGMENTS}")); }
    if !(major.is_finite() && minor.is_finite()) || major <= 0.0 || minor <= 0.0 { return Err("radii must be > 0".into()); }
    let mut m = PolyMesh::default();
    for i in 0..major_seg { for j in 0..minor_seg {
        let (u, v) = (TAU * i as f32 / major_seg as f32, TAU * j as f32 / minor_seg as f32);
        let r = major + minor * v.cos();
        m.verts.push([r * u.cos(), minor * v.sin(), r * u.sin()]);
    } }
    let id = |i: u32, j: u32| (i % major_seg) * minor_seg + (j % minor_seg);
    for i in 0..major_seg { for j in 0..minor_seg { m.faces.push(vec![id(i, j), id(i, j + 1), id(i + 1, j + 1), id(i + 1, j)]); } }
    Ok(m)
}

/// Height-field grid in the XZ plane (centered), `heights` has (nx+1)*(nz+1) values, row-major by z.
pub fn grid(width: f32, depth: f32, nx: u32, nz: u32, heights: Option<&[f32]>) -> Result<PolyMesh, String> {
    if !(1..=MAX_GRID).contains(&nx) || !(1..=MAX_GRID).contains(&nz) { return Err(format!("nx and nz must be 1..{MAX_GRID}")); }
    if !(width.is_finite() && depth.is_finite()) || width <= 0.0 || depth <= 0.0 { return Err("width and depth must be > 0".into()); }
    let count = ((nx + 1) * (nz + 1)) as usize;
    if let Some(h) = heights { if h.len() != count { return Err(format!("heights must have {count} values ((nx+1)*(nz+1))")); } if h.iter().any(|v| !v.is_finite()) { return Err("heights must be finite".into()); } }
    let mut m = PolyMesh::default();
    for j in 0..=nz { for i in 0..=nx {
        let y = heights.map_or(0.0, |h| h[(j * (nx + 1) + i) as usize]);
        m.verts.push([-width / 2.0 + width * i as f32 / nx as f32, y, -depth / 2.0 + depth * j as f32 / nz as f32]);
    } }
    let id = |i: u32, j: u32| j * (nx + 1) + i;
    for j in 0..nz { for i in 0..nx { m.faces.push(vec![id(i, j), id(i, j + 1), id(i + 1, j + 1), id(i + 1, j)]); } }
    Ok(m)
}

/// Validates and builds a mesh from raw data.
pub fn raw(vertices: Vec<V3>, faces: Vec<Vec<u32>>) -> Result<PolyMesh, String> {
    if vertices.is_empty() || faces.is_empty() { return Err("mesh needs vertices and faces".into()); }
    if vertices.len() > 100_000 || faces.len() > 100_000 { return Err("mesh too large (max 100000 vertices / faces per mesh)".into()); }
    if vertices.iter().flatten().any(|v| !v.is_finite()) { return Err("vertices must be finite numbers".into()); }
    for (i, f) in faces.iter().enumerate() {
        if f.len() < 3 { return Err(format!("face {i} has fewer than 3 vertices")); }
        if let Some(v) = f.iter().find(|&&v| v as usize >= vertices.len()) { return Err(format!("face {i} references vertex {v} but only {} vertices were given", vertices.len())); }
    }
    Ok(PolyMesh { verts: vertices, faces })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn dot(a: V3, b: V3) -> f32 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }

    #[test]
    fn lathe_makes_closed_outward_solid() {
        let m = lathe(&[[0.0, -0.5], [0.5, -0.5], [0.5, 0.5], [0.0, 0.5]], 16, true).unwrap();
        for f in 0..m.faces.len() { assert!(dot(m.face_normal(f), m.centroid(f)) > 0.0, "face {f} inward"); }
        assert!(lathe(&[[1.0, 0.0]], 8, true).is_err() && lathe(&[[1.0, 0.0], [1.0, 1.0]], 2, true).is_err());
    }
    #[test]
    fn torus_faces_point_away_from_tube() {
        let m = torus(1.0, 0.3, 24, 12).unwrap();
        for f in 0..m.faces.len() {
            let c = m.centroid(f);
            let l = (c[0] * c[0] + c[2] * c[2]).sqrt();
            let tube_center = [c[0] / l, 0.0, c[2] / l];
            assert!(dot(m.face_normal(f), [c[0] - tube_center[0], c[1], c[2] - tube_center[2]]) > 0.0, "face {f} inward");
        }
    }
    #[test]
    fn prism_handles_concave_outline_and_orientation() {
        // L shape, given clockwise on purpose
        let l = [[0.0, 0.0], [0.0, 2.0], [1.0, 2.0], [1.0, 1.0], [2.0, 1.0], [2.0, 0.0]];
        let m = prism(&l, 1.0).unwrap();
        assert_eq!(m.faces.len(), 6 + 2 * 4); // 6 sides + two caps of (6-2) triangles
        let up = m.faces.iter().enumerate().filter(|(_, f)| f.len() == 3).map(|(i, _)| m.face_normal(i)[1]).collect::<Vec<_>>();
        assert!(up.iter().filter(|&&y| y > 0.9).count() == 4 && up.iter().filter(|&&y| y < -0.9).count() == 4);
        let c = [0.8, 0.5, 0.8];
        for (i, f) in m.faces.iter().enumerate().filter(|(_, f)| f.len() == 4) { assert!(dot(m.face_normal(i), [m.centroid(i)[0] - c[0], 0.0, m.centroid(i)[2] - c[2]]) > -0.7, "{f:?}"); }
        assert!(prism(&[[0.0, 0.0], [1.0, 1.0], [2.0, 2.0]], 1.0).is_err());
    }
    #[test]
    fn grid_and_raw_validation() {
        let g = grid(2.0, 2.0, 2, 2, Some(&[0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0])).unwrap();
        assert_eq!((g.verts.len(), g.faces.len()), (9, 4));
        assert!(g.face_normal(0)[1] > 0.0);
        assert!(grid(1.0, 1.0, 2, 2, Some(&[0.0])).is_err());
        assert!(raw(vec![[0.0; 3]; 3], vec![vec![0, 1, 5]]).is_err());
        assert!(raw(vec![[0.0, 0.0, f32::NAN]; 3], vec![vec![0, 1, 2]]).is_err());
        assert!(raw(vec![[0.0; 3]; 3], vec![vec![0, 1, 2]]).is_ok());
    }
}
