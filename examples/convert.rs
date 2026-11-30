//! Headless converter: cargo run --example convert -- <dlc.rpf> <out_dir> [keys_dir]
//! Set RPF2GLB_WEB=1 (or =lite) for an optimized web / three.js export.
use std::sync::Arc;
use rpf2glb::crypto::{Decryptor, GtaKeys, NoDecryptor};
use rpf2glb::glb::{write_glb, ExportOptions};
use rpf2glb::rpf::RpfFileSystem;
use rpf2glb::vehicle::{detect_vehicles, load_vehicle, LoadOptions};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let (input, out) = (args.get(1).expect("input .rpf"), args.get(2).map(String::as_str).unwrap_or("out"));
    let dec: Arc<dyn Decryptor> = match args.get(3) {
        Some(k) => Arc::new(GtaKeys::load_dir(k.as_ref())?),
        None => Arc::new(NoDecryptor),
    };
    let fs = RpfFileSystem::open(input.as_ref(), dec)?;
    for w in &fs.warnings { eprintln!("warn: {w}"); }
    std::fs::create_dir_all(out)?;
    for v in detect_vehicles(&fs) {
        let scene = load_vehicle(&fs, &v, &LoadOptions::default())?;
        for l in &scene.log { println!("  {l}"); }
        let path = std::path::Path::new(out).join(format!("{}.glb", v.name));
        let web = match std::env::var("RPF2GLB_WEB").as_deref() {
            Ok("lite") => Some(rpf2glb::optimize::WebOptions::LITE),
            Ok(_) => Some(rpf2glb::optimize::WebOptions::WEB),
            Err(_) => None,
        };
        let opts = ExportOptions { web, ..Default::default() };
        let scene = match web {
            Some(w) => {
                let (s, r) = rpf2glb::optimize::optimize_scene(&scene, w.detail);
                println!("  optimized: {}", r.summary());
                s
            }
            None => scene,
        };
        let n = write_glb(&path, &scene, None, &opts)?;
        println!("{} -> {} ({n} bytes)", v.name, path.display());
    }
    Ok(())
}
