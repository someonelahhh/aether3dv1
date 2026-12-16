//! USD: export ASCII .usda (valid for .usd too); import ASCII USD (nested Xforms, Mesh prims).
//! Binary USD (usdc) and USDZ are not supported.
use super::{mat_mul, ExportObj, Imported, Mat4, IDENTITY};
use crate::{PolyMesh, Transform, V3};
use std::collections::{HashMap, HashSet};

fn ident(name: &str, used: &mut HashSet<String>) -> String {
    let mut s: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect();
    if s.is_empty() || s.chars().next().unwrap().is_ascii_digit() { s.insert(0, '_'); }
    let base = s.clone();
    let mut i = 1;
    while !used.insert(s.clone()) { s = format!("{base}_{i}"); i += 1; }
    s
}

fn tuples(v: impl Iterator<Item = V3>) -> String { v.map(|p| format!("({}, {}, {})", p[0], p[1], p[2])).collect::<Vec<_>>().join(", ") }

pub fn export(objs: &[ExportObj]) -> Vec<u8> {
    let mut s = String::from("#usda 1.0\n(\n    defaultPrim = \"World\"\n    metersPerUnit = 1\n    upAxis = \"Y\"\n    doc = \"Aether3D export\"\n)\n\ndef Xform \"World\"\n{\n");
    let mut used = HashSet::new();
    for o in objs {
        let m = o.transform.to_matrix(); // our columns == USD rows
        let rows = (0..4).map(|r| format!("({}, {}, {}, {})", m[r][0], m[r][1], m[r][2], m[r][3])).collect::<Vec<_>>().join(", ");
        let counts = o.mesh.faces.iter().map(|f| f.len().to_string()).collect::<Vec<_>>().join(", ");
        let idx = o.mesh.faces.iter().flatten().map(|i| i.to_string()).collect::<Vec<_>>().join(", ");
        s += &format!("    def Mesh \"{}\"\n    {{\n", ident(&o.name, &mut used));
        s += &format!("        matrix4d xformOp:transform = ({rows})\n        uniform token[] xformOpOrder = [\"xformOp:transform\"]\n");
        s += &format!("        int[] faceVertexCounts = [{counts}]\n        int[] faceVertexIndices = [{idx}]\n");
        s += &format!("        point3f[] points = [{}]\n", tuples(o.mesh.verts.iter().copied()));
        s += &format!("        normal3f[] normals = [{}] (\n            interpolation = \"faceVarying\"\n        )\n", tuples(o.mesh.corner_normals(o.smooth).into_iter()));
        s += &format!("        color3f[] primvars:displayColor = [({}, {}, {})] (\n            interpolation = \"constant\"\n        )\n", o.color[0], o.color[1], o.color[2]);
        s += "        uniform token subdivisionScheme = \"none\"\n    }\n";
    }
    s += "}\n";
    s.into_bytes()
}

// ---------- reader ----------
#[derive(Clone, Debug, PartialEq)]
enum Tok { Id(String), Str(String), Num(f64), P(char) }
#[derive(Clone, Debug)]
enum Val { N(f64), S(String), L(Vec<Val>) }
#[derive(Default)]
struct Prim { ty: String, name: String, attrs: HashMap<String, Val>, kids: Vec<Prim> }

fn tokenize(src: &str) -> Vec<Tok> {
    let c: Vec<char> = src.chars().collect();
    let (mut i, mut out) = (0, vec![]);
    while i < c.len() {
        let ch = c[i];
        if ch.is_whitespace() { i += 1; }
        else if ch == '#' { while i < c.len() && c[i] != '\n' { i += 1; } }
        else if ch == '"' || ch == '\'' {
            let triple = i + 2 < c.len() && c[i + 1] == ch && c[i + 2] == ch;
            i += if triple { 3 } else { 1 };
            let mut s = String::new();
            while i < c.len() {
                if triple && i + 2 < c.len() && c[i] == ch && c[i + 1] == ch && c[i + 2] == ch { i += 3; break; }
                if !triple && c[i] == ch { i += 1; break; }
                if c[i] == '\\' && i + 1 < c.len() { i += 1; }
                s.push(c[i]); i += 1;
            }
            out.push(Tok::Str(s));
        }
        else if ch == '@' { i += 1; let mut s = String::new(); while i < c.len() && c[i] != '@' { s.push(c[i]); i += 1; } i += 1; out.push(Tok::Str(s)); }
        else if ch == '<' { i += 1; let mut s = String::new(); while i < c.len() && c[i] != '>' { s.push(c[i]); i += 1; } i += 1; out.push(Tok::Str(s)); }
        else if "{}()[]=,;".contains(ch) { out.push(Tok::P(ch)); i += 1; }
        else if ch.is_ascii_digit() || ((ch == '-' || ch == '+' || ch == '.') && c.get(i + 1).map_or(false, |n| n.is_ascii_digit() || *n == '.')) {
            let st = i; i += 1;
            while i < c.len() && (c[i].is_ascii_digit() || ".eE+-".contains(c[i])) { i += 1; }
            out.push(Tok::Num(c[st..i].iter().collect::<String>().parse().unwrap_or(0.0)));
        }
        else if ch.is_alphabetic() || ch == '_' || ch == '-' || ch == '+' {
            let st = i;
            while i < c.len() && (c[i].is_alphanumeric() || "_:.-+".contains(c[i])) { i += 1; }
            if i == st { i += 1; } else { out.push(Tok::Id(c[st..i].iter().collect())); }
        }
        else { i += 1; }
    }
    out
}

fn skip_balanced(t: &[Tok], i: &mut usize) {
    let (open, close) = match t.get(*i) { Some(Tok::P('(')) => ('(', ')'), Some(Tok::P('{')) => ('{', '}'), Some(Tok::P('[')) => ('[', ']'), _ => { *i += 1; return; } };
    let mut depth = 0;
    while let Some(x) = t.get(*i) {
        *i += 1;
        if *x == Tok::P(open) { depth += 1; } else if *x == Tok::P(close) { depth -= 1; if depth == 0 { return; } }
    }
}

fn parse_val(t: &[Tok], i: &mut usize) -> Val {
    match t.get(*i) {
        Some(Tok::Num(n)) => { *i += 1; Val::N(*n) }
        Some(Tok::Str(s)) | Some(Tok::Id(s)) => { *i += 1; Val::S(s.clone()) }
        Some(Tok::P(o)) if *o == '[' || *o == '(' => {
            let close = if *o == '[' { ']' } else { ')' };
            *i += 1;
            let mut v = vec![];
            loop {
                match t.get(*i) {
                    None => break,
                    Some(Tok::P(c)) if *c == close => { *i += 1; break; }
                    Some(Tok::P(',')) => *i += 1,
                    _ => v.push(parse_val(t, i)),
                }
            }
            Val::L(v)
        }
        Some(Tok::P('{')) => { skip_balanced(t, i); Val::L(vec![]) }
        _ => { *i += 1; Val::L(vec![]) }
    }
}

fn is_spec(t: &Tok) -> bool { matches!(t, Tok::Id(k) if k == "def" || k == "over" || k == "class") }

fn parse_prim(t: &[Tok], i: &mut usize, depth: usize) -> Prim {
    *i += 1; // def / over / class
    let mut p = Prim::default();
    if let Some(Tok::Id(x)) = t.get(*i) { p.ty = x.clone(); *i += 1; }
    if let Some(Tok::Str(x)) = t.get(*i) { p.name = x.clone(); *i += 1; }
    if t.get(*i) == Some(&Tok::P('(')) { skip_balanced(t, i); }
    if t.get(*i) != Some(&Tok::P('{')) { return p; }
    *i += 1;
    while let Some(tok) = t.get(*i) {
        if *tok == Tok::P('}') { *i += 1; break; }
        if is_spec(tok) { if depth < 64 { let k = parse_prim(t, i, depth + 1); p.kids.push(k); } else { skip_balanced(t, i); } continue; }
        let mut last: Option<String> = None;
        loop {
            match t.get(*i) {
                Some(Tok::Id(s)) => { last = Some(s.clone()); *i += 1; }
                Some(Tok::P('[')) | Some(Tok::P(']')) => *i += 1,
                Some(Tok::P('=')) => {
                    *i += 1;
                    let v = parse_val(t, i);
                    if t.get(*i) == Some(&Tok::P('(')) { skip_balanced(t, i); }
                    if let Some(n) = last { p.attrs.insert(n, v); }
                    break;
                }
                Some(Tok::P('(')) | Some(Tok::P('{')) => { skip_balanced(t, i); break; }
                Some(Tok::P('}')) | None => break,
                _ => *i += 1,
            }
        }
    }
    p
}

fn flat(v: &Val, out: &mut Vec<f64>) { match v { Val::N(n) => out.push(*n), Val::L(l) => l.iter().for_each(|x| flat(x, out)), Val::S(_) => {} } }
fn nums(v: Option<&Val>) -> Vec<f64> { let mut o = vec![]; if let Some(v) = v { flat(v, &mut o); } o }

fn local_matrix(p: &Prim) -> Mat4 {
    let order: Vec<String> = match p.attrs.get("xformOpOrder") {
        Some(Val::L(l)) => l.iter().filter_map(|x| if let Val::S(s) = x { Some(s.clone()) } else { None }).collect(),
        _ => ["xformOp:translate", "xformOp:rotateXYZ", "xformOp:scale"].iter().map(|s| s.to_string()).collect(),
    };
    let mut m = IDENTITY;
    for op in order {
        let v = nums(p.attrs.get(&op));
        let f = |i: usize| v.get(i).copied().unwrap_or(0.0) as f32;
        let o: Mat4 = if op.starts_with("xformOp:transform") && v.len() == 16 { [0, 1, 2, 3].map(|r| [f(r * 4), f(r * 4 + 1), f(r * 4 + 2), f(r * 4 + 3)]) }
        else if op.starts_with("xformOp:translate") && v.len() >= 3 { Transform { position: [f(0), f(1), f(2)], ..Default::default() }.to_matrix() }
        else if op.starts_with("xformOp:scale") && v.len() >= 3 { Transform { scale: [f(0), f(1), f(2)], ..Default::default() }.to_matrix() }
        else if op.starts_with("xformOp:rotateXYZ") && v.len() >= 3 { Transform { rotation: [f(0), f(1), f(2)], ..Default::default() }.to_matrix() }
        else if op.starts_with("xformOp:rotateX") && !v.is_empty() { Transform { rotation: [f(0), 0.0, 0.0], ..Default::default() }.to_matrix() }
        else if op.starts_with("xformOp:rotateY") && !v.is_empty() { Transform { rotation: [0.0, f(0), 0.0], ..Default::default() }.to_matrix() }
        else if op.starts_with("xformOp:rotateZ") && !v.is_empty() { Transform { rotation: [0.0, 0.0, f(0)], ..Default::default() }.to_matrix() }
        else { continue };
        m = mat_mul(&m, &o);
    }
    m
}

fn collect(p: &Prim, parent: &Mat4, out: &mut Vec<Imported>) {
    let world = mat_mul(parent, &local_matrix(p));
    if p.ty == "Mesh" {
        let pts = nums(p.attrs.get("points"));
        let (counts, idx) = (nums(p.attrs.get("faceVertexCounts")), nums(p.attrs.get("faceVertexIndices")));
        let mut m = PolyMesh { verts: pts.chunks_exact(3).map(|c| [c[0] as f32, c[1] as f32, c[2] as f32]).collect(), faces: vec![] };
        let mut at = 0usize;
        for c in counts {
            let c = c as usize;
            let Some(f) = idx.get(at..at + c) else { break };
            at += c;
            if c >= 3 && f.iter().all(|&i| (i as usize) < m.verts.len()) { m.faces.push(f.iter().map(|&i| i as u32).collect()); }
        }
        let col = nums(p.attrs.get("primvars:displayColor").or(p.attrs.get("displayColor")));
        if !m.faces.is_empty() {
            out.push(Imported { name: p.name.clone(), mesh: m, transform: Transform::from_matrix(world), color: (col.len() >= 3).then(|| [col[0] as f32, col[1] as f32, col[2] as f32]) });
        }
    }
    for k in &p.kids { collect(k, &world, out); }
}

pub fn import(bytes: &[u8]) -> Result<Vec<Imported>, String> {
    if bytes.starts_with(b"PXR-USDC") { return Err("binary USD (.usdc) is not supported; export ASCII .usda from your tool".into()); }
    if bytes.starts_with(b"PK") { return Err(".usdz archives are not supported; extract and export ASCII .usda".into()); }
    let src = std::str::from_utf8(bytes).map_err(|_| "not an ASCII USD file".to_string())?;
    if !src.trim_start().starts_with("#usda") { return Err("not an ASCII USD (.usda) file".into()); }
    let toks = tokenize(src);
    let (mut i, mut out) = (0, vec![]);
    if toks.get(0) == Some(&Tok::P('(')) { skip_balanced(&toks, &mut i); }
    while i < toks.len() {
        if is_spec(&toks[i]) { let p = parse_prim(&toks, &mut i, 0); collect(&p, &IDENTITY, &mut out); } else { i += 1; }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #[test] fn usda_roundtrip() { super::super::check_roundtrip("usda", 3, 1e-4); }
    #[test]
    fn nested_xforms_and_ops() {
        let src = r#"#usda 1.0
(
    upAxis = "Y"
)
def Xform "Root" ( kind = "group" )
{
    double3 xformOp:translate = (10, 0, 0)
    uniform token[] xformOpOrder = ["xformOp:translate"]
    def Xform "Child"
    {
        float3 xformOp:scale = (2, 2, 2)
        double3 xformOp:translate = (0, 1, 0)
        uniform token[] xformOpOrder = ["xformOp:translate", "xformOp:scale"]
        def Mesh "Tri"
        {
            int[] faceVertexCounts = [3]
            int[] faceVertexIndices = [0, 1, 2]
            point3f[] points = [(0, 0, 0), (1, 0, 0), (0, 1, 0)]
            color3f[] primvars:displayColor = [(0.5, 0.25, 1)] ( interpolation = "constant" )
        }
    }
}"#;
        let items = super::import(src.as_bytes()).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!((items[0].name.as_str(), items[0].transform.position, items[0].transform.scale), ("Tri", [10.0, 1.0, 0.0], [2.0, 2.0, 2.0]));
        assert_eq!(items[0].color, Some([0.5, 0.25, 1.0]));
        assert!(super::import(b"PXR-USDC....").is_err());
    }
}
