//! Generates a synthetic `dlc.rpf` with two box-built "vehicles" (body, cabin, hood, doors,
//! windscreen glass and an instanced wheel) so the UI can be tried without game files.
//!
//! cargo run --example make_demo_rpf -- demo/dlc.rpf

use rpf2glb::testkit::*;
use rpf2glb::ytd::TexFormat;

fn rgb565(r: u8, g: u8, b: u8) -> u16 {
    ((r as u16 >> 3) << 11) | ((g as u16 >> 2) << 5) | (b as u16 >> 3)
}

/// DXT1 texture built from solid 4x4 blocks: a checker with a red band along the top edge
/// (makes UV orientation obvious: the band must appear at the top of each side panel).
fn body_texture(size: u16, base: (u8, u8, u8)) -> Vec<u8> {
    let blocks = size as usize / 4;
    let mut out = Vec::with_capacity(blocks * blocks * 8);
    for by in 0..blocks {
        for bx in 0..blocks {
            let c = if by < blocks / 8 {
                rgb565(220, 30, 30)
            } else if ((bx * 4 / 32) + (by * 4 / 32)) % 2 == 0 {
                rgb565(base.0, base.1, base.2)
            } else {
                rgb565(base.0 / 2, base.1 / 2, base.2 / 2)
            };
            out.extend_from_slice(&c.to_le_bytes());
            out.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        }
    }
    out
}

fn mesh(shape: (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<[f32; 2]>, Vec<u16>), shader: &str, diffuse: &str, bone: u16) -> MeshSpec {
    MeshSpec { positions: shape.0, normals: shape.1, uvs: shape.2, indices: shape.3, shader: shader.into(), diffuse: diffuse.into(), bone }
}

fn bone(name: &str, parent: i16, t: [f32; 3]) -> BoneSpec {
    BoneSpec { name: name.into(), parent, translation: t }
}

fn build_car(name: &str, len: f32) -> (Vec<u8>, Vec<u8>) {
    let h = len / 2.0;
    let bones = [
        bone("chassis", -1, [0.0, 0.0, 0.0]),
        bone("bodyshell", 0, [0.0, 0.0, 0.0]),
        bone("bonnet", 0, [0.0, h - 0.7, 0.9]),
        bone("door_dside_f", 0, [-0.93, -0.2, 0.6]),
        bone("door_pside_f", 0, [0.93, -0.2, 0.6]),
        bone("windscreen", 0, [0.0, 0.62, 1.12]),
        bone("wheel_lf", 0, [-0.85, h - 0.8, 0.36]),
        bone("wheel_rf", 0, [0.85, h - 0.8, 0.36]),
        bone("wheel_lr", 0, [-0.85, -h + 0.8, 0.36]),
        bone("wheel_rr", 0, [0.85, -h + 0.8, 0.36]),
    ];
    let meshes = [
        mesh(box_mesh([-0.9, -h, 0.25], [0.9, h, 0.9]), "vehicle_paint1", &format!("{name}_body"), 1),
        mesh(box_mesh([-0.75, -1.0, 0.9], [0.75, 0.6, 1.35]), "vehicle_paint2", &format!("{name}_body"), 1),
        mesh(box_mesh([-0.85, -0.6, 0.0], [0.85, 0.6, 0.04]), "vehicle_paint3", &format!("{name}_body"), 2),
        mesh(box_mesh([-0.03, -0.6, -0.3], [0.03, 0.6, 0.35]), "vehicle_shuts", &format!("{name}_body"), 3),
        mesh(box_mesh([-0.03, -0.6, -0.3], [0.03, 0.6, 0.35]), "vehicle_shuts", &format!("{name}_body"), 4),
        mesh(box_mesh([-0.7, -0.02, -0.2], [0.7, 0.02, 0.2]), "vehicle_vehglass", "demo_glass", 5),
        mesh(wheel_mesh(0.36, 0.26, 28), "vehicle_tire", "demo_tire", 6),
    ];
    build_yft(name, &meshes, &bones, &[])
}

fn textures(name: &str, color: (u8, u8, u8)) -> (Vec<u8>, Vec<u8>) {
    let tire: Vec<u8> = (0..64 * 16).flat_map(|i| {
        let x = i % 64;
        let v = if x % 8 < 2 { 70 } else { 28 };
        [v, v, v, 255] // BGRA
    }).collect();
    let glass: Vec<u8> = (0..16).flat_map(|_| [60u8, 90, 120, 90]).collect(); // RGBA
    build_ytd(&[
        TexSpec { name: format!("{name}_body"), width: 256, height: 256, format: TexFormat::Dxt1, data: body_texture(256, color) },
        TexSpec { name: "demo_tire".into(), width: 64, height: 16, format: TexFormat::Bgra8, data: tire },
        TexSpec { name: "demo_glass".into(), width: 4, height: 4, format: TexFormat::Rgba8, data: glass },
    ])
}

fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| "demo/dlc.rpf".into());
    let mut items = Vec::new();
    for (name, len, color) in [("demo", 4.2, (240u8, 150u8, 40u8)), ("demovan", 5.2, (60, 150, 230))] {
        let (s, g) = build_car(name, len);
        items.push(RpfItem::Resource { path: format!("{name}.yft"), data: build_rsc7(162, s, g) });
        let (s, g) = textures(name, color);
        items.push(RpfItem::Resource { path: format!("{name}.ytd"), data: build_rsc7(13, s, g) });
    }
    let vehicles_rpf = build_rpf(&items);
    let dlc = build_rpf(&[
        RpfItem::Binary { path: "setup2.xml".into(), data: b"<SSetupData><deviceName>dlc_demo</deviceName></SSetupData>".to_vec(), compress: true },
        RpfItem::Binary { path: "content.xml".into(), data: b"<CDataFileMgr__ContentsOfDataFileXml/>".to_vec(), compress: true },
        RpfItem::Binary { path: "x64/levels/gta5/vehicles.rpf".into(), data: vehicles_rpf, compress: false },
    ]);
    if let Some(dir) = std::path::Path::new(&out).parent() {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(&out, &dlc).unwrap();
    println!("wrote {out} ({} bytes)", dlc.len());
}
