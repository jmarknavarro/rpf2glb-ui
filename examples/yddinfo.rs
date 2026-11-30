//! Dump drawables in .ydd / .ydr files inside an RPF: `yddinfo <dlc.rpf> <name-substring>`.
use std::sync::Arc;
use rpf2glb::{crypto::NoDecryptor, rpf::RpfFileSystem, rsc7::Resource, yft::*};
fn show(d: &Drawable) {
    println!("  bones={} shaders={} lods={:?}", d.bones.len(), d.shaders.len(), d.lods.iter().map(|l| l.len()).collect::<Vec<_>>());
    for s in &d.shaders { println!("    shader {} {:?}", s.name, s.textures.iter().map(|t| format!("{}={}", t.param, t.texture)).collect::<Vec<_>>()); }
    for m in &d.lods[0] { println!("    model skin={} bone={} geos={} verts={}", m.has_skin, m.bone_index, m.geometries.len(), m.geometries.iter().map(|g| g.positions.len()).sum::<usize>()); }
    if !d.bones.is_empty() { println!("    bones: {:?}", d.bones.iter().take(12).map(|b| &b.name).collect::<Vec<_>>()); }
}
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let fs = RpfFileSystem::open(a[1].as_ref(), Arc::new(NoDecryptor)).unwrap();
    for (i, f) in fs.files.iter().enumerate() {
        if !f.path.contains(&a[2]) || !f.is_resource { continue; }
        let res = match Resource::parse(&fs.extract(i).unwrap()) { Ok(r) => r, Err(e) => { println!("{} ERR {e}", f.path); continue } };
        println!("== {} (ver {})", f.path, res.header.version);
        match f.extension().as_str() {
            "ydd" => { let (ds, w) = parse_ydd(&res).unwrap(); println!("  warnings {w:?}"); for (h, d) in &ds { println!(" hash {h:08x}"); show(d); } }
            "ydr" => { let fr = parse_ydr(&res).unwrap(); println!("  warnings {:?}", fr.warnings); show(&fr.drawable); }
            "yft" => { let fr = parse_yft(&res).unwrap(); println!("  warnings {:?}", fr.warnings); show(&fr.drawable); }
            "ytd" => { let td = rpf2glb::ytd::parse_ytd(&res).unwrap(); for t in &td.textures { println!("  tex {} {}x{} {}", t.name, t.width, t.height, t.format.label()); } }
            _ => {}
        }
    }
}
#[allow(dead_code)]
fn _unused() {}
