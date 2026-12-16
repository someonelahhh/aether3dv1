//! glTF 2.0: export .glb / .gltf (embedded buffer); import .glb / .gltf (embedded or GLB buffers).
use super::{b64_decode, b64_encode, mat_mul, quat_from_cols, quat_to_cols, ExportObj, Imported, Mat4, IDENTITY};
use crate::{PolyMesh, Transform, V3};
use serde_json::{json, Value};

fn pad4(v: &mut Vec<u8>, byte: u8) { while v.len() % 4 != 0 { v.push(byte); } }

pub fn export(objs: &[ExportObj], glb: bool) -> Vec<u8> {
    let (mut bin, mut views, mut accs, mut meshes, mut mats, mut nodes) = (Vec::<u8>::new(), vec![], vec![], vec![], vec![], vec![]);
    for o in objs {
        let m = o.mesh.triangulate(o.smooth);
        if m.indices.is_empty() { continue; }
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for p in &m.positions { for k in 0..3 { lo[k] = lo[k].min(p[k]); hi[k] = hi[k].max(p[k]); } }
        let mut add = |data: Vec<u8>, target: u32, ctype: u32, ty: &str, count: usize, minmax: Option<(V3, V3)>| -> usize {
            pad4(&mut bin, 0);
            let off = bin.len();
            let len = data.len();
            bin.extend(data);
            views.push(json!({"buffer": 0, "byteOffset": off, "byteLength": len, "target": target}));
            let mut a = json!({"bufferView": views.len() - 1, "componentType": ctype, "count": count, "type": ty});
            if let Some((l, h)) = minmax { a["min"] = json!(l); a["max"] = json!(h); }
            accs.push(a);
            accs.len() - 1
        };
        let pos: Vec<u8> = m.positions.iter().flatten().flat_map(|f| f.to_le_bytes()).collect();
        let nor: Vec<u8> = m.normals.iter().flatten().flat_map(|f| f.to_le_bytes()).collect();
        let idx: Vec<u8> = m.indices.iter().flat_map(|i| i.to_le_bytes()).collect();
        let a_pos = add(pos, 34962, 5126, "VEC3", m.positions.len(), Some((lo, hi)));
        let a_nor = add(nor, 34962, 5126, "VEC3", m.normals.len(), None);
        let a_idx = add(idx, 34963, 5125, "SCALAR", m.indices.len(), None);
        mats.push(json!({"name": o.name, "pbrMetallicRoughness": {"baseColorFactor": [o.color[0], o.color[1], o.color[2], 1.0], "metallicFactor": 0.0, "roughnessFactor": 0.8}}));
        meshes.push(json!({"name": o.name, "primitives": [{"attributes": {"POSITION": a_pos, "NORMAL": a_nor}, "indices": a_idx, "material": mats.len() - 1, "mode": 4}]}));
        nodes.push(json!({"name": o.name, "mesh": meshes.len() - 1, "translation": o.transform.position,
                          "rotation": quat_from_cols(o.transform.rotation_cols()), "scale": o.transform.scale}));
    }
    pad4(&mut bin, 0);
    let mut buffer = json!({"byteLength": bin.len()});
    if !glb { buffer["uri"] = json!(format!("data:application/octet-stream;base64,{}", b64_encode(&bin))); }
    let doc = json!({"asset": {"version": "2.0", "generator": "Aether3D"}, "scene": 0,
        "scenes": [{"nodes": (0..nodes.len()).collect::<Vec<_>>()}], "nodes": nodes, "meshes": meshes, "materials": mats,
        "accessors": accs, "bufferViews": views, "buffers": [buffer]});
    let mut js = doc.to_string().into_bytes();
    if !glb { return js; }
    pad4(&mut js, b' ');
    let total = 12 + 8 + js.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend(b"glTF"); out.extend(2u32.to_le_bytes()); out.extend((total as u32).to_le_bytes());
    out.extend((js.len() as u32).to_le_bytes()); out.extend(b"JSON"); out.extend(js);
    out.extend((bin.len() as u32).to_le_bytes()); out.extend(b"BIN\0"); out.extend(bin);
    out
}

fn num(v: &Value, k: &str) -> usize { v.get(k).and_then(Value::as_u64).unwrap_or(0) as usize }

fn read_accessor(doc: &Value, bufs: &[Vec<u8>], idx: usize) -> Result<(Vec<f64>, usize), String> {
    let acc = doc["accessors"].get(idx).ok_or("bad accessor index")?;
    let comps = match acc["type"].as_str().unwrap_or("") { "SCALAR" => 1, "VEC2" => 2, "VEC3" => 3, "VEC4" => 4, "MAT2" => 4, "MAT3" => 9, "MAT4" => 16, t => return Err(format!("bad accessor type {t}")) };
    let ctype = num(acc, "componentType");
    let csize = match ctype { 5120 | 5121 => 1, 5122 | 5123 => 2, 5125 | 5126 => 4, _ => return Err("bad componentType".into()) };
    let count = num(acc, "count");
    if acc.get("sparse").is_some() { return Err("sparse accessors are not supported".into()); }
    let Some(bvi) = acc.get("bufferView").and_then(Value::as_u64) else { return Ok((vec![0.0; count * comps], comps)); };
    let bv = doc["bufferViews"].get(bvi as usize).ok_or("bad bufferView")?;
    let buf = bufs.get(num(bv, "buffer")).ok_or("bad buffer index")?;
    let stride = match num(bv, "byteStride") { 0 => comps * csize, s => s };
    let base = num(bv, "byteOffset") + num(acc, "byteOffset");
    let mut out = Vec::with_capacity(count * comps);
    for i in 0..count {
        for c in 0..comps {
            let o = base + i * stride + c * csize;
            let b = buf.get(o..o + csize).ok_or("accessor out of range")?;
            out.push(match ctype {
                5120 => b[0] as i8 as f64, 5121 => b[0] as f64,
                5122 => i16::from_le_bytes([b[0], b[1]]) as f64, 5123 => u16::from_le_bytes([b[0], b[1]]) as f64,
                5125 => u32::from_le_bytes(b.try_into().unwrap()) as f64, _ => f32::from_le_bytes(b.try_into().unwrap()) as f64,
            });
        }
    }
    Ok((out, comps))
}

fn node_matrix(n: &Value) -> Mat4 {
    let f = |k: &str, d: &[f32]| -> Vec<f32> {
        n.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_f64().map(|x| x as f32)).collect()).filter(|v: &Vec<f32>| v.len() == d.len()).unwrap_or(d.to_vec())
    };
    let m = f("matrix", &[0.0; 16]);
    if n.get("matrix").is_some() && m.len() == 16 { let mut o = [[0.0; 4]; 4]; for c in 0..4 { for r in 0..4 { o[c][r] = m[c * 4 + r]; } } return o; }
    let (t, q, s) = (f("translation", &[0.0; 3]), f("rotation", &[0.0, 0.0, 0.0, 1.0]), f("scale", &[1.0; 3]));
    let cols = quat_to_cols([q[0], q[1], q[2], q[3]]);
    let col = |i: usize| [cols[i][0] * s[i], cols[i][1] * s[i], cols[i][2] * s[i], 0.0];
    [col(0), col(1), col(2), [t[0], t[1], t[2], 1.0]]
}

pub fn import(bytes: &[u8]) -> Result<Vec<Imported>, String> {
    let (json_bytes, mut glb_bin): (&[u8], Option<Vec<u8>>) = if bytes.starts_with(b"glTF") {
        let (mut pos, mut js, mut bin) = (12usize, None, None);
        while pos + 8 <= bytes.len() {
            let len = u32::from_le_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
            let ty = &bytes[pos + 4..pos + 8];
            let data = bytes.get(pos + 8..pos + 8 + len).ok_or("GLB chunk out of range")?;
            if ty == b"JSON" { js = Some(data); } else if ty == b"BIN\0" && bin.is_none() { bin = Some(data.to_vec()); }
            pos += 8 + len;
        }
        (js.ok_or("GLB has no JSON chunk")?, bin)
    } else { (bytes, None) };
    let doc: Value = serde_json::from_slice(json_bytes).map_err(|e| format!("invalid glTF JSON: {e}"))?;
    let mut bufs = vec![];
    for b in doc["buffers"].as_array().unwrap_or(&vec![]) {
        match b.get("uri").and_then(Value::as_str) {
            Some(u) if u.starts_with("data:") => bufs.push(b64_decode(u.split_once(',').ok_or("bad data URI")?.1)?),
            Some(_) => return Err("this .gltf references external buffer files; use a .glb or an embedded .gltf".into()),
            None => bufs.push(glb_bin.take().ok_or("buffer without data")?),
        }
    }
    let empty = vec![];
    let nodes = doc["nodes"].as_array().unwrap_or(&empty);
    let roots: Vec<usize> = match doc["scenes"].get(doc.get("scene").and_then(Value::as_u64).unwrap_or(0) as usize).and_then(|s| s["nodes"].as_array()) {
        Some(r) => r.iter().filter_map(|x| x.as_u64().map(|x| x as usize)).collect(),
        None => { let kids: Vec<usize> = nodes.iter().flat_map(|n| n["children"].as_array().cloned().unwrap_or_default()).filter_map(|x| x.as_u64().map(|x| x as usize)).collect(); (0..nodes.len()).filter(|i| !kids.contains(i)).collect() }
    };
    let mut out = vec![];
    let mut stack: Vec<(usize, Mat4, usize)> = roots.iter().map(|&r| (r, IDENTITY, 0)).collect();
    while let Some((ni, parent, depth)) = stack.pop() {
        let (Some(n), true) = (nodes.get(ni), depth < 64) else { continue };
        let world = mat_mul(&parent, &node_matrix(n));
        if let Some(mi) = n.get("mesh").and_then(Value::as_u64) {
            let mesh = &doc["meshes"][mi as usize];
            for (pi, prim) in mesh["primitives"].as_array().unwrap_or(&empty).iter().enumerate() {
                let mode = prim.get("mode").and_then(Value::as_u64).unwrap_or(4);
                let Some(pa) = prim["attributes"]["POSITION"].as_u64() else { continue };
                let (pos, _) = read_accessor(&doc, &bufs, pa as usize)?;
                let verts: Vec<V3> = pos.chunks_exact(3).map(|c| [c[0] as f32, c[1] as f32, c[2] as f32]).collect();
                let idx: Vec<u32> = match prim.get("indices").and_then(Value::as_u64) {
                    Some(a) => read_accessor(&doc, &bufs, a as usize)?.0.into_iter().map(|x| x as u32).collect(),
                    None => (0..verts.len() as u32).collect(),
                };
                let tris: Vec<[u32; 3]> = match mode {
                    4 => idx.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
                    5 => (0..idx.len().saturating_sub(2)).map(|i| if i % 2 == 0 { [idx[i], idx[i + 1], idx[i + 2]] } else { [idx[i + 1], idx[i], idx[i + 2]] }).collect(),
                    6 => (1..idx.len().saturating_sub(1)).map(|i| [idx[0], idx[i], idx[i + 1]]).collect(),
                    _ => continue,
                };
                if tris.iter().flatten().any(|&i| i as usize >= verts.len()) { return Err("mesh index out of range".into()); }
                let mut m = PolyMesh { verts, faces: tris.into_iter().map(|t| t.to_vec()).collect() };
                m.weld(1e-5);
                let color = prim.get("material").and_then(Value::as_u64)
                    .and_then(|mi| doc["materials"][mi as usize]["pbrMetallicRoughness"]["baseColorFactor"].as_array().cloned())
                    .filter(|c| c.len() >= 3).map(|c| [0, 1, 2].map(|i| c[i].as_f64().unwrap_or(0.8) as f32));
                let base = n["name"].as_str().or(mesh["name"].as_str()).unwrap_or("mesh");
                let name = if mesh["primitives"].as_array().map_or(0, |p| p.len()) > 1 { format!("{base}_{pi}") } else { base.to_string() };
                out.push(Imported { name, mesh: m, transform: Transform::from_matrix(world), color });
            }
        }
        for c in n["children"].as_array().unwrap_or(&empty) { if let Some(c) = c.as_u64() { stack.push((c as usize, world, depth + 1)); } }
    }
    out.reverse();
    Ok(out)
}

#[cfg(test)]
mod tests {
    #[test] fn glb_roundtrip() { super::super::check_roundtrip("glb", 3, 1e-4); }
    #[test] fn gltf_embedded_roundtrip() { super::super::check_roundtrip("gltf", 3, 1e-4); }
    #[test]
    fn imports_node_hierarchy() {
        // parent translated by +10 on x, child (a triangle) translated +1 on y
        let bin = [0f32, 0., 0., 1., 0., 0., 0., 1., 0.].iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>();
        let j = format!(r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],
          "nodes":[{{"translation":[10,0,0],"children":[1]}},{{"translation":[0,1,0],"mesh":0,"name":"tri"}}],
          "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}],
          "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}}],
          "bufferViews":[{{"buffer":0,"byteLength":36}}],
          "buffers":[{{"byteLength":36,"uri":"data:application/octet-stream;base64,{}"}}]}}"#, super::super::b64_encode(&bin));
        let items = super::import(j.as_bytes()).unwrap();
        assert_eq!((items.len(), items[0].name.as_str()), (1, "tri"));
        assert_eq!(items[0].transform.position, [10.0, 1.0, 0.0]);
        assert_eq!(items[0].mesh.faces.len(), 1);
    }
}
