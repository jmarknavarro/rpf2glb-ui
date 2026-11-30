//! List every file in an RPF: `listfiles <dlc.rpf> [name-to-extract out-dir]`.
use std::sync::Arc;
use rpf2glb::{crypto::NoDecryptor, rpf::RpfFileSystem};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let fs = RpfFileSystem::open(a[1].as_ref(), Arc::new(NoDecryptor)).unwrap();
    if a.len() > 3 {
        let i = fs.find_by_name(&a[2]).expect("not found");
        std::fs::write(format!("{}/{}", a[3], a[2]), fs.extract(i).unwrap()).unwrap();
        return;
    }
    for f in &fs.files { println!("{:8} res={} {}", f.size, f.is_resource, f.path); }
}
