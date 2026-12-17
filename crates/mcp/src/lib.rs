//! MCP (Model Context Protocol) server for Aether3D: JSON-RPC 2.0 over stdio or HTTP (POST /mcp).
use aether3d_core::*;
use serde_json::{json, Value};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

pub type Shared = Arc<Mutex<Document>>;

#[derive(Clone)]
pub struct Server { pub doc: Shared, pub root: PathBuf, token: Arc<Mutex<Option<String>>>, /// public base URL (https://...) once a tunnel is up
    pub link: Arc<Mutex<Option<String>>> }

impl Server {
    pub fn new(doc: Shared, root: PathBuf) -> Self { Self { doc, root, token: Arc::new(Mutex::new(None)), link: Arc::new(Mutex::new(None)) } }
    pub fn token(&self) -> Option<String> { self.token.lock().ok().and_then(|t| t.clone()) }
    /// Changing the token immediately invalidates every previously shared link.
    pub fn set_token(&self, t: Option<String>) { if let Ok(mut g) = self.token.lock() { *g = t; } }
    /// Link to download a workspace file from the phone (needs the public tunnel + token).
    fn download_link(&self, name: &str) -> Option<String> {
        let base = self.link.lock().ok()?.clone()?;
        Some(format!("{}/files/{}/{}", base.trim_end_matches('/'), self.token()?, name))
    }
    fn lock(&self) -> MutexGuard<'_, Document> { self.doc.lock().unwrap_or_else(|e| e.into_inner()) }
    /// File tools are sandboxed to `root`: relative paths only, no `..`.
    fn safe_path(&self, rel: &str) -> Result<PathBuf, String> {
        let p = Path::new(rel);
        if rel.is_empty() || p.is_absolute() || p.components().any(|c| !matches!(c, Component::Normal(_))) {
            return Err("path must be relative to the workspace folder (no absolute paths or '..')".into());
        }
        Ok(self.root.join(p))
    }
    fn write(&self, rel: &str, data: &str) -> Result<PathBuf, String> { self.write_bytes(rel, data.as_bytes()) }
    fn write_bytes(&self, rel: &str, data: &[u8]) -> Result<PathBuf, String> {
        let p = self.safe_path(rel)?;
        if let Some(dir) = p.parent() { std::fs::create_dir_all(dir).map_err(|e| e.to_string())?; }
        std::fs::write(&p, data).map_err(|e| e.to_string())?;
        Ok(p)
    }
}

fn vec3(a: &Value, k: &str) -> Result<Option<V3>, String> {
    let Some(v) = a.get(k).filter(|v| !v.is_null()) else { return Ok(None) };
    let arr = v.as_array().filter(|x| x.len() == 3).ok_or(format!("'{k}' must be [x, y, z]"))?;
    let mut o = [0f32; 3];
    for i in 0..3 {
        let f = arr[i].as_f64().filter(|f| f.is_finite()).ok_or(format!("'{k}' must contain finite numbers"))?;
        o[i] = f as f32;
    }
    Ok(Some(o))
}

fn color(a: &Value) -> Result<Option<V3>, String> {
    match a.get("color") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            let h = s.trim_start_matches('#');
            if h.len() != 6 { return Err("color must be '#rrggbb' or [r,g,b] in 0..1".into()); }
            let ch = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).map(|x| x as f32 / 255.0).map_err(|_| "bad hex color".to_string());
            Ok(Some([ch(0)?, ch(2)?, ch(4)?]))
        }
        _ => Ok(vec3(a, "color")?.map(|c| c.map(|x| x.clamp(0.0, 1.0)))),
    }
}

fn id_arg(a: &Value) -> Result<u32, String> {
    a.get("id").and_then(Value::as_u64).map(|x| x as u32).ok_or_else(|| "'id' (integer) is required".to_string())
}

fn index_list(a: &Value, k: &str) -> Result<Vec<usize>, String> {
    let arr = a.get(k).and_then(Value::as_array).filter(|x| !x.is_empty()).ok_or(format!("'{k}' must be a non-empty array of integers"))?;
    arr.iter().map(|v| v.as_u64().map(|x| x as usize).ok_or(format!("'{k}' must contain integers"))).collect()
}

fn obj_json(o: &Object) -> Value {
    json!({"id": o.id, "name": o.name, "kind": o.kind, "position": o.transform.position,
           "rotation_deg": o.transform.rotation, "scale": o.transform.scale, "color": o.color,
           "modifiers": o.modifiers, "base_vertices": o.base().verts.len(), "base_faces": o.base().faces.len()})
}

struct Built { kind: Primitive, mesh: Option<PolyMesh>, name: Option<String>, t: Transform, color: V3, smooth: bool }

fn v3_list(a: &Value, k: &str) -> Result<Vec<V3>, String> {
    let arr = a.get(k).and_then(Value::as_array).ok_or(format!("'{k}' must be an array of [x,y,z]"))?;
    arr.iter().map(|v| { let w = vec3(&json!({"v": v}), "v")?.ok_or(format!("'{k}' entries must be [x,y,z]"))?; Ok(w) }).collect()
}
fn v2_list(a: &Value, k: &str) -> Result<Vec<[f32; 2]>, String> {
    let arr = a.get(k).and_then(Value::as_array).ok_or(format!("'{k}' must be an array of [a,b] pairs"))?;
    arr.iter().map(|v| match v.as_array().map(|x| x.iter().filter_map(Value::as_f64).collect::<Vec<_>>()) { Some(p) if p.len() == 2 => Ok([p[0] as f32, p[1] as f32]), _ => Err(format!("'{k}' entries must be [a,b]")) }).collect()
}
fn fnum(a: &Value, k: &str, d: f64) -> f32 { a.get(k).and_then(Value::as_f64).unwrap_or(d) as f32 }
fn unum(a: &Value, k: &str, d: u64) -> u32 { a.get(k).and_then(Value::as_u64).unwrap_or(d).min(u32::MAX as u64) as u32 }

/// One object description: a primitive, a procedural shape (lathe/prism/torus/grid) or raw mesh data.
fn build_spec(a: &Value) -> Result<Built, String> {
    let shape = a.get("shape").and_then(Value::as_str).ok_or("'shape' is required")?;
    let mut t = Transform::default();
    if let Some(p) = vec3(a, "position")? { t.position = p; }
    if let Some(r) = vec3(a, "rotation")? { t.rotation = r; }
    if let Some(sc) = vec3(a, "scale")? { t.scale = sc; }
    let color = color(a)?.unwrap_or([0.8, 0.8, 0.8]);
    let name = a.get("name").and_then(Value::as_str).map(String::from);
    let (kind, mesh, smooth_default) = match shape {
        "mesh" => {
            let faces = a.get("faces").and_then(Value::as_array).ok_or("'faces' must be an array of vertex-index lists")?
                .iter().map(|f| f.as_array().ok_or("each face must be an array of integers".to_string())
                    .and_then(|f| f.iter().map(|i| i.as_u64().map(|i| i as u32).ok_or("face indices must be non-negative integers".to_string())).collect::<Result<Vec<u32>, _>>()))
                .collect::<Result<Vec<_>, _>>()?;
            (Primitive::Custom, Some(generate::raw(v3_list(a, "vertices")?, faces)?), false)
        }
        "lathe" => (Primitive::Custom, Some(generate::lathe(&v2_list(a, "profile")?, unum(a, "segments", 24), a.get("caps").and_then(Value::as_bool).unwrap_or(true))?), false),
        "prism" => (Primitive::Custom, Some(generate::prism(&v2_list(a, "outline")?, fnum(a, "height", 1.0))?), false),
        "torus" => (Primitive::Custom, Some(generate::torus(fnum(a, "major_radius", 1.0), fnum(a, "minor_radius", 0.3), unum(a, "major_segments", 32), unum(a, "minor_segments", 16))?), true),
        "grid" => {
            let h: Option<Vec<f32>> = a.get("heights").and_then(Value::as_array).map(|l| l.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect());
            (Primitive::Custom, Some(generate::grid(fnum(a, "width", 10.0), fnum(a, "depth", 10.0), unum(a, "nx", 16), unum(a, "nz", 16), h.as_deref())?), false)
        }
        p => (Primitive::parse(p).ok_or(format!("unknown shape '{p}' (cube, plane, sphere, cylinder, cone, torus, lathe, prism, grid, mesh)"))?, None, p == "sphere"),
    };
    Ok(Built { kind, mesh, name, t, color, smooth: a.get("smooth").and_then(Value::as_bool).unwrap_or(smooth_default) })
}

fn add_built(s: &mut Scene, b: Built) -> u32 {
    let id = s.add(b.kind, b.name, b.t, b.color);
    if let Ok(o) = s.get_mut(id) { o.mesh = b.mesh; o.smooth = b.smooth; }
    id
}

fn tool(name: &str, desc: &str, props: Value, required: &[&str]) -> Value {
    json!({"name": name, "description": desc, "inputSchema": {"type": "object", "properties": props, "required": required}})
}

pub fn tools() -> Value {
    let v3 = |d: &str| json!({"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3, "description": d});
    let col = json!({"description": "'#rrggbb' or [r,g,b] in 0..1"});
    let id = json!({"type": "integer"});
    json!([
        tool("get_scene", "List all objects with transforms and colors.", json!({}), &[]),
        tool("select_object", "Select an object (highlighted in the viewport). Omit 'id' to clear the selection.", json!({"id": id}), &[]),
        tool("get_mesh", "Get an object's editable base mesh: vertices [[x,y,z]] and faces (lists of vertex indices, counter-clockwise), local space.", json!({"id": id}), &["id"]),
        tool("extrude_faces", "Extrude faces by face index along their average normal. Creates side walls; face indices of the extruded caps stay the same.",
             json!({"id": id, "faces": {"type": "array", "items": {"type": "integer"}}, "distance": {"type": "number", "description": "local units, default 0.5"}}), &["id", "faces"]),
        tool("move_vertices", "Move vertices (local space) by a delta.", json!({"id": id, "vertices": {"type": "array", "items": {"type": "integer"}}, "delta": v3("local-space offset")}), &["id", "vertices", "delta"]),
        tool("delete_faces", "Delete faces by index (unused vertices are removed and indices are re-packed).", json!({"id": id, "faces": {"type": "array", "items": {"type": "integer"}}}), &["id", "faces"]),
        tool("add_modifier", "Append a non-destructive modifier: mirror (axis 0/1/2), array (count<=50, offset), subdivide (Catmull-Clark, levels 1-4).",
             json!({"id": id, "type": {"type": "string", "enum": ["mirror", "array", "subdivide"]}, "axis": {"type": "integer"}, "count": {"type": "integer"},
                    "offset": v3("per-copy offset"), "levels": {"type": "integer"}}), &["id", "type"]),
        tool("remove_modifier", "Remove a modifier by its index in the stack.", json!({"id": id, "index": {"type": "integer"}}), &["id", "index"]),
        tool("apply_modifiers", "Bake the modifier stack into the object's mesh.", json!({"id": id}), &["id"]),
        tool("create_shape", "Create one object. shape: cube|plane|sphere|cylinder|cone|torus|lathe|prism|grid|mesh. \
             torus: major_radius, minor_radius, major_segments, minor_segments. lathe: profile [[radius,y],...] bottom to top, segments, caps. \
             prism: outline [[x,z],...] (any simple polygon) + height. grid: width, depth, nx, nz, heights[(nx+1)*(nz+1)]. \
             mesh: vertices [[x,y,z],...] + faces [[i,j,k,...],...] counter-clockwise seen from outside. Common: name, position, rotation, scale, color, smooth.",
             json!({"shape": {"type": "string"}, "name": {"type": "string"}, "position": v3("world units"), "rotation": v3("Euler XYZ degrees"), "scale": v3("per-axis"), "color": col,
                    "smooth": {"type": "boolean"}, "vertices": {"type": "array"}, "faces": {"type": "array"}, "profile": {"type": "array"}, "outline": {"type": "array"},
                    "height": {"type": "number"}, "segments": {"type": "integer"}, "caps": {"type": "boolean"}, "major_radius": {"type": "number"}, "minor_radius": {"type": "number"},
                    "major_segments": {"type": "integer"}, "minor_segments": {"type": "integer"}, "width": {"type": "number"}, "depth": {"type": "number"},
                    "nx": {"type": "integer"}, "nz": {"type": "integer"}, "heights": {"type": "array"}}), &["shape"]),
        tool("create_objects", "Create many objects in ONE undo step (max 500 per call). Each entry takes the same fields as create_shape. Prefer this for scenes with many parts.",
             json!({"objects": {"type": "array", "items": {"type": "object"}}}), &["objects"]),
        tool("list_files", "List files in the workspace folder (exports, imports, saves).", json!({}), &[]),
        tool("export_scene", "Export the scene to a workspace file. Format from the extension: .glb .gltf .fbx .obj .stl .usd .usda (.blend is not supported). Returns a download link when the public link is active.",
             json!({"path": {"type": "string", "description": "e.g. exports/scene.glb"}}), &["path"]),
        tool("import_scene", "Import a workspace file (.glb .gltf .fbx .obj .stl .usd/.usda) as editable objects. Upload files with PUT to the files link, or export from the app first.",
             json!({"path": {"type": "string"}, "replace": {"type": "boolean", "description": "clear the scene first"}}), &["path"]),
        tool("add_object", "Add a primitive mesh to the scene.", json!({
            "kind": {"type": "string", "enum": Primitive::NAMES}, "name": {"type": "string"},
            "position": v3("world units, +Y up"), "rotation": v3("Euler XYZ degrees"), "scale": v3("per-axis scale"), "color": col}), &["kind"]),
        tool("update_object", "Change name/transform/color of an object. Omitted fields stay unchanged.", json!({
            "id": id, "name": {"type": "string"}, "position": v3("world units"), "rotation": v3("Euler XYZ degrees"),
            "scale": v3("per-axis scale"), "color": col}), &["id"]),
        tool("duplicate_object", "Copy an object, optionally offset.", json!({"id": id, "offset": v3("position offset")}), &["id"]),
        tool("delete_object", "Delete an object by id.", json!({"id": id}), &["id"]),
        tool("clear_scene", "Remove all objects (undoable).", json!({}), &[]),
        tool("undo", "Undo the last change.", json!({}), &[]),
        tool("redo", "Redo the last undone change.", json!({}), &[]),
        tool("export_obj", "Export the scene as Wavefront OBJ. With 'path' it is written inside the workspace folder, otherwise the text is returned.",
             json!({"path": {"type": "string", "description": "relative file path, e.g. models/scene.obj"}}), &[]),
        tool("save_scene", "Save the scene as JSON inside the workspace folder.", json!({"path": {"type": "string"}}), &["path"]),
        tool("load_scene", "Load a scene JSON from the workspace folder (undoable).", json!({"path": {"type": "string"}}), &["path"]),
    ])
}

fn call_tool(srv: &Server, name: &str, a: &Value) -> Result<String, String> {
    match name {
        "get_scene" => {
            let d = srv.lock();
            Ok(json!({"objects": d.scene.objects.iter().map(obj_json).collect::<Vec<_>>(),
                      "selected": d.selected, "can_undo": d.can_undo(), "can_redo": d.can_redo()}).to_string())
        }
        "select_object" => {
            let id = a.get("id").and_then(Value::as_u64).map(|x| x as u32);
            srv.lock().select(id)?;
            Ok(match id { Some(i) => format!("selected object {i}"), None => "selection cleared".into() })
        }
        "get_mesh" => {
            let id = id_arg(a)?;
            let d = srv.lock();
            let o = d.scene.objects.iter().find(|o| o.id == id).ok_or(format!("no object with id {id}"))?;
            let m = o.base();
            Ok(json!({"id": id, "vertices": m.verts, "faces": m.faces, "modifiers": o.modifiers}).to_string())
        }
        "extrude_faces" => {
            let (id, faces) = (id_arg(a)?, index_list(a, "faces")?);
            let dist = a.get("distance").and_then(Value::as_f64).unwrap_or(0.5) as f32;
            let n = srv.lock().edit(|s| {
                let m = s.get_mut(id)?.ensure_mesh();
                let mut n = [0f32; 3];
                for &f in &faces {
                    if f >= m.faces.len() { return Err(format!("face {f} out of range (mesh has {})", m.faces.len())); }
                    let fnrm = m.face_normal(f);
                    for k in 0..3 { n[k] += fnrm[k]; }
                }
                let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-9);
                for v in m.extrude(&faces)? { for k in 0..3 { m.verts[v as usize][k] += n[k] / l * dist; } }
                Ok(m.faces.len())
            })?;
            Ok(format!("extruded {} face(s); mesh now has {n} faces", faces.len()))
        }
        "move_vertices" => {
            let (id, vs) = (id_arg(a)?, index_list(a, "vertices")?);
            let delta = vec3(a, "delta")?.ok_or("'delta' is required")?;
            srv.lock().edit(|s| {
                let m = s.get_mut(id)?.ensure_mesh();
                if let Some(v) = vs.iter().find(|&&v| v >= m.verts.len()) { return Err(format!("vertex {v} out of range")); }
                for &v in &vs { for k in 0..3 { m.verts[v][k] += delta[k]; } }
                Ok(())
            })?;
            Ok(format!("moved {} vertices", vs.len()))
        }
        "delete_faces" => {
            let (id, faces) = (id_arg(a)?, index_list(a, "faces")?);
            srv.lock().edit(|s| s.get_mut(id)?.ensure_mesh().delete_faces(&faces))?;
            Ok(format!("deleted {} face(s)", faces.len()))
        }
        "add_modifier" => {
            let id = id_arg(a)?;
            let num = |k: &str, d: u64| a.get(k).and_then(Value::as_u64).unwrap_or(d);
            let m = match a.get("type").and_then(Value::as_str) {
                Some("mirror") => { let ax = num("axis", 0); if ax > 2 { return Err("'axis' must be 0, 1 or 2".into()); } Modifier::Mirror { axis: ax as u8 } }
                Some("array") => Modifier::Array { count: num("count", 3).clamp(1, 50) as u32, offset: vec3(a, "offset")?.unwrap_or([1.5, 0.0, 0.0]) },
                Some("subdivide") => Modifier::Subdivide { levels: num("levels", 1).clamp(1, 4) as u8 },
                _ => return Err("'type' must be mirror, array or subdivide".into()),
            };
            srv.lock().edit(|s| { s.get_mut(id)?.modifiers.push(m); Ok(()) })?;
            Ok("modifier added".into())
        }
        "remove_modifier" => {
            let (id, i) = (id_arg(a)?, a.get("index").and_then(Value::as_u64).ok_or("'index' is required")? as usize);
            srv.lock().edit(|s| { let o = s.get_mut(id)?; if i >= o.modifiers.len() { return Err(format!("no modifier at index {i}")); } o.modifiers.remove(i); Ok(()) })?;
            Ok("modifier removed".into())
        }
        "apply_modifiers" => {
            let id = id_arg(a)?;
            srv.lock().edit(|s| { let o = s.get_mut(id)?; o.mesh = Some(o.evaluated()); o.modifiers.clear(); Ok(()) })?;
            Ok("modifiers applied".into())
        }
        "create_shape" => {
            let b = build_spec(a)?;
            let id = srv.lock().edit(|s| Ok(add_built(s, b)))?;
            Ok(format!("created object {id}"))
        }
        "create_objects" => {
            let specs = a.get("objects").and_then(Value::as_array).filter(|x| !x.is_empty()).ok_or("'objects' must be a non-empty array")?;
            if specs.len() > 500 { return Err("max 500 objects per call".into()); }
            let built = specs.iter().enumerate().map(|(i, sp)| build_spec(sp).map_err(|e| format!("objects[{i}]: {e}"))).collect::<Result<Vec<_>, _>>()?;
            let ids = srv.lock().edit(|s| Ok(built.into_iter().map(|b| add_built(s, b)).collect::<Vec<_>>()))?;
            Ok(json!({"created": ids.len(), "ids": ids}).to_string())
        }
        "list_files" => {
            let mut files = vec![];
            fn walk(dir: &Path, root: &Path, out: &mut Vec<Value>, depth: usize) {
                let Ok(rd) = std::fs::read_dir(dir) else { return };
                for e in rd.flatten() {
                    let p = e.path();
                    if p.is_dir() { if depth < 4 { walk(&p, root, out, depth + 1); } }
                    else if let Ok(rel) = p.strip_prefix(root) { out.push(json!({"path": rel.to_string_lossy(), "bytes": e.metadata().map(|m| m.len()).unwrap_or(0)})); }
                }
            }
            walk(&srv.root, &srv.root, &mut files, 0);
            Ok(json!({"files": files}).to_string())
        }
        "export_scene" => {
            let p = a.get("path").and_then(Value::as_str).ok_or("'path' is required")?;
            let bytes = formats::export(&srv.lock().scene, &formats::ext_of(p))?;
            srv.write_bytes(p, &bytes)?;
            Ok(match srv.download_link(p) { Some(l) => format!("exported {p} ({} bytes). Download: {l}", bytes.len()), None => format!("exported {p} ({} bytes) to the workspace folder", bytes.len()) })
        }
        "import_scene" => {
            let p = a.get("path").and_then(Value::as_str).ok_or("'path' is required")?;
            let path = srv.safe_path(p)?;
            if std::fs::metadata(&path).map_err(|e| e.to_string())?.len() > MAX_FILE as u64 { return Err("file too large (max 64 MB)".into()); }
            let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
            let items = formats::import(&bytes, &formats::ext_of(p))?;
            let replace = a.get("replace").and_then(Value::as_bool).unwrap_or(false);
            let ids = srv.lock().edit(|s| { if replace { s.objects.clear(); } Ok(s.add_imported(items)) })?;
            Ok(json!({"imported": ids.len(), "ids": ids}).to_string())
        }
        "add_object" => {
            let kind = a.get("kind").and_then(Value::as_str).and_then(Primitive::parse)
                .ok_or(format!("'kind' must be one of {:?}", Primitive::NAMES))?;
            let mut t = Transform::default();
            if let Some(p) = vec3(a, "position")? { t.position = p; }
            if let Some(r) = vec3(a, "rotation")? { t.rotation = r; }
            if let Some(s) = vec3(a, "scale")? { t.scale = s; }
            let c = color(a)?.unwrap_or([0.8, 0.8, 0.8]);
            let name = a.get("name").and_then(Value::as_str).map(String::from);
            let id = srv.lock().edit(|s| Ok(s.add(kind, name, t, c)))?;
            Ok(format!("added object {id}"))
        }
        "update_object" => {
            let id = id_arg(a)?;
            let (p, r, s, c) = (vec3(a, "position")?, vec3(a, "rotation")?, vec3(a, "scale")?, color(a)?);
            let name = a.get("name").and_then(Value::as_str).map(String::from);
            srv.lock().edit(|sc| {
                let o = sc.get_mut(id)?;
                if let Some(p) = p { o.transform.position = p; }
                if let Some(r) = r { o.transform.rotation = r; }
                if let Some(s) = s { o.transform.scale = s; }
                if let Some(c) = c { o.color = c; }
                if let Some(n) = name { o.name = n; }
                Ok(())
            })?;
            Ok(format!("updated object {id}"))
        }
        "duplicate_object" => {
            let (id, off) = (id_arg(a)?, vec3(a, "offset")?.unwrap_or([1.0, 0.0, 0.0]));
            let n = srv.lock().edit(|s| s.duplicate(id, off))?;
            Ok(format!("duplicated {id} as {n}"))
        }
        "delete_object" => { let id = id_arg(a)?; srv.lock().edit(|s| s.remove(id))?; Ok(format!("deleted object {id}")) }
        "clear_scene" => { srv.lock().edit(|s| { s.objects.clear(); Ok(()) })?; Ok("scene cleared".into()) }
        "undo" => Ok(if srv.lock().undo() { "undone" } else { "nothing to undo" }.into()),
        "redo" => Ok(if srv.lock().redo() { "redone" } else { "nothing to redo" }.into()),
        "export_obj" => {
            let obj = srv.lock().to_obj();
            match a.get("path").and_then(Value::as_str) {
                Some(p) => Ok(format!("wrote {}", srv.write(p, &obj)?.display())),
                None => Ok(obj),
            }
        }
        "save_scene" => {
            let p = a.get("path").and_then(Value::as_str).ok_or("'path' is required")?;
            let json = srv.lock().to_json();
            Ok(format!("saved {}", srv.write(p, &json)?.display()))
        }
        "load_scene" => {
            let p = srv.safe_path(a.get("path").and_then(Value::as_str).ok_or("'path' is required")?)?;
            let s = std::fs::read_to_string(&p).map_err(|e| e.to_string())?;
            srv.lock().load_json(&s)?;
            Ok(format!("loaded {}", p.display()))
        }
        _ => Err(format!("unknown tool '{name}'")),
    }
}

/// Handle one JSON-RPC message. Returns None for notifications.
pub fn handle(srv: &Server, msg: &Value) -> Option<Value> {
    let method = msg.get("method")?.as_str()?;
    let params = msg.get("params").cloned().unwrap_or(json!({}));
    let res: Result<Value, (i32, String)> = match method {
        "initialize" => Ok(json!({
            "protocolVersion": params.get("protocolVersion").and_then(Value::as_str).unwrap_or("2025-03-26"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "aether3d", "version": env!("CARGO_PKG_VERSION")}})),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools()})),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let (text, err) = match call_tool(srv, name, &args) { Ok(t) => (t, false), Err(e) => (e, true) };
            Ok(json!({"content": [{"type": "text", "text": text}], "isError": err}))
        }
        m if m.starts_with("notifications/") => return None,
        _ => Err((-32601, format!("method not found: {method}"))),
    };
    let id = msg.get("id")?.clone();
    Some(match res {
        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
        Err((code, message)) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
    })
}

pub fn serve_stdio(srv: &Server) {
    for line in io::stdin().lock().lines().map_while(Result::ok) {
        if let Ok(m) = serde_json::from_str::<Value>(&line) {
            if let Some(r) = handle(srv, &m) { println!("{r}"); }
        }
    }
}

static ACTIVE: AtomicUsize = AtomicUsize::new(0);
const MAX_CONN: usize = 16;
const MAX_FILE: usize = 64 * 1024 * 1024;

/// HTTP transport: MCP at `/mcp` (Bearer token) or `/mcp/<token>` (secret-in-URL for clients that only accept a URL),
/// file transfer at `/files/<token>/<path>` (GET download, PUT upload). Loopback by default;
/// any other address requires a token.
pub fn serve_http(srv: Server, addr: SocketAddr) -> io::Result<()> {
    if !addr.ip().is_loopback() && srv.token().is_none() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "refusing to listen on a non-loopback address without AETHER3D_TOKEN"));
    }
    serve_listener(srv, TcpListener::bind(addr)?)
}

pub fn serve_listener(srv: Server, l: TcpListener) -> io::Result<()> {
    for mut s in l.incoming().flatten() {
        if ACTIVE.fetch_add(1, Ordering::SeqCst) >= MAX_CONN {
            ACTIVE.fetch_sub(1, Ordering::SeqCst);
            let _ = respond(&mut s, 503, "application/json", "", b"{\"error\":\"busy\"}");
            continue;
        }
        let srv = srv.clone();
        std::thread::spawn(move || { let _ = conn(&srv, s); ACTIVE.fetch_sub(1, Ordering::SeqCst); });
    }
    Ok(())
}

fn respond(s: &mut TcpStream, code: u16, ctype: &str, extra: &str, body: &[u8]) -> io::Result<()> {
    let reason = match code { 200 => "OK", 201 => "Created", 202 => "Accepted", 400 => "Bad Request", 401 => "Unauthorized", 403 => "Forbidden", 404 => "Not Found", 405 => "Method Not Allowed", 413 => "Payload Too Large", 503 => "Service Unavailable", _ => "Error" };
    write!(s, "HTTP/1.1 {code} {reason}\r\nContent-Type: {ctype}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n", body.len())?;
    s.write_all(body)
}
fn reply(s: &mut TcpStream, code: u16, body: &str) -> io::Result<()> { respond(s, code, "application/json", "", body.as_bytes()) }

fn local_origin(o: &str) -> bool { ["http://localhost", "http://127.0.0.1", "http://[::1]"].iter().any(|p| o.starts_with(p)) }
fn ct_eq(a: &str, b: &str) -> bool { a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0 }

fn content_type(name: &str) -> &'static str {
    match formats::ext_of(name).as_str() { "glb" => "model/gltf-binary", "gltf" => "model/gltf+json", "stl" => "model/stl", "obj" | "usda" | "usd" => "text/plain", "json" => "application/json", _ => "application/octet-stream" }
}

fn file_route(srv: &Server, s: &mut TcpStream, r: &mut impl Read, method: &str, name: &str, len: usize) -> io::Result<()> {
    let Ok(path) = srv.safe_path(name) else { return reply(s, 400, "{\"error\":\"bad path\"}") };
    match method {
        "GET" => match std::fs::read(&path) {
            Ok(b) if b.len() <= MAX_FILE => {
                let fname: String = name.rsplit('/').next().unwrap_or("file").chars().filter(|c| c.is_ascii_alphanumeric() || "._-".contains(*c)).collect();
                respond(s, 200, content_type(name), &format!("Content-Disposition: attachment; filename=\"{fname}\"\r\n"), &b)
            }
            _ => reply(s, 404, "{\"error\":\"not found\"}"),
        },
        "PUT" | "POST" => {
            if len == 0 || len > MAX_FILE { return reply(s, 413, "{\"error\":\"file must be 1 byte to 64 MB\"}"); }
            let mut body = Vec::new();
            r.take(len as u64).read_to_end(&mut body)?;
            if body.len() != len { return reply(s, 400, "{\"error\":\"incomplete upload\"}"); }
            match srv.write_bytes(name, &body) { Ok(_) => reply(s, 201, &json!({"saved": name, "bytes": len}).to_string()), Err(e) => reply(s, 400, &json!({"error": e}).to_string()) }
        }
        _ => reply(s, 405, "{}"),
    }
}

fn conn(srv: &Server, mut s: TcpStream) -> io::Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(15)))?;
    let mut r = BufReader::new(s.try_clone()?);
    let mut line = String::new();
    r.read_line(&mut line)?;
    let mut it = line.split_whitespace();
    let (method, path) = (it.next().unwrap_or("").to_string(), it.next().unwrap_or("").to_string());
    let (mut len, mut origin_ok, mut auth, mut accept) = (0usize, true, None::<String>, None::<String>);
    loop {
        let mut h = String::new();
        if r.read_line(&mut h)? == 0 || h.trim().is_empty() { break; }
        if let Some((k, v)) = h.split_once(':') {
            let v = v.trim();
            match k.trim().to_lowercase().as_str() {
                "content-length" => len = v.parse().unwrap_or(0),
                "origin" => origin_ok = local_origin(v), // blocks DNS-rebinding from web pages
                "authorization" => auth = Some(v.to_string()),
                "accept" => accept = Some(v.to_ascii_lowercase()),
                _ => {}
            }
        }
    }
    if !origin_ok { return reply(&mut s, 403, "{\"error\":\"forbidden origin\"}"); }
    let route = path.split('?').next().unwrap_or("").to_string();
    let bearer = auth.as_deref().and_then(|a| a.strip_prefix("Bearer "));
    let server_token = srv.token();
    let token_ok = |presented: Option<&str>| server_token.as_deref().map_or(true, |t| presented.map_or(false, |p| ct_eq(p, t)));

    if let Some(rest) = route.strip_prefix("/files/") {
        let Some((tok, name)) = rest.split_once('/') else { return reply(&mut s, 404, "{}") };
        if server_token.is_none() || !token_ok(Some(tok)) { return reply(&mut s, 401, "{\"error\":\"unauthorized\"}"); }
        return file_route(srv, &mut s, &mut r, &method, name, len);
    }
    let authed = if route == "/mcp" { token_ok(bearer) } else if let Some(t) = route.strip_prefix("/mcp/") { token_ok(Some(t)) } else { return reply(&mut s, 404, "{}") };
    if !authed { return reply(&mut s, 401, "{\"error\":\"unauthorized\"}"); }
    if method == "GET" && accept.as_deref().is_some_and(|a| a.contains("text/html")) {
        let body = br#"<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Aether3D MCP</title><style>body{font:16px system-ui,sans-serif;max-width:680px;margin:12vh auto;padding:24px;background:#111827;color:#e5e7eb}main{border:1px solid #374151;border-radius:16px;padding:32px}h1{color:#93c5fd}.ok{color:#86efac}</style><main><h1>Aether3D MCP server</h1><p class="ok">The server is online and this private link is valid.</p><p>This address is an MCP connector, not a regular website. Opening it in a browser only checks the link; connect an MCP-compatible AI client to use the tools.</p></main></html>"#;
        return respond(
            &mut s,
            200,
            "text/html; charset=utf-8",
            "Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; frame-ancestors 'none'\r\nX-Content-Type-Options: nosniff\r\n",
            body,
        );
    }
    if method != "POST" { return reply(&mut s, 405, "{}"); }
    if len > 4_000_000 { return reply(&mut s, 413, "{\"error\":\"body too large\"}"); }
    let mut body = Vec::new();
    (&mut r).take(len as u64).read_to_end(&mut body)?;
    let out = match serde_json::from_slice::<Value>(&body) {
        Err(_) => return reply(&mut s, 400, "{\"error\":\"invalid json\"}"),
        Ok(Value::Array(a)) => { let v: Vec<Value> = a.iter().filter_map(|m| handle(srv, m)).collect(); (!v.is_empty()).then(|| Value::Array(v)) }
        Ok(m) => handle(srv, &m),
    };
    match out { Some(v) => reply(&mut s, 200, &v.to_string()), None => reply(&mut s, 202, "") }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn srv() -> Server { Server::new(Arc::new(Mutex::new(Document::new())), std::env::temp_dir().join("aether3d_test")) }
    fn call(s: &Server, name: &str, args: Value) -> Value {
        handle(s, &json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}})).unwrap()["result"].clone()
    }
    #[test]
    fn tools_flow() {
        let s = srv();
        assert!(handle(&s, &json!({"jsonrpc":"2.0","method":"notifications/initialized"})).is_none());
        assert_eq!(call(&s, "add_object", json!({"kind":"sphere","position":[0,1,0],"color":"#ff0000"}))["isError"], false);
        assert_eq!(call(&s, "update_object", json!({"id":99}))["isError"], true);
        assert_eq!(call(&s, "add_object", json!({"kind":"torus"}))["isError"], true);
        assert_eq!(s.lock().scene.objects.len(), 1);
        assert_eq!(call(&s, "export_obj", json!({"path":"../evil.obj"}))["isError"], true); // sandbox
        assert_eq!(call(&s, "undo", json!({}))["isError"], false);
        assert!(s.lock().scene.objects.is_empty());
    }

    #[test]
    fn mesh_tools() {
        let s = srv();
        call(&s, "add_object", json!({"kind":"cube"}));
        let r = call(&s, "extrude_faces", json!({"id":1,"faces":[2],"distance":1.0}));
        assert_eq!(r["isError"], false, "{r}");
        assert_eq!(s.lock().scene.objects[0].base().faces.len(), 10);
        assert_eq!(call(&s, "extrude_faces", json!({"id":1,"faces":[99]}))["isError"], true);
        assert_eq!(s.lock().scene.objects[0].base().faces.len(), 10); // rolled back
        assert_eq!(call(&s, "add_modifier", json!({"id":1,"type":"subdivide","levels":1}))["isError"], false);
        assert_eq!(call(&s, "add_modifier", json!({"id":1,"type":"mirror","axis":7}))["isError"], true);
        assert_eq!(call(&s, "apply_modifiers", json!({"id":1}))["isError"], false);
        assert_eq!(s.lock().scene.objects[0].base().faces.len(), 40);
        assert_eq!(call(&s, "move_vertices", json!({"id":1,"vertices":[0],"delta":[0,1,0]}))["isError"], false);
        assert_eq!(call(&s, "get_mesh", json!({"id":1}))["isError"], false);
    }

    fn http(addr: SocketAddr, req: &[u8]) -> (u16, Vec<u8>) {
        let mut c = TcpStream::connect(addr).unwrap();
        c.write_all(req).unwrap();
        let mut out = Vec::new();
        c.read_to_end(&mut out).unwrap();
        let split = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let code = String::from_utf8_lossy(&out[..split]).split_whitespace().nth(1).unwrap().parse().unwrap();
        (code, out[split + 4..].to_vec())
    }

    #[test]
    fn http_auth_files_and_formats() {
        let dir = std::env::temp_dir().join(format!("aether3d_http_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = Server::new(Arc::new(Mutex::new(Document::new())), dir);
        s.set_token(Some("sekret123".into()));
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let s2 = s.clone();
        std::thread::spawn(move || { let _ = serve_listener(s2, l); });
        let rpc = br#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
        let post = |path: &str, auth: &str| format!("POST {path} HTTP/1.1\r\nContent-Length: {}\r\n{auth}\r\n", rpc.len()).into_bytes().into_iter().chain(rpc.iter().copied()).collect::<Vec<u8>>();
        assert_eq!(http(addr, &post("/mcp", "")).0, 401);
        assert_eq!(http(addr, &post("/mcp/wrong", "")).0, 401);
        assert_eq!(http(addr, &post("/mcp/sekret123", "")).0, 200);
        assert_eq!(http(addr, &post("/mcp", "Authorization: Bearer sekret123\r\n")).0, 200);
        // upload, download, traversal
        let put = |name: &str, body: &[u8]| [format!("PUT /files/sekret123/{name} HTTP/1.1\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes(), body].concat();
        assert_eq!(http(addr, &put("in/a.bin", b"\x00\x01binary\xff")).0, 201);
        let (c, body) = http(addr, b"GET /files/sekret123/in/a.bin HTTP/1.1\r\n\r\n");
        assert_eq!((c, body), (200, b"\x00\x01binary\xff".to_vec()));
        assert_eq!(http(addr, &put("../evil.bin", b"x")).0, 400);
        assert_eq!(http(addr, b"GET /files/nope/in/a.bin HTTP/1.1\r\n\r\n").0, 401);
        // AI flow: build shapes, export, upload-free re-import
        let r = call(&s, "create_objects", json!({"objects": [
            {"shape": "torus", "name": "ring", "position": [0, 1, 0]},
            {"shape": "lathe", "profile": [[0, 0], [0.5, 0], [0.4, 1], [0, 1.2]], "segments": 12},
            {"shape": "prism", "outline": [[0, 0], [2, 0], [2, 1], [1, 1], [1, 2], [0, 2]], "height": 0.5},
            {"shape": "mesh", "vertices": [[0, 0, 0], [1, 0, 0], [0, 1, 0]], "faces": [[0, 1, 2]]},
            {"shape": "cube"}]}));
        assert_eq!(r["isError"], false, "{r}");
        assert_eq!(call(&s, "create_objects", json!({"objects": [{"shape": "cube"}, {"shape": "nope"}]}))["isError"], true);
        assert_eq!(s.lock().scene.objects.len(), 5); // failed batch added nothing
        for ext in ["glb", "fbx", "usda", "obj", "stl", "gltf"] {
            assert_eq!(call(&s, "export_scene", json!({"path": format!("out/scene.{ext}")}))["isError"], false, "{ext}");
        }
        assert_eq!(call(&s, "export_scene", json!({"path": "scene.blend"}))["isError"], true);
        let imp = call(&s, "import_scene", json!({"path": "out/scene.glb", "replace": true}));
        assert_eq!(imp["isError"], false, "{imp}");
        assert_eq!(s.lock().scene.objects.len(), 5);
        assert_eq!(call(&s, "import_scene", json!({"path": "../x.glb"}))["isError"], true);
        s.lock().limits.max_tris = 100;
        assert_eq!(call(&s, "create_shape", json!({"shape": "torus"}))["isError"], true); // device budget
    }

    #[test]
    fn browser_opening_mcp_link_shows_a_friendly_status_page() {
        let mut s = srv();
        s.set_token(Some("browser-secret".into()));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = s.clone();
        std::thread::spawn(move || { let _ = serve_listener(server, listener); });

        let (code, body) = http(addr, b"GET /mcp/browser-secret HTTP/1.1\r\nAccept: text/html\r\n\r\n");
        assert_eq!(code, 200);
        assert!(String::from_utf8_lossy(&body).contains("server is online"));
        assert!(String::from_utf8_lossy(&body).contains("not a regular website"));
        assert_eq!(http(addr, b"GET /mcp/wrong HTTP/1.1\r\nAccept: text/html\r\n\r\n").0, 401);
    }
}
