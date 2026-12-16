use super::{ExportObj, Imported};
use crate::{PolyMesh, Transform, V3};
use std::collections::HashMap;

pub fn export(objs: &[ExportObj]) -> Vec<u8> {
    let mut s = String::from("# Aether3D export\n");
    let (mut base, mut nbase) = (1usize, 1usize);
    for o in objs {
        s += &format!("o {}\n", o.name.replace(char::is_whitespace, "_"));
        for p in &o.mesh.verts { let w = o.transform.point(*p); s += &format!("v {} {} {}\n", w[0], w[1], w[2]); }
        let cn = o.mesh.corner_normals(o.smooth);
        for n in &cn { let w = o.transform.normal(*n); s += &format!("vn {} {} {}\n", w[0], w[1], w[2]); }
        let mut c = 0;
        for f in &o.mesh.faces {
            s += "f";
            for &v in f { s += &format!(" {}//{}", v as usize + base, nbase + c); c += 1; }
            s += "\n";
        }
        base += o.mesh.verts.len();
        nbase += cn.len();
    }
    s.into_bytes()
}

pub fn import(bytes: &[u8]) -> Result<Vec<Imported>, String> {
    let text = String::from_utf8_lossy(bytes);
    let mut verts: Vec<V3> = vec![];
    let mut groups: Vec<(String, Vec<Vec<u32>>)> = vec![("obj".into(), vec![])];
    for line in text.lines() {
        let mut it = line.split_whitespace();
        match it.next() {
            Some("v") => { let c: Vec<f32> = it.take(3).filter_map(|x| x.parse().ok()).collect(); if c.len() == 3 { verts.push([c[0], c[1], c[2]]); } }
            Some("o") | Some("g") => {
                let n = it.collect::<Vec<_>>().join("_");
                let n = if n.is_empty() { "obj".to_string() } else { n };
                if groups.last().map_or(false, |g| g.1.is_empty()) { groups.last_mut().unwrap().0 = n; } else { groups.push((n, vec![])); }
            }
            Some("f") => {
                let n = verts.len() as i64;
                let f: Vec<u32> = it.filter_map(|t| t.split('/').next()?.parse::<i64>().ok())
                    .filter_map(|i| { let idx = if i < 0 { n + i } else { i - 1 }; (idx >= 0 && idx < n).then_some(idx as u32) }).collect();
                if f.len() >= 3 { groups.last_mut().unwrap().1.push(f); }
            }
            _ => {}
        }
    }
    Ok(groups.into_iter().filter(|g| !g.1.is_empty()).map(|(name, faces)| {
        let (mut m, mut map) = (PolyMesh::default(), HashMap::<u32, u32>::new());
        for f in faces {
            let f2: Vec<u32> = f.iter().map(|&v| *map.entry(v).or_insert_with(|| { m.verts.push(verts[v as usize]); (m.verts.len() - 1) as u32 })).collect();
            m.faces.push(f2);
        }
        Imported { name, mesh: m, transform: Transform::default(), color: None }
    }).collect())
}
