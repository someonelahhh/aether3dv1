//! Binary FBX 7.4: export meshes (+transform, diffuse color, normals); import geometry, transforms and diffuse colors.
//! Not supported: ASCII FBX, skinning, animation, textures.
use super::{rd, u32le, ExportObj, Imported};
use crate::{PolyMesh, Transform, V3};
use std::collections::HashMap;

const MAGIC: &[u8] = b"Kaydara FBX Binary  \0\x1a\0";
const VERSION: u32 = 7400;

// ---------- writer ----------
enum P { I(i32), L(i64), D(f64), S(String), Ad(Vec<f64>), Ai(Vec<i32>) }
struct N { name: &'static str, props: Vec<P>, kids: Vec<N> }
fn n(name: &'static str, props: Vec<P>, kids: Vec<N>) -> N { N { name, props, kids } }
fn s(x: &str) -> P { P::S(x.to_string()) }

fn write_node(out: &mut Vec<u8>, node: &N) {
    let start = out.len();
    out.extend([0u8; 12]);
    out.push(node.name.len() as u8);
    out.extend(node.name.as_bytes());
    let pstart = out.len();
    for p in &node.props {
        match p {
            P::I(v) => { out.push(b'I'); out.extend(v.to_le_bytes()); }
            P::L(v) => { out.push(b'L'); out.extend(v.to_le_bytes()); }
            P::D(v) => { out.push(b'D'); out.extend(v.to_le_bytes()); }
            P::S(v) => { out.push(b'S'); out.extend((v.len() as u32).to_le_bytes()); out.extend(v.as_bytes()); }
            P::Ad(v) => { out.push(b'd'); out.extend((v.len() as u32).to_le_bytes()); out.extend(0u32.to_le_bytes()); out.extend((v.len() as u32 * 8).to_le_bytes()); for x in v { out.extend(x.to_le_bytes()); } }
            P::Ai(v) => { out.push(b'i'); out.extend((v.len() as u32).to_le_bytes()); out.extend(0u32.to_le_bytes()); out.extend((v.len() as u32 * 4).to_le_bytes()); for x in v { out.extend(x.to_le_bytes()); } }
        }
    }
    let plen = (out.len() - pstart) as u32;
    if !node.kids.is_empty() { for k in &node.kids { write_node(out, k); } out.extend([0u8; 13]); }
    let end = out.len() as u32;
    out[start..start + 4].copy_from_slice(&end.to_le_bytes());
    out[start + 4..start + 8].copy_from_slice(&(node.props.len() as u32).to_le_bytes());
    out[start + 8..start + 12].copy_from_slice(&plen.to_le_bytes());
}

fn prop70(name: &str, ty: &str, flags: &str, vals: &[f64]) -> N {
    let mut p = vec![s(name), s(ty), s(""), s(flags)];
    p.extend(vals.iter().map(|v| P::D(*v)));
    n("P", p, vec![])
}

pub fn export(objs: &[ExportObj]) -> Vec<u8> {
    let (mut objects, mut conns) = (vec![], vec![]);
    for (i, o) in objs.iter().enumerate() {
        let (gid, mid, matid) = (2000 + i as i64, 1000 + i as i64, 3000 + i as i64);
        let verts: Vec<f64> = o.mesh.verts.iter().flatten().map(|v| *v as f64).collect();
        let mut idx = vec![];
        for f in &o.mesh.faces { for (k, &v) in f.iter().enumerate() { idx.push(if k + 1 == f.len() { -(v as i32) - 1 } else { v as i32 }); } }
        let normals: Vec<f64> = o.mesh.corner_normals(o.smooth).iter().flatten().map(|v| *v as f64).collect();
        objects.push(n("Geometry", vec![P::L(gid), s(&format!("{}\0\u{1}Geometry", o.name)), s("Mesh")], vec![
            n("GeometryVersion", vec![P::I(124)], vec![]),
            n("Vertices", vec![P::Ad(verts)], vec![]),
            n("PolygonVertexIndex", vec![P::Ai(idx)], vec![]),
            n("LayerElementNormal", vec![P::I(0)], vec![
                n("Version", vec![P::I(101)], vec![]), n("Name", vec![s("")], vec![]),
                n("MappingInformationType", vec![s("ByPolygonVertex")], vec![]), n("ReferenceInformationType", vec![s("Direct")], vec![]),
                n("Normals", vec![P::Ad(normals)], vec![])]),
            n("LayerElementMaterial", vec![P::I(0)], vec![
                n("Version", vec![P::I(101)], vec![]), n("Name", vec![s("")], vec![]),
                n("MappingInformationType", vec![s("AllSame")], vec![]), n("ReferenceInformationType", vec![s("IndexToDirect")], vec![]),
                n("Materials", vec![P::Ai(vec![0])], vec![])]),
            n("Layer", vec![P::I(0)], vec![
                n("Version", vec![P::I(100)], vec![]),
                n("LayerElement", vec![], vec![n("Type", vec![s("LayerElementNormal")], vec![]), n("TypedIndex", vec![P::I(0)], vec![])]),
                n("LayerElement", vec![], vec![n("Type", vec![s("LayerElementMaterial")], vec![]), n("TypedIndex", vec![P::I(0)], vec![])])]),
        ]));
        let d = |v: V3| [v[0] as f64, v[1] as f64, v[2] as f64];
        objects.push(n("Model", vec![P::L(mid), s(&format!("{}\0\u{1}Model", o.name)), s("Mesh")], vec![
            n("Version", vec![P::I(232)], vec![]),
            n("Properties70", vec![], vec![
                prop70("Lcl Translation", "Lcl Translation", "A", &d(o.transform.position)),
                prop70("Lcl Rotation", "Lcl Rotation", "A", &d(o.transform.rotation)),
                prop70("Lcl Scaling", "Lcl Scaling", "A", &d(o.transform.scale))]),
            n("Shading", vec![P::S("T".into())], vec![]), n("Culling", vec![s("CullingOff")], vec![])]));
        objects.push(n("Material", vec![P::L(matid), s(&format!("{}\0\u{1}Material", o.name)), s("")], vec![
            n("Version", vec![P::I(102)], vec![]), n("ShadingModel", vec![s("phong")], vec![]),
            n("Properties70", vec![], vec![prop70("DiffuseColor", "Color", "A", &d(o.color))])]));
        conns.push(n("C", vec![s("OO"), P::L(mid), P::L(0)], vec![]));
        conns.push(n("C", vec![s("OO"), P::L(gid), P::L(mid)], vec![]));
        conns.push(n("C", vec![s("OO"), P::L(matid), P::L(mid)], vec![]));
    }
    let cnt = objs.len() as i32;
    let ot = |name: &str, c: i32| n("ObjectType", vec![s(name)], vec![n("Count", vec![P::I(c)], vec![])]);
    let top = vec![
        n("FBXHeaderExtension", vec![], vec![n("FBXHeaderVersion", vec![P::I(1003)], vec![]), n("FBXVersion", vec![P::I(VERSION as i32)], vec![]), n("Creator", vec![s("Aether3D")], vec![])]),
        n("GlobalSettings", vec![], vec![n("Version", vec![P::I(1000)], vec![]), n("Properties70", vec![], vec![
            prop70("UpAxis", "int", "Integer", &[]), prop70("UnitScaleFactor", "double", "Number", &[100.0])])]),
        n("Definitions", vec![], vec![n("Version", vec![P::I(100)], vec![]), n("Count", vec![P::I(1 + cnt * 3)], vec![]),
            ot("GlobalSettings", 1), ot("Model", cnt), ot("Geometry", cnt), ot("Material", cnt)]),
        n("Objects", vec![], objects),
        n("Connections", vec![], conns),
    ];
    // UpAxis/UnitScaleFactor need typed values: patch the two P nodes with their real values
    let mut top = top;
    if let Some(gs) = top.get_mut(1) { if let Some(pr) = gs.kids.get_mut(1) {
        pr.kids = vec![
            n("P", vec![s("UpAxis"), s("int"), s("Integer"), s(""), P::I(1)], vec![]),
            n("P", vec![s("UpAxisSign"), s("int"), s("Integer"), s(""), P::I(1)], vec![]),
            n("P", vec![s("FrontAxis"), s("int"), s("Integer"), s(""), P::I(2)], vec![]),
            n("P", vec![s("FrontAxisSign"), s("int"), s("Integer"), s(""), P::I(1)], vec![]),
            n("P", vec![s("CoordAxis"), s("int"), s("Integer"), s(""), P::I(0)], vec![]),
            n("P", vec![s("CoordAxisSign"), s("int"), s("Integer"), s(""), P::I(1)], vec![]),
            n("P", vec![s("UnitScaleFactor"), s("double"), s("Number"), s(""), P::D(100.0)], vec![])];
    } }
    let mut out = MAGIC.to_vec();
    out.extend(VERSION.to_le_bytes());
    for t in &top { write_node(&mut out, t); }
    out.extend([0u8; 13]);
    out.extend(b"\xfa\xbc\xab\x09\xd0\xc8\xd4\x66\xb1\x76\xfb\x83\x1c\xf7\x26\x7e");
    out.extend([0u8; 4]);
    let pad = ((out.len() + 15) & !15) - out.len();
    out.extend(vec![0u8; if pad == 0 { 16 } else { pad }]);
    out.extend(VERSION.to_le_bytes());
    out.extend([0u8; 120]);
    out.extend(b"\xf8\x5a\x8c\x6a\xde\xf5\xd9\x7e\xec\xe9\x0c\xe3\x75\x8f\x29\x0b");
    out
}

// ---------- reader ----------
#[derive(Debug, Clone)]
enum Prop { I(i64), F(f64), S(String), A(Vec<f64>) }
struct Node { name: String, props: Vec<Prop>, kids: Vec<Node> }

fn num_at(d: &[u8], pos: usize, big: bool) -> Result<u64, String> {
    Ok(if big { u64::from_le_bytes(rd(d, pos, 8)?.try_into().unwrap()) } else { u32le(d, pos)? as u64 })
}

fn parse_nodes(d: &[u8], pos: &mut usize, big: bool, depth: usize) -> Result<Vec<Node>, String> {
    if depth > 32 { return Err("FBX nesting too deep".into()); }
    let w = if big { 8 } else { 4 };
    let mut out = vec![];
    loop {
        if *pos + 3 * w + 1 > d.len() { break; }
        let end = num_at(d, *pos, big)? as usize;
        let nprops = num_at(d, *pos + w, big)? as usize;
        let namelen = rd(d, *pos + 3 * w, 1)?[0] as usize;
        if end == 0 { *pos += 3 * w + 1; break; }
        let name = String::from_utf8_lossy(rd(d, *pos + 3 * w + 1, namelen)?).into_owned();
        let mut p = *pos + 3 * w + 1 + namelen;
        let mut props = vec![];
        for _ in 0..nprops {
            let t = rd(d, p, 1)?[0]; p += 1;
            match t {
                b'Y' => { props.push(Prop::I(i16::from_le_bytes(rd(d, p, 2)?.try_into().unwrap()) as i64)); p += 2; }
                b'C' => { props.push(Prop::I(rd(d, p, 1)?[0] as i64)); p += 1; }
                b'I' => { props.push(Prop::I(i32::from_le_bytes(rd(d, p, 4)?.try_into().unwrap()) as i64)); p += 4; }
                b'F' => { props.push(Prop::F(f32::from_le_bytes(rd(d, p, 4)?.try_into().unwrap()) as f64)); p += 4; }
                b'D' => { props.push(Prop::F(f64::from_le_bytes(rd(d, p, 8)?.try_into().unwrap()))); p += 8; }
                b'L' => { props.push(Prop::I(i64::from_le_bytes(rd(d, p, 8)?.try_into().unwrap()))); p += 8; }
                b'S' | b'R' => {
                    let l = u32le(d, p)? as usize; p += 4;
                    let b = rd(d, p, l)?; p += l;
                    if t == b'S' { props.push(Prop::S(String::from_utf8_lossy(b).into_owned())); }
                }
                b'f' | b'd' | b'l' | b'i' | b'b' => {
                    let (count, enc, clen) = (u32le(d, p)? as usize, u32le(d, p + 4)?, u32le(d, p + 8)? as usize);
                    let raw = rd(d, p + 12, clen)?; p += 12 + clen;
                    let bytes = if enc == 1 { miniz_oxide::inflate::decompress_to_vec_zlib(raw).map_err(|_| "bad zlib array in FBX".to_string())? } else { raw.to_vec() };
                    let sz = match t { b'd' | b'l' => 8, b'b' => 1, _ => 4 };
                    if bytes.len() < count.saturating_mul(sz) { return Err("FBX array too short".into()); }
                    props.push(Prop::A((0..count).map(|i| { let c = &bytes[i * sz..(i + 1) * sz]; match t {
                        b'd' => f64::from_le_bytes(c.try_into().unwrap()), b'f' => f32::from_le_bytes(c.try_into().unwrap()) as f64,
                        b'l' => i64::from_le_bytes(c.try_into().unwrap()) as f64, b'i' => i32::from_le_bytes(c.try_into().unwrap()) as f64, _ => c[0] as f64 } }).collect()));
                }
                _ => return Err(format!("unknown FBX property type {t}")),
            }
        }
        let mut kids = vec![];
        if p < end { let mut kp = p; kids = parse_nodes(d, &mut kp, big, depth + 1)?; }
        *pos = end;
        out.push(Node { name, props, kids });
    }
    Ok(out)
}

fn pid(p: &Prop) -> Option<i64> { if let Prop::I(i) = p { Some(*i) } else { None } }
fn pname(p: Option<&Prop>) -> String { if let Some(Prop::S(s)) = p { s.split('\0').next().unwrap_or("").to_string() } else { String::new() } }
fn p70(node: &Node, key: &str) -> Option<[f64; 3]> {
    let pr = node.kids.iter().find(|k| k.name == "Properties70")?;
    let p = pr.kids.iter().find(|k| matches!(k.props.first(), Some(Prop::S(s)) if s == key))?;
    let v: Vec<f64> = p.props.iter().skip(4).filter_map(|x| if let Prop::F(f) = x { Some(*f) } else { None }).collect();
    (v.len() >= 3).then(|| [v[0], v[1], v[2]])
}

pub fn import(d: &[u8]) -> Result<Vec<Imported>, String> {
    if !d.starts_with(b"Kaydara FBX Binary") { return Err("only binary FBX is supported (this looks like ASCII FBX); export binary FBX from your DCC tool".into()); }
    let ver = u32le(d, 23)?;
    let mut pos = 27;
    let top = parse_nodes(d, &mut pos, ver >= 7500, 0)?;
    let objects = top.iter().find(|x| x.name == "Objects").ok_or("FBX has no Objects section")?;
    let (mut geoms, mut models, mut mats): (HashMap<i64, &Node>, HashMap<i64, &Node>, HashMap<i64, &Node>) = (HashMap::new(), HashMap::new(), HashMap::new());
    for o in &objects.kids {
        let Some(id) = o.props.first().and_then(pid) else { continue };
        match o.name.as_str() { "Geometry" => { geoms.insert(id, o); } "Model" => { models.insert(id, o); } "Material" => { mats.insert(id, o); } _ => {} }
    }
    let (mut geom_model, mut model_mat): (HashMap<i64, i64>, HashMap<i64, i64>) = (HashMap::new(), HashMap::new());
    if let Some(c) = top.iter().find(|x| x.name == "Connections") {
        for k in c.kids.iter().filter(|k| k.name == "C" && matches!(k.props.first(), Some(Prop::S(t)) if t == "OO")) {
            let (Some(ch), Some(pa)) = (k.props.get(1).and_then(pid), k.props.get(2).and_then(pid)) else { continue };
            if geoms.contains_key(&ch) && models.contains_key(&pa) { geom_model.insert(ch, pa); }
            if mats.contains_key(&ch) && models.contains_key(&pa) { model_mat.insert(pa, ch); }
        }
    }
    let mut ids: Vec<&i64> = geoms.keys().collect();
    ids.sort();
    let mut out = vec![];
    for gid in ids {
        let g = geoms[gid];
        let arr = |name: &str| g.kids.iter().find(|k| k.name == name).and_then(|k| if let Some(Prop::A(a)) = k.props.first() { Some(a) } else { None });
        let (Some(v), Some(pi)) = (arr("Vertices"), arr("PolygonVertexIndex")) else { continue };
        let mut m = PolyMesh { verts: v.chunks_exact(3).map(|c| [c[0] as f32, c[1] as f32, c[2] as f32]).collect(), faces: vec![] };
        let mut cur = vec![];
        for &i in pi {
            let i = i as i64;
            let (idx, last) = if i < 0 { (!i, true) } else { (i, false) };
            if idx as usize >= m.verts.len() { return Err("FBX polygon index out of range".into()); }
            cur.push(idx as u32);
            if last { if cur.len() >= 3 { m.faces.push(std::mem::take(&mut cur)); } else { cur.clear(); } }
        }
        let model = geom_model.get(gid).and_then(|id| models.get(id));
        let mut t = Transform::default();
        let mut name = pname(g.props.get(1));
        if let Some(md) = model {
            if let Some(v) = p70(md, "Lcl Translation") { t.position = [v[0] as f32, v[1] as f32, v[2] as f32]; }
            if let Some(v) = p70(md, "Lcl Rotation") { t.rotation = [v[0] as f32, v[1] as f32, v[2] as f32]; }
            if let Some(v) = p70(md, "Lcl Scaling") { t.scale = [v[0] as f32, v[1] as f32, v[2] as f32]; }
            let mn = pname(md.props.get(1));
            if !mn.is_empty() { name = mn; }
        }
        let color = geom_model.get(gid).and_then(|mid| model_mat.get(mid)).and_then(|m| mats.get(m))
            .and_then(|m| p70(m, "DiffuseColor").or_else(|| p70(m, "Diffuse"))).map(|c| [c[0] as f32, c[1] as f32, c[2] as f32]);
        out.push(Imported { name: if name.is_empty() { "fbx_mesh".into() } else { name }, mesh: m, transform: t, color });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #[test] fn fbx_roundtrip() { super::super::check_roundtrip("fbx", 3, 1e-4); }
    #[test]
    fn keeps_quads_and_color() {
        let sc = super::super::sample_scene();
        let items = super::super::import(&super::super::export(&sc, "fbx").unwrap(), "fbx").unwrap();
        assert_eq!(items[0].mesh.faces.len(), 6); // cube stays 6 quads
        assert_eq!(items[0].name, "Box A");
        assert!((items[0].color.unwrap()[0] - 1.0).abs() < 1e-6);
        assert_eq!(items[0].transform.scale, [1.0, 2.0, 0.5]);
    }
}
