use std::sync::Arc;
use rpf2glb::{crypto::NoDecryptor, rpf::RpfFileSystem, vehicle::*};
fn main() {
    let fs = RpfFileSystem::open("R34/skyline/dlc.rpf".as_ref(), Arc::new(NoDecryptor)).unwrap();
    let vs = detect_vehicles(&fs);
    println!("vehicles: {:?}", vs.iter().map(|v| &v.name).collect::<Vec<_>>());
    let base = vs.iter().find(|v| v.name == "skyline").unwrap();
    let s = load_vehicle_with_mods(&fs, base, &LoadOptions::default(), &["skyline_bnt1".into(), "skyline_spoil_1".into(), "skyline_bumr1".into()]).unwrap();
    for l in s.log.iter().filter(|l| l.contains("tuning") || l.starts_with("scene")) { println!("{l}"); }
    for m in &s.mods { println!("  avail: {:24} {:12} {:10} off={:?}", m.model, m.kind, m.bone, m.turn_off_bones); }
    for g in s.groups().iter().filter(|g| g.0.contains(": ")) {
        let bb = rpf2glb::scene::bounds_of(s.parts.iter().filter(|p| p.group == g.0).flat_map(|p| p.positions.iter()));
        println!("  fitted {:40} {:?} {:?}", g.0, g.1, bb);
    }
    rpf2glb::glb::write_glb("/tmp/r34out/skyline_tuned.glb".as_ref(), &s, None, &Default::default()).unwrap();
}
