use std::sync::Arc;
use rpf2glb::{crypto::NoDecryptor, rpf::RpfFileSystem, vehicle::*, glb::encode_png};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let fs = RpfFileSystem::open(a[1].as_ref(), Arc::new(NoDecryptor)).unwrap();
    for (i, f) in fs.files.iter().enumerate() {
        if f.name.ends_with(".meta") || f.name.ends_with(".xml") { println!("META {} ({} bytes)", f.path, f.size); if a.len() > 3 { std::fs::write(format!("{}/{}", a[3], f.name), fs.extract(i).unwrap()).ok(); } }
    }
    let v = detect_vehicles(&fs).into_iter().find(|v| v.name == a[2]).unwrap();
    let s = load_vehicle(&fs, &v, &LoadOptions::default()).unwrap();
    for m in &s.materials {
        let tex = m.base_color_texture.map(|t| s.textures[t].name.clone());
        let used: usize = s.parts.iter().filter(|p| std::ptr::eq(&s.materials[p.material], m)).map(|p| p.triangle_count()).sum();
        println!("{:28} diffuse={:?} tris={used} alpha={:?} slots={}", m.name, tex, m.alpha, m.slots.iter().map(|x| format!("{}={}", x.param, x.texture)).collect::<Vec<_>>().join(" "));
    }
    if a.len() > 3 { for t in &s.textures { std::fs::write(format!("{}/{}.png", a[3], t.name), encode_png(t.width, t.height, &t.rgba).unwrap()).unwrap(); } }
}
