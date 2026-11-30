//! Custom wheel import with and without optimization:
//! cargo run --release --example bench_wheel -- <dlc.rpf> <wheel.ydr>
use std::sync::Arc;
use rpf2glb::crypto::NoDecryptor;
use rpf2glb::rpf::RpfFileSystem;
use rpf2glb::vehicle::{detect_vehicles, load_vehicle_full, Extras, LoadOptions};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let fs = RpfFileSystem::open(a[1].as_ref(), Arc::new(NoDecryptor)).unwrap();
    let v = detect_vehicles(&fs).into_iter().next().unwrap();
    let extras = Extras { wheel: Some(a[2].clone().into()), ..Default::default() };
    for optimize_wheels in [false, true] {
        let t = std::time::Instant::now();
        let s = load_vehicle_full(&fs, &v, &LoadOptions { optimize_wheels, ..Default::default() }, &[], &extras).unwrap();
        let wheel_tris: usize = s.parts.iter().filter(|p| p.group.contains("Wheel_")).map(|p| p.triangle_count()).sum();
        println!("optimize_wheels={optimize_wheels}: car {} tris, wheels {} tris, load {:.0} ms", s.triangle_count(), wheel_tris, t.elapsed().as_secs_f64() * 1000.0);
        if let Some(out) = a.get(3) {
            let path = format!("{out}/wheel_{}.glb", if optimize_wheels { "opt" } else { "orig" });
            rpf2glb::glb::write_glb(path.as_ref(), &s, None, &Default::default()).unwrap();
        }
        for l in s.log.iter().filter(|l| l.contains("custom wheel")) { println!("  {l}"); }
    }
}
