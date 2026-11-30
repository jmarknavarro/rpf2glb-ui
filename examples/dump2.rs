use std::sync::Arc;
use rpf2glb::{crypto::NoDecryptor, rpf::RpfFileSystem, rsc7::{Resource, VirtualReader}};
fn hex(vr: &VirtualReader, p: u64, n: u64, label: &str) {
    println!("== {label} @ {p:#x}");
    for r in (0..n).step_by(16) {
        println!("  +{r:03x}: {:016x} {:016x}", vr.u64(p, r).unwrap_or(0xdead), vr.u64(p, r + 8).unwrap_or(0xdead));
    }
}
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let fs = RpfFileSystem::open(a[1].as_ref(), Arc::new(NoDecryptor)).unwrap();
    let res = Resource::parse(&fs.extract(fs.find_by_name(&a[2]).unwrap()).unwrap()).unwrap();
    let vr = res.reader();
    hex(&vr, 0x5000_0000, 0x130, "fragtype");
    let g = vr.u64(0x5000_0000, 0xF0).unwrap();
    hex(&vr, g, 0x30, "physlodgroup");
    let l1 = vr.u64(g, 0x10).unwrap();
    hex(&vr, l1, 0x130, "physlod1");
    for f in [0xC0u64,0xC8,0xD0,0xD8,0xE8,0xF0,0xF8,0x100] {
        let arr = vr.u64(l1, f).unwrap();
        let e: Vec<String> = (0..4).map(|i| format!("{:x}", vr.u64(arr, i*8).unwrap_or(0))).collect();
        println!("physlod1+{f:#x} -> {arr:#x}: {}", e.join(" "));
    }
    // skeleton bone tags
    let main = vr.u64(0x5000_0000, 0x30).unwrap();
    let sk = vr.u64(main, 0x18).unwrap();
    let bp = vr.u64(sk, 0x20).unwrap();
    for i in 0..66u64 { let b = bp + i*0x50; let n = vr.cstring(vr.u64(b,0x38).unwrap()).unwrap(); if n.starts_with("wheel_") { println!("bone {i} {n} rot={:?} pos={:?} parent={}", vr.vec4(b,0).unwrap(), vr.vec3(b,0x10).unwrap(), vr.i16(b,0x32).unwrap()); } }
    // all drawables (VFT 'DRFR'-style marker of main drawable)
    let main = vr.u64(0x5000_0000, 0x30).unwrap();
    let marker = vr.u32(main, 0).unwrap();
    let mut off = 0usize;
    while off + 4 <= res.system.len() {
        if u32::from_le_bytes(res.system[off..off+4].try_into().unwrap()) == marker {
            let p = 0x5000_0000 + off as u64;
            let name = vr.ptr(p, 0x120).ok().flatten().and_then(|n| vr.cstring(n).ok());
            let _ = name;
            // who references this drawable?
            let mut refs = Vec::new();
            for o in (0..res.system.len().saturating_sub(8)).step_by(8) {
                if u64::from_le_bytes(res.system[o..o+8].try_into().unwrap()) == p { refs.push(0x5000_0000 + o as u64); }
            }
            let models = vr.u64(p, 0x50).ok().and_then(|l| vr.list(l, 0).ok()).map(|x| x.1);
            if refs.len()==1 && models.is_some() { hex(&vr, refs[0]-0xA0, 0x100, "child-with-model"); }
            println!("drawable @ {p:#x} high-models={models:?} refs={:x?}", refs);
        }
        off += 16;
    }
}
