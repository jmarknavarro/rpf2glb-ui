//! Times the viewport's per-frame CPU work on a real vehicle: cargo run --example bench_pick -- <dlc.rpf>
use std::sync::Arc;
use std::time::Instant;
use rpf2glb::crypto::NoDecryptor;
use rpf2glb::rpf::RpfFileSystem;
use rpf2glb::vehicle::{detect_vehicles, load_vehicle, LoadOptions};

fn main() {
    let path = std::env::args().nth(1).expect("dlc.rpf");
    let fs = RpfFileSystem::open(path.as_ref(), Arc::new(NoDecryptor)).unwrap();
    let v = detect_vehicles(&fs).into_iter().next().unwrap();
    let scene = load_vehicle(&fs, &v, &LoadOptions::default()).unwrap();
    let tris = scene.triangle_count();
    // Ray from a typical camera through the car's centre (worst case: hits most part AABBs).
    let (mn, mx) = scene.bounds().unwrap();
    let c = glam::Vec3::new((mn[0] + mx[0]) / 2.0, (mn[1] + mx[1]) / 2.0, (mn[2] + mx[2]) / 2.0);
    let origin = c + glam::Vec3::new(4.0, 1.5, -4.0);
    let dir = (c - origin).normalize();
    let bounds: Vec<_> = scene.parts.iter().map(|p| p.bounds()).collect();
    let n = 20;
    let t = Instant::now();
    let mut hits = 0;
    for _ in 0..n {
        let inv = glam::Vec3::ONE / dir;
        for (pi, part) in scene.parts.iter().enumerate() {
            let Some((a, b)) = bounds[pi] else { continue };
            let t1 = (glam::Vec3::from(a) - origin) * inv;
            let t2 = (glam::Vec3::from(b) - origin) * inv;
            if t1.max(t2).min_element() < t1.min(t2).max_element().max(0.0) { continue }
            for tri in part.indices.chunks_exact(3) {
                let a = glam::Vec3::from(part.positions[tri[0] as usize]);
                let e1 = glam::Vec3::from(part.positions[tri[1] as usize]) - a;
                let e2 = glam::Vec3::from(part.positions[tri[2] as usize]) - a;
                let pv = dir.cross(e2);
                let det = e1.dot(pv);
                if det.abs() < 1e-9 { continue }
                let u = (origin - a).dot(pv) / det;
                if (0.0..=1.0).contains(&u) { hits += 1; }
            }
        }
    }
    let pick_ms = t.elapsed().as_secs_f64() * 1000.0 / n as f64;
    let t = Instant::now();
    for _ in 0..n { std::hint::black_box(scene.bounds()); }
    let bounds_ms = t.elapsed().as_secs_f64() * 1000.0 / n as f64;
    println!("{tris} tris: pick {pick_ms:.2} ms/frame, bounds {bounds_ms:.2} ms/frame  (scaled to 757k: pick {:.1} ms, bounds {:.1} ms) [{hits}]", pick_ms * 757148.0 / tris as f64, bounds_ms * 757148.0 / tris as f64);
}
