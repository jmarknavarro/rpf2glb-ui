//! Import .glb/.gltf files and print what was read: cargo run --example import -- a.glb [b.glb ...]
fn main() {
    for p in std::env::args().skip(1) {
        let t = std::time::Instant::now();
        match rpf2glb::import::read_gltf(p.as_ref()) {
            Ok(s) => {
                for l in &s.log { println!("  {l}"); }
                println!("{p}: {} groups, bounds {:?} ({:.0} ms)", s.groups().len(), s.bounds(), t.elapsed().as_secs_f64() * 1000.0);
            }
            Err(e) => println!("{p}: ERROR {e}"),
        }
    }
}
