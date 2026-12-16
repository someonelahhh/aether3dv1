//! Editable polygon mesh: primitives, edit operations (extrude/delete), Catmull-Clark subdivision, modifiers.
use crate::{Mesh, Primitive, V3};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::f32::consts::{PI, TAU};

fn vsub(a: V3, b: V3) -> V3 { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] }
fn vadd(a: V3, b: V3) -> V3 { [a[0] + b[0], a[1] + b[1], a[2] + b[2]] }
fn vmul(a: V3, s: f32) -> V3 { [a[0] * s, a[1] * s, a[2] * s] }
fn vdot(a: V3, b: V3) -> f32 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }
fn vcross(a: V3, b: V3) -> V3 { [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]] }
fn vnorm(a: V3) -> V3 { let l = vdot(a, a).sqrt(); if l < 1e-12 { [0.0; 3] } else { vmul(a, 1.0 / l) } }
fn clean(mut f: Vec<u32>) -> Vec<u32> { f.dedup(); while f.len() > 1 && f.first() == f.last() { f.pop(); } f }

const MAX_FACES: usize = 200_000;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PolyMesh { pub verts: Vec<V3>, pub faces: Vec<Vec<u32>> }

impl PolyMesh {
    fn add_vert(&mut self, p: V3) -> u32 {
        if let Some(i) = self.verts.iter().position(|q| vsub(*q, p).iter().all(|x| x.abs() < 1e-5)) { return i as u32; }
        self.verts.push(p);
        (self.verts.len() - 1) as u32
    }
    fn push_face(&mut self, f: Vec<u32>) { let c = clean(f); if c.len() >= 3 { self.faces.push(c); } }

    /// Unit-sized primitive, counter-clockwise faces (outward normals), +Y up.
    pub fn primitive(kind: Primitive) -> PolyMesh {
        let mut m = PolyMesh::default();
        match kind {
            Primitive::Cube | Primitive::Plane => {
                let (x, y, z) = ([1., 0., 0.], [0., 1., 0.], [0., 0., 1.]);
                let neg = |a: V3| [-a[0], -a[1], -a[2]];
                let sides: Vec<(V3, V3, V3, f32)> = if kind == Primitive::Cube {
                    vec![(x, y, z, 0.5), (neg(x), z, y, 0.5), (y, z, x, 0.5), (neg(y), x, z, 0.5), (z, x, y, 0.5), (neg(z), y, x, 0.5)]
                } else { vec![(y, z, x, 0.0)] };
                for (n, u, v, d) in sides {
                    let f: Vec<u32> = [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)].iter()
                        .map(|&(su, sv)| m.add_vert(std::array::from_fn(|i| n[i] * d + u[i] * su + v[i] * sv))).collect();
                    m.faces.push(f);
                }
            }
            Primitive::Custom => {}
            Primitive::Sphere => {
                let (st, sl) = (8u32, 16u32);
                m.verts.push([0.0, 0.5, 0.0]);
                for i in 1..st {
                    let phi = PI * i as f32 / st as f32;
                    for j in 0..sl {
                        let th = TAU * j as f32 / sl as f32;
                        m.verts.push([0.5 * phi.sin() * th.cos(), 0.5 * phi.cos(), 0.5 * phi.sin() * th.sin()]);
                    }
                }
                m.verts.push([0.0, -0.5, 0.0]);
                let bottom = (m.verts.len() - 1) as u32;
                let ring = |i: u32, j: u32| 1 + (i - 1) * sl + (j % sl);
                for j in 0..sl { m.faces.push(vec![0, ring(1, j + 1), ring(1, j)]); }
                for i in 1..st - 1 { for j in 0..sl { m.faces.push(vec![ring(i, j), ring(i, j + 1), ring(i + 1, j + 1), ring(i + 1, j)]); } }
                for j in 0..sl { m.faces.push(vec![ring(st - 1, j), ring(st - 1, j + 1), bottom]); }
            }
            Primitive::Cylinder | Primitive::Cone => {
                let seg = 24usize;
                let (rt, rb) = if kind == Primitive::Cylinder { (0.5f32, 0.5f32) } else { (0.0, 0.5) };
                let top: Vec<u32> = if rt > 0.0 {
                    (0..seg).map(|j| { let t = TAU * j as f32 / seg as f32; m.verts.push([rt * t.cos(), 0.5, rt * t.sin()]); (m.verts.len() - 1) as u32 }).collect()
                } else { m.verts.push([0.0, 0.5, 0.0]); vec![(m.verts.len() - 1) as u32; seg] };
                let bot: Vec<u32> = (0..seg).map(|j| { let t = TAU * j as f32 / seg as f32; m.verts.push([rb * t.cos(), -0.5, rb * t.sin()]); (m.verts.len() - 1) as u32 }).collect();
                for j in 0..seg { let k = (j + 1) % seg; m.push_face(vec![top[j], top[k], bot[k], bot[j]]); }
                if rt > 0.0 { m.faces.push(top.iter().rev().copied().collect()); }
                m.faces.push(bot);
            }
        }
        m
    }

    fn newell(&self, f: &[u32]) -> V3 {
        let mut n = [0.0f32; 3];
        for i in 0..f.len() {
            let (a, b) = (self.verts[f[i] as usize], self.verts[f[(i + 1) % f.len()] as usize]);
            n[0] += (a[1] - b[1]) * (a[2] + b[2]);
            n[1] += (a[2] - b[2]) * (a[0] + b[0]);
            n[2] += (a[0] - b[0]) * (a[1] + b[1]);
        }
        n
    }
    pub fn face_normal(&self, f: usize) -> V3 { vnorm(self.newell(&self.faces[f])) }
    pub fn centroid(&self, f: usize) -> V3 {
        let fc = &self.faces[f];
        vmul(fc.iter().fold([0.0; 3], |s, &i| vadd(s, self.verts[i as usize])), 1.0 / fc.len() as f32)
    }
    pub fn bounds(&self) -> (V3, V3) {
        if self.verts.is_empty() { return ([0.0; 3], [0.0; 3]); }
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for v in &self.verts { for k in 0..3 { lo[k] = lo[k].min(v[k]); hi[k] = hi[k].max(v[k]); } }
        (lo, hi)
    }
    pub fn edges(&self) -> Vec<(u32, u32)> {
        let mut s = BTreeSet::new();
        for f in &self.faces { for i in 0..f.len() { let (a, b) = (f[i], f[(i + 1) % f.len()]); s.insert((a.min(b), a.max(b))); } }
        s.into_iter().collect()
    }

    /// Triangles for rendering/export. Flat = one normal per face; smooth = averaged vertex normals.
    pub fn triangulate(&self, smooth: bool) -> Mesh {
        let mut m = Mesh::default();
        if smooth {
            let mut vn = vec![[0.0f32; 3]; self.verts.len()];
            for f in &self.faces { let n = self.newell(f); for &i in f { vn[i as usize] = vadd(vn[i as usize], n); } }
            m.positions = self.verts.clone();
            m.normals = vn.into_iter().map(vnorm).collect();
            for f in &self.faces { for i in 1..f.len().saturating_sub(1) { m.indices.extend([f[0], f[i], f[i + 1]]); } }
        } else {
            for f in &self.faces {
                let n = vnorm(self.newell(f));
                let base = m.positions.len() as u32;
                for &i in f { m.positions.push(self.verts[i as usize]); m.normals.push(n); }
                for i in 1..f.len().saturating_sub(1) as u32 { m.indices.extend([base, base + i, base + i + 1]); }
            }
        }
        m
    }

    /// One normal per face corner (face order), flat or smooth.
    pub fn corner_normals(&self, smooth: bool) -> Vec<V3> {
        let mut vn = vec![[0.0f32; 3]; self.verts.len()];
        if smooth { for f in &self.faces { let n = self.newell(f); for &i in f { vn[i as usize] = vadd(vn[i as usize], n); } } }
        let mut out = Vec::new();
        for f in &self.faces {
            let fnorm = vnorm(self.newell(f));
            for &i in f { out.push(if smooth { vnorm(vn[i as usize]) } else { fnorm }); }
        }
        out
    }

    /// Nearest face hit by a ray (local space), both sides.
    pub fn ray_face(&self, o: V3, d: V3) -> Option<usize> {
        let mut best: Option<(f32, usize)> = None;
        for (fi, f) in self.faces.iter().enumerate() {
            for i in 1..f.len().saturating_sub(1) {
                let (a, b, c) = (self.verts[f[0] as usize], self.verts[f[i] as usize], self.verts[f[i + 1] as usize]);
                if let Some(t) = ray_tri(o, d, a, b, c) { if best.map_or(true, |(bt, _)| t < bt) { best = Some((t, fi)); } }
            }
        }
        best.map(|b| b.1)
    }

    pub fn compact(&mut self) {
        let mut map = vec![u32::MAX; self.verts.len()];
        let mut nv = Vec::new();
        for f in &mut self.faces {
            for v in f.iter_mut() {
                if map[*v as usize] == u32::MAX { map[*v as usize] = nv.len() as u32; nv.push(self.verts[*v as usize]); }
                *v = map[*v as usize];
            }
        }
        self.verts = nv;
    }
    pub fn delete_faces(&mut self, faces: &[usize]) -> Result<(), String> {
        if let Some(f) = faces.iter().find(|&&f| f >= self.faces.len()) { return Err(format!("face {f} out of range")); }
        let set: HashSet<usize> = faces.iter().copied().collect();
        let mut i = 0;
        self.faces.retain(|_| { i += 1; !set.contains(&(i - 1)) });
        self.compact();
        Ok(())
    }
    pub fn delete_verts(&mut self, verts: &[u32]) -> Result<(), String> {
        if let Some(v) = verts.iter().find(|&&v| v as usize >= self.verts.len()) { return Err(format!("vertex {v} out of range")); }
        let set: HashSet<u32> = verts.iter().copied().collect();
        self.faces.retain(|f| !f.iter().any(|v| set.contains(v)));
        self.compact();
        Ok(())
    }

    /// Extrude faces: duplicates their vertices, rewires the faces to the copies and adds side walls.
    /// Returns the new vertex indices (move them to give the extrusion depth).
    pub fn extrude(&mut self, faces: &[usize]) -> Result<Vec<u32>, String> {
        if faces.is_empty() { return Err("no faces given".into()); }
        if let Some(f) = faces.iter().find(|&&f| f >= self.faces.len()) { return Err(format!("face {f} out of range")); }
        let set: BTreeSet<usize> = faces.iter().copied().collect();
        let mut directed: BTreeSet<(u32, u32)> = BTreeSet::new();
        for &fi in &set { let f = &self.faces[fi]; for i in 0..f.len() { directed.insert((f[i], f[(i + 1) % f.len()])); } }
        let boundary: Vec<(u32, u32)> = directed.iter().filter(|(a, b)| !directed.contains(&(*b, *a))).copied().collect();
        let mut map: BTreeMap<u32, u32> = BTreeMap::new();
        for &fi in &set { for &v in &self.faces[fi] {
            if !map.contains_key(&v) { self.verts.push(self.verts[v as usize]); map.insert(v, (self.verts.len() - 1) as u32); }
        } }
        for &fi in &set { for v in self.faces[fi].iter_mut() { *v = map[v]; } }
        for (a, b) in boundary { self.faces.push(vec![a, b, map[&b], map[&a]]); }
        Ok(map.values().copied().collect())
    }

    pub fn weld(&mut self, eps: f32) {
        let mut keys: HashMap<(i64, i64, i64), u32> = HashMap::new();
        let (mut remap, mut nv) = (Vec::with_capacity(self.verts.len()), Vec::new());
        for p in &self.verts {
            let k = ((p[0] / eps).round() as i64, (p[1] / eps).round() as i64, (p[2] / eps).round() as i64);
            let id = *keys.entry(k).or_insert_with(|| { nv.push(*p); (nv.len() - 1) as u32 });
            remap.push(id);
        }
        self.verts = nv;
        for f in std::mem::take(&mut self.faces) {
            let f = clean(f.into_iter().map(|v| remap[v as usize]).collect());
            if f.len() >= 3 { self.faces.push(f); }
        }
    }

    pub fn mirrored(&self, axis: usize) -> PolyMesh {
        let nv = self.verts.len() as u32;
        let mut out = self.clone();
        for v in &self.verts { let mut p = *v; p[axis] = -p[axis]; out.verts.push(p); }
        for f in &self.faces { out.faces.push(f.iter().rev().map(|&i| i + nv).collect()); }
        out.weld(1e-4);
        out
    }
    pub fn arrayed(&self, count: u32, off: V3) -> PolyMesh {
        let mut out = PolyMesh::default();
        for k in 0..count {
            let base = out.verts.len() as u32;
            for v in &self.verts { out.verts.push(std::array::from_fn(|i| v[i] + off[i] * k as f32)); }
            for f in &self.faces { out.faces.push(f.iter().map(|&i| i + base).collect()); }
        }
        out
    }

    /// One level of Catmull-Clark subdivision (boundaries handled with the standard crease rule).
    pub fn catmull_clark(&self) -> PolyMesh {
        let (nv, nf) = (self.verts.len(), self.faces.len());
        let fp: Vec<V3> = (0..nf).map(|i| self.centroid(i)).collect();
        let mut emap: BTreeMap<(u32, u32), Vec<usize>> = BTreeMap::new();
        for (fi, f) in self.faces.iter().enumerate() {
            for i in 0..f.len() { let (a, b) = (f[i], f[(i + 1) % f.len()]); emap.entry((a.min(b), a.max(b))).or_default().push(fi); }
        }
        let mid = |a: u32, b: u32| vmul(vadd(self.verts[a as usize], self.verts[b as usize]), 0.5);
        let (mut eidx, mut epos): (HashMap<(u32, u32), u32>, Vec<V3>) = (HashMap::new(), Vec::new());
        for (k, (&(a, b), fs)) in emap.iter().enumerate() {
            let pos = if fs.len() == 2 {
                vmul(vadd(vadd(self.verts[a as usize], self.verts[b as usize]), vadd(fp[fs[0]], fp[fs[1]])), 0.25)
            } else { mid(a, b) };
            eidx.insert((a, b), (nv + nf + k) as u32);
            epos.push(pos);
        }
        let (mut vf, mut ve) = (vec![Vec::new(); nv], vec![Vec::<(u32, u32)>::new(); nv]);
        for (fi, f) in self.faces.iter().enumerate() { for &v in f { vf[v as usize].push(fi); } }
        for &(a, b) in emap.keys() { ve[a as usize].push((a, b)); ve[b as usize].push((a, b)); }
        let mut out = PolyMesh::default();
        for v in 0..nv {
            let p = self.verts[v];
            let n = ve[v].len() as f32;
            let boundary: Vec<u32> = ve[v].iter().filter(|e| emap[*e].len() == 1).map(|&(a, b)| if a == v as u32 { b } else { a }).collect();
            let np = if ve[v].is_empty() { p }
            else if !boundary.is_empty() {
                if boundary.len() == 2 {
                    vmul(vadd(vmul(p, 6.0), vadd(self.verts[boundary[0] as usize], self.verts[boundary[1] as usize])), 0.125)
                } else { p }
            } else {
                let f_avg = vmul(vf[v].iter().fold([0.0; 3], |s, &f| vadd(s, fp[f])), 1.0 / vf[v].len() as f32);
                let r_avg = vmul(ve[v].iter().fold([0.0; 3], |s, &(a, b)| vadd(s, mid(a, b))), 1.0 / n);
                vmul(vadd(vadd(f_avg, vmul(r_avg, 2.0)), vmul(p, n - 3.0)), 1.0 / n)
            };
            out.verts.push(np);
        }
        out.verts.extend(fp);
        out.verts.extend(epos);
        for (fi, f) in self.faces.iter().enumerate() {
            let k = f.len();
            for i in 0..k {
                let (v, next, prev) = (f[i], f[(i + 1) % k], f[(i + k - 1) % k]);
                out.faces.push(vec![v, eidx[&(v.min(next), v.max(next))], (nv + fi) as u32, eidx[&(prev.min(v), prev.max(v))]]);
            }
        }
        out
    }
    pub fn subdivided(&self, levels: u8) -> PolyMesh {
        let mut m = self.clone();
        for _ in 0..levels.min(4) {
            if m.faces.len() * 4 > MAX_FACES { break; }
            m = m.catmull_clark();
        }
        m
    }
}

fn ray_tri(o: V3, d: V3, a: V3, b: V3, c: V3) -> Option<f32> {
    let (e1, e2) = (vsub(b, a), vsub(c, a));
    let p = vcross(d, e2);
    let det = vdot(e1, p);
    if det.abs() < 1e-9 { return None; }
    let inv = 1.0 / det;
    let t0 = vsub(o, a);
    let u = vdot(t0, p) * inv;
    if !(0.0..=1.0).contains(&u) { return None; }
    let q = vcross(t0, e1);
    let v = vdot(d, q) * inv;
    if v < 0.0 || u + v > 1.0 { return None; }
    let t = vdot(e2, q) * inv;
    (t > 1e-6).then_some(t)
}

/// Non-destructive modifier stack entry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Modifier { Mirror { axis: u8 }, Array { count: u32, offset: V3 }, Subdivide { levels: u8 } }

impl Modifier {
    pub fn apply(&self, m: &PolyMesh) -> PolyMesh {
        match *self {
            Modifier::Mirror { axis } => m.mirrored(axis as usize % 3),
            Modifier::Array { count, offset } => {
                let c = count.clamp(1, 50);
                if m.faces.len() * c as usize > MAX_FACES { m.clone() } else { m.arrayed(c, offset) }
            }
            Modifier::Subdivide { levels } => m.subdivided(levels),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn closed_and_consistent(m: &PolyMesh) -> bool {
        let mut dir: HashMap<(u32, u32), u32> = HashMap::new();
        for f in &m.faces { for i in 0..f.len() { *dir.entry((f[i], f[(i + 1) % f.len()])).or_default() += 1; } }
        dir.iter().all(|(&(a, b), &c)| c == 1 && dir.get(&(b, a)) == Some(&1))
    }

    #[test]
    fn primitives_face_outward_and_are_closed() {
        for (k, closed) in [(Primitive::Cube, true), (Primitive::Sphere, true), (Primitive::Cylinder, true), (Primitive::Cone, true), (Primitive::Plane, false)] {
            let m = PolyMesh::primitive(k);
            for f in 0..m.faces.len() {
                let (n, c) = (m.face_normal(f), m.centroid(f));
                let want = if k == Primitive::Plane { [0.0, 1.0, 0.0] } else { c };
                assert!(vdot(n, want) > 0.0, "{k:?} face {f} points inward");
            }
            if closed { assert!(closed_and_consistent(&m), "{k:?} not a closed manifold"); }
        }
        let c = PolyMesh::primitive(Primitive::Cube);
        assert_eq!((c.verts.len(), c.faces.len()), (8, 6));
    }

    #[test]
    fn catmull_clark_cube() {
        let s = PolyMesh::primitive(Primitive::Cube).catmull_clark();
        assert_eq!((s.verts.len(), s.faces.len()), (26, 24));
        assert!(closed_and_consistent(&s));
        // corners pull inward (cube corner 0.5 -> 0.4166...)
        assert!(s.verts[0].iter().all(|x| x.abs() < 0.45));
    }

    #[test]
    fn extrude_delete_and_ray() {
        let mut m = PolyMesh::primitive(Primitive::Cube);
        let top = m.ray_face([0.0, 5.0, 0.0], [0.0, -1.0, 0.0]).unwrap();
        assert!(m.face_normal(top)[1] > 0.9);
        let new = m.extrude(&[top]).unwrap();
        assert_eq!((new.len(), m.verts.len(), m.faces.len()), (4, 12, 10));
        for &v in &new { m.verts[v as usize][1] += 0.5; }
        assert!(closed_and_consistent(&m));
        m.delete_faces(&[top]).unwrap();
        assert_eq!(m.faces.len(), 9);
        assert!(m.delete_faces(&[99]).is_err());
        let mut c = PolyMesh::primitive(Primitive::Cube);
        c.delete_verts(&[0]).unwrap();
        assert_eq!((c.verts.len(), c.faces.len()), (7, 3));
    }

    #[test]
    fn modifiers() {
        let mut half = PolyMesh::primitive(Primitive::Cube);
        for v in &mut half.verts { v[0] += 1.0; }
        let mir = Modifier::Mirror { axis: 0 }.apply(&half);
        assert_eq!((mir.verts.len(), mir.faces.len()), (16, 12));
        let arr = Modifier::Array { count: 3, offset: [2.0, 0.0, 0.0] }.apply(&PolyMesh::primitive(Primitive::Cube));
        assert_eq!((arr.verts.len(), arr.faces.len()), (24, 18));
        assert_eq!(Modifier::Subdivide { levels: 2 }.apply(&PolyMesh::primitive(Primitive::Cube)).faces.len(), 96);
    }
}
