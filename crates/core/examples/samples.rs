//! Writes one sample scene in every export format: cargo run -p aether3d-core --example samples -- <dir>
use aether3d_core::*;
fn main() {
    let dir = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    let mut d = Document::new();
    d.edit(|s| {
        s.add(Primitive::Cube, Some("Box A".into()), Transform { position: [1.0, 2.0, 3.0], rotation: [10.0, 35.0, -20.0], scale: [1.0, 2.0, 0.5] }, [1.0, 0.25, 0.1]);
        s.add(Primitive::Sphere, Some("Ball".into()), Transform { position: [-2.0, 0.0, 0.0], ..Default::default() }, [0.1, 0.4, 0.9]);
        s.add(Primitive::Cylinder, Some("Pillar".into()), Transform { position: [0.0, 0.0, -3.0], ..Default::default() }, [0.2, 0.8, 0.2]);
        let o = s.get_mut(1)?; o.modifiers.push(Modifier::Subdivide { levels: 1 });
        Ok(())
    }).unwrap();
    for ext in formats::FORMATS { std::fs::write(format!("{dir}/sample.{ext}"), formats::export(&d.scene, ext).unwrap()).unwrap(); }
}
