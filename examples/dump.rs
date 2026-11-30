use std::sync::Arc;
use rpf2glb::{crypto::NoDecryptor, rpf::RpfFileSystem, rsc7::Resource};
fn hex(vr: &rpf2glb::rsc7::VirtualReader, p: u64, n: u64, label: &str) {
    println!("== {label} @ {p:#x}");
    for r in (0..n).step_by(16) {
        let mut s = format!("  +{r:03x}:");
        for k in (0..16).step_by(8) { s += &format!(" {:016x}", vr.u64(p, r + k).unwrap_or(0xdead)); }
        println!("{s}");
    }
}
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let fs = RpfFileSystem::open(a[1].as_ref(), Arc::new(NoDecryptor)).unwrap();
    let i = fs.find_by_name(&a[2]).unwrap();
    let res = Resource::parse(&fs.extract(i).unwrap()).unwrap();
    println!("version {} sys {:#x} gfx {:#x}", res.header.version, res.system.len(), res.graphics.len());
    let vr = res.reader();
    let d = vr.u64(0x5000_0000, 0x30).unwrap();
    hex(&vr, d, 0xb0, "drawable");
    let list = vr.u64(d, 0x50).unwrap();
    let arr = vr.u64(list, 0).unwrap();
    let m = vr.u64(arr, 0).unwrap();
    hex(&vr, m, 0x30, "model0");
    let garr = vr.u64(m, 8).unwrap();
    let g = vr.u64(garr, 0).unwrap();
    hex(&vr, g, 0xa0, "geometry0");
    let sg = vr.u64(d, 0x10).unwrap();
    hex(&vr, sg, 0x40, "shadergroup");
    let sarr = vr.u64(sg, 0x10).unwrap();
    let sh = vr.u64(sarr, 0).unwrap();
    hex(&vr, sh, 0x30, "shader0");
    let pp = vr.u64(sh, 0).unwrap();
    hex(&vr, pp, 0x100, "params0");
    // ytd
    let i = fs.find_by_name(&a[3]).unwrap();
    let res = Resource::parse(&fs.extract(i).unwrap()).unwrap();
    let vr = res.reader();
    println!("ytd sys {:#x} gfx {:#x}", res.system.len(), res.graphics.len());
    hex(&vr, 0x5000_0000, 0x40, "dict");
    let (l, _) = vr.list(0x5000_0000, 0x30).unwrap();
    let t = vr.u64(l.unwrap(), 0).unwrap();
    hex(&vr, t, 0x90, "tex0");
    for off in [0x20u64, 0x28, 0x30] { if let Ok(Some(p)) = vr.ptr(t, off) { println!("str@{off:#x}: {:?}", vr.cstring(p)); } }
}
