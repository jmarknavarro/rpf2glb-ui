//! Integration tests: RPF7 parsing + nested traversal, RSC7 pointer translation, and an
//! end-to-end synthetic DXT1 texture + mesh -> .glb export.

use std::sync::Arc;

use rpf2glb::crypto::{GtaKeys, NoDecryptor};
use rpf2glb::glb::{export_glb, read_glb_chunks, ExportOptions};
use rpf2glb::rpf::RpfFileSystem;
use rpf2glb::rsc7::{size_from_flags, Resource, VirtualReader};
use rpf2glb::testkit::*;
use rpf2glb::vehicle::{detect_vehicles, load_vehicle, LoadOptions};
use rpf2glb::ytd::{parse_ytd, TexFormat};
use rpf2glb::CoreError;

fn bin(path: &str, data: &[u8], compress: bool) -> RpfItem {
    RpfItem::Binary { path: path.into(), data: data.to_vec(), compress }
}

fn inner_archive() -> Vec<u8> {
    let (sys, gfx) = build_ytd(&[TexSpec { name: "tex".into(), width: 4, height: 4, format: TexFormat::Dxt1, data: solid_dxt1(4, 4, 0x07E0) }]);
    build_rpf(&[
        bin("readme.txt", b"hello from the nested archive", true),
        RpfItem::Resource { path: "textures/shared.ytd".into(), data: build_rsc7(13, sys, gfx) },
    ])
}

#[test]
fn rpf7_entries_and_nested_traversal() {
    let outer = build_rpf(&[
        bin("setup2.xml", b"<SSetupData/>", true),
        bin("content.xml", b"<CDataFileMgr__ContentsOfDataFileXml/>", false),
        bin("x64/levels/gta5/vehicles.rpf", &inner_archive(), false),
    ]);
    let fs = RpfFileSystem::open_bytes("dlc.rpf", outer, Arc::new(NoDecryptor)).unwrap();
    assert!(fs.warnings.is_empty(), "{:?}", fs.warnings);
    assert_eq!(fs.archives.len(), 2, "nested archive should be opened");

    let paths: Vec<&str> = fs.files.iter().map(|f| f.path.as_str()).collect();
    for expected in [
        "dlc.rpf/setup2.xml",
        "dlc.rpf/content.xml",
        "dlc.rpf/x64/levels/gta5/vehicles.rpf",
        "dlc.rpf/x64/levels/gta5/vehicles.rpf/readme.txt",
        "dlc.rpf/x64/levels/gta5/vehicles.rpf/textures/shared.ytd",
    ] {
        assert!(paths.contains(&expected), "missing {expected} in {paths:?}");
    }

    // Compressed and stored binaries.
    let i = fs.files.iter().position(|f| f.path.ends_with("setup2.xml")).unwrap();
    assert_eq!(fs.extract(i).unwrap(), b"<SSetupData/>");
    let i = fs.files.iter().position(|f| f.path.ends_with("content.xml")).unwrap();
    assert_eq!(fs.extract(i).unwrap(), b"<CDataFileMgr__ContentsOfDataFileXml/>");
    // Binary inside the nested archive (read through the zero-copy SubSource).
    let i = fs.files.iter().position(|f| f.path.ends_with("readme.txt")).unwrap();
    assert_eq!(fs.extract(i).unwrap(), b"hello from the nested archive");
    // Resource inside the nested archive round-trips through RSC7 + YTD parsing.
    let i = fs.files.iter().position(|f| f.path.ends_with("shared.ytd")).unwrap();
    assert!(fs.files[i].is_resource);
    let td = parse_ytd(&Resource::parse(&fs.extract(i).unwrap()).unwrap()).unwrap();
    assert_eq!(td.textures.len(), 1);
    assert_eq!(&td.textures[0].rgba[..4], &[0, 255, 0, 255]);
}

#[test]
fn rpf7_aes_requires_and_uses_keys() {
    let key = [0x42u8; 32];
    let data = build_rpf_aes(&[bin("a/b.txt", b"secret", true)], &key);
    assert!(matches!(
        RpfFileSystem::open_bytes("dlc.rpf", data.clone(), Arc::new(NoDecryptor)),
        Err(CoreError::NeedKeys("AES"))
    ));
    let keys = GtaKeys::from_bytes(Some(&key), None, None).unwrap();
    let fs = RpfFileSystem::open_bytes("dlc.rpf", data, Arc::new(keys)).unwrap();
    assert_eq!(fs.files.len(), 1);
    assert_eq!(fs.files[0].path, "dlc.rpf/a/b.txt");
    assert_eq!(fs.extract(0).unwrap(), b"secret");
}

#[test]
fn rpf7_rejects_garbage_without_panicking() {
    assert!(matches!(
        RpfFileSystem::open_bytes("x.rpf", b"NOPE____________".to_vec(), Arc::new(NoDecryptor)),
        Err(CoreError::BadMagic { .. })
    ));
    // Valid magic, absurd tables.
    let mut d = vec![0u8; 64];
    d[0..4].copy_from_slice(&0x52504637u32.to_le_bytes());
    d[4..8].copy_from_slice(&1000u32.to_le_bytes());
    assert!(RpfFileSystem::open_bytes("x.rpf", d, Arc::new(NoDecryptor)).is_err());
}

#[test]
fn rsc7_virtual_pointer_translation() {
    let mut sys = vec![0u8; 0x40];
    sys[0x10..0x14].copy_from_slice(&0xDEADBEEFu32.to_le_bytes());
    sys[0x20..0x28].copy_from_slice(&0x6000_0008u64.to_le_bytes()); // pointer into graphics
    sys[0x30..0x36].copy_from_slice(b"adder\0");
    let mut gfx = vec![0u8; 0x20];
    gfx[0x08..0x0C].copy_from_slice(&0x12345678u32.to_le_bytes());

    let res = Resource::parse(&build_rsc7(162, sys, gfx)).unwrap();
    assert_eq!(res.header.version, 162);
    assert_eq!(res.system.len(), size_from_flags(res.header.system_flags));
    assert_eq!(res.graphics.len(), size_from_flags(res.header.graphics_flags));

    let vr = res.reader();
    assert_eq!(vr.u32(0x5000_0000, 0x10).unwrap(), 0xDEADBEEF);
    assert_eq!(vr.u32(0x5000_0010, 0).unwrap(), 0xDEADBEEF);
    let gp = vr.ptr(0x5000_0000, 0x20).unwrap().unwrap();
    assert_eq!(gp, 0x6000_0008);
    assert_eq!(vr.u32(gp, 0).unwrap(), 0x12345678);
    assert_eq!(vr.cstring(0x5000_0030).unwrap(), "adder");

    // Malformed pointers are errors, never panics.
    assert!(matches!(vr.u32(0, 0), Err(CoreError::NullPointer(_))));
    assert!(matches!(vr.u32(0x7000_0000, 0), Err(CoreError::BadPointer { .. })));
    assert!(matches!(vr.u32(0x1_5000_0000, 0), Err(CoreError::BadPointer { .. })));
    assert!(matches!(vr.u32(0x5FFF_FFFF, 0), Err(CoreError::BadPointer { .. })));
    let end = 0x6000_0000 + res.graphics.len() as u64;
    assert!(vr.u32(end - 4, 0).is_ok());
    assert!(matches!(vr.u32(end - 2, 0), Err(CoreError::BadPointer { .. })));
    assert!(vr.u64(u64::MAX, 8).is_err());
    assert!(vr.slice(0x5000_0000, usize::MAX).is_err());
    assert!(VirtualReader::is_ptr(0x5000_1000) && VirtualReader::is_ptr(0x6000_0000));
    assert!(!VirtualReader::is_ptr(0x4000_0000) && !VirtualReader::is_ptr(0));
}

#[test]
fn rsc7_size_flags() {
    assert_eq!(size_from_flags(0), 0);
    assert_eq!(size_from_flags(1 << 27), 0x200);
    assert_eq!(size_from_flags((1 << 27) | 3), 0x1000);
    assert_eq!(size_from_flags((3 << 17) | 1), 0x400 * 16 * 3);
    let (f, s) = flags_for_size(5000, 0);
    assert_eq!(size_from_flags(f), s);
    assert!(s >= 5000);
}

/// Builds a synthetic `adder` vehicle (quad mesh bound to the `chassis` bone, red DXT1 texture
/// in `adder.ytd`) inside a nested archive, runs the full pipeline and checks the GLB.
#[test]
fn end_to_end_dxt1_mesh_to_glb_with_embedded_png() {
    let tex = TexSpec { name: "adder_sign_1".into(), width: 16, height: 8, format: TexFormat::Dxt1, data: solid_dxt1(16, 8, 0xF800) };
    let (ts, tg) = build_ytd(std::slice::from_ref(&tex));
    let mesh = MeshSpec {
        // RAGE Z-up quad in the XZ plane, 1 m above the chassis bone.
        positions: vec![[-1.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 0.0, 2.0], [-1.0, 0.0, 2.0]],
        normals: vec![[0.0, -1.0, 0.0]; 4],
        uvs: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
        indices: vec![0, 1, 2, 0, 2, 3],
        shader: "vehicle_paint1".into(),
        diffuse: "adder_sign_1".into(),
        bone: 1,
    };
    let bones = [
        BoneSpec { name: "chassis".into(), parent: -1, translation: [0.0, 0.0, 0.0] },
        BoneSpec { name: "bodyshell".into(), parent: 0, translation: [0.0, 0.0, 1.0] },
    ];
    let (ys, yg) = build_yft("adder", std::slice::from_ref(&mesh), &bones, &[]);
    let inner = build_rpf(&[
        RpfItem::Resource { path: "adder.yft".into(), data: build_rsc7(162, ys, yg) },
        RpfItem::Resource { path: "adder.ytd".into(), data: build_rsc7(13, ts, tg) },
    ]);
    let outer = build_rpf(&[bin("x64/vehicles.rpf", &inner, false)]);
    let fs = RpfFileSystem::open_bytes("dlc.rpf", outer, Arc::new(NoDecryptor)).unwrap();

    let vehicles = detect_vehicles(&fs);
    assert_eq!(vehicles.len(), 1);
    let v = &vehicles[0];
    assert_eq!(v.name, "adder");
    assert!(v.yft.is_some() && v.ytd.is_some());

    let scene = load_vehicle(&fs, v, &LoadOptions::default()).unwrap();
    assert_eq!(scene.parts.len(), 1, "log: {:#?}", scene.log);
    assert_eq!(scene.triangle_count(), 2);
    let part = &scene.parts[0];
    assert_eq!(part.group, "bodyshell");
    // Bone transform (z+1) applied, then RAGE->glTF: [x, y, z] -> [x, z, -y].
    assert!(part.positions.contains(&[1.0, 3.0, -0.0]) || part.positions.contains(&[1.0, 3.0, 0.0]), "{:?}", part.positions);
    assert!(part.normals.iter().all(|n| (n[2] - 1.0).abs() < 1e-6), "normal (0,-1,0) should become (0,0,1)");
    let mat = &scene.materials[part.material];
    assert_eq!(mat.shader, "vehicle_paint1");
    let ti = mat.base_color_texture.expect("diffuse texture should resolve from adder.ytd");
    assert!(scene.textures[ti].used);

    let glb = export_glb(&scene, None, &ExportOptions::default()).unwrap();
    assert_eq!(&glb[0..4], b"glTF");
    assert_eq!(glb.len() % 4, 0);
    let (json, binc) = read_glb_chunks(&glb).unwrap();
    assert_eq!(binc.len() % 4, 0);

    let root: gltf_json::Root = serde_json::from_slice(&json).expect("valid glTF JSON");
    assert_eq!(root.asset.version, "2.0");
    assert_eq!(root.images.len(), 1);
    assert_eq!(root.images[0].mime_type.as_ref().unwrap().0, "image/png");
    let view = &root.buffer_views[root.images[0].buffer_view.unwrap().value()];
    let off = view.byte_offset.unwrap().0 as usize;
    let len = view.byte_length.0 as usize;
    let png = &binc[off..off + len];
    assert_eq!(&png[..4], b"\x89PNG", "embedded image must be a PNG");
    assert_eq!(off % 4, 0, "buffer views are 4-byte aligned");

    let img = image::load_from_memory(png).unwrap().to_rgba8();
    assert_eq!(img.dimensions(), (16, 8));
    assert_eq!(img.get_pixel(3, 3).0, [255, 0, 0, 255]);

    // Material wiring: base colour texture -> texture -> image.
    let m = &root.materials[0];
    let info = m.pbr_metallic_roughness.base_color_texture.as_ref().unwrap();
    assert_eq!(root.textures[info.index.value()].source.value(), 0);
    assert_eq!(root.meshes.len(), 1);
    let prim = &root.meshes[0].primitives[0];
    assert!(prim.indices.is_some() && prim.material.is_some());
    assert_eq!(root.buffers[0].byte_length.0 as usize, binc.len());
}

#[test]
fn replaced_texture_is_exported() {
    let tex = TexSpec { name: "body".into(), width: 8, height: 8, format: TexFormat::Dxt1, data: solid_dxt1(8, 8, 0xF800) };
    let (ts, tg) = build_ytd(std::slice::from_ref(&tex));
    let mesh = MeshSpec {
        positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 0.0, 1.0]],
        normals: vec![[0.0, -1.0, 0.0]; 3],
        uvs: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]],
        indices: vec![0, 1, 2],
        shader: "vehicle_mesh".into(),
        diffuse: "body".into(),
        bone: 0,
    };
    let bones = [BoneSpec { name: "chassis".into(), parent: -1, translation: [0.0; 3] }];
    let (ys, yg) = build_yft("car", std::slice::from_ref(&mesh), &bones, &[]);
    let rpf = build_rpf(&[
        RpfItem::Resource { path: "car.yft".into(), data: build_rsc7(162, ys, yg) },
        RpfItem::Resource { path: "car.ytd".into(), data: build_rsc7(13, ts, tg) },
    ]);
    let fs = RpfFileSystem::open_bytes("dlc.rpf", rpf, Arc::new(NoDecryptor)).unwrap();
    let v = &detect_vehicles(&fs)[0];
    let mut scene = load_vehicle(&fs, v, &LoadOptions::default()).unwrap();

    // 3x2 blue replacement (different size from the 8x8 original).
    let blue: Vec<u8> = (0..6).flat_map(|_| [0u8, 0, 255, 255]).collect();
    assert!(scene.replace_texture("BODY", 3, 2, Arc::new(blue), "blue.png"));
    assert!(!scene.replace_texture("nope", 1, 1, Arc::new(vec![0; 4]), "x.png"));
    assert_eq!(scene.textures[0].replaced.as_deref(), Some("blue.png"));

    let glb = export_glb(&scene, None, &ExportOptions::default()).unwrap();
    let (json, bin) = read_glb_chunks(&glb).unwrap();
    let root: gltf_json::Root = serde_json::from_slice(&json).unwrap();
    let view = &root.buffer_views[root.images[0].buffer_view.unwrap().value()];
    let off = view.byte_offset.unwrap().0 as usize;
    let png = &bin[off..off + view.byte_length.0 as usize];
    let img = image::load_from_memory(png).unwrap().to_rgba8();
    assert_eq!(img.dimensions(), (3, 2));
    assert_eq!(img.get_pixel(1, 1).0, [0, 0, 255, 255]);
}

#[test]
fn glb_import_round_trips_lossless_and_web_exports() {
    let tex = TexSpec { name: "rt_sign".into(), width: 16, height: 8, format: TexFormat::Dxt1, data: solid_dxt1(16, 8, 0xF800) };
    let (ts, tg) = build_ytd(std::slice::from_ref(&tex));
    let mesh = MeshSpec {
        positions: vec![[-1.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 0.0, 2.0], [-1.0, 0.0, 2.0]],
        normals: vec![[0.0, -1.0, 0.0]; 4],
        uvs: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
        indices: vec![0, 1, 2, 0, 2, 3],
        shader: "vehicle_paint1".into(),
        diffuse: "rt_sign".into(),
        bone: 1,
    };
    let bones = [
        BoneSpec { name: "chassis".into(), parent: -1, translation: [0.0, 0.0, 0.0] },
        BoneSpec { name: "bodyshell".into(), parent: 0, translation: [0.0, 0.0, 1.0] },
    ];
    let (ys, yg) = build_yft("rt", std::slice::from_ref(&mesh), &bones, &[]);
    let inner = build_rpf(&[
        RpfItem::Resource { path: "rt.yft".into(), data: build_rsc7(162, ys, yg) },
        RpfItem::Resource { path: "rt.ytd".into(), data: build_rsc7(13, ts, tg) },
    ]);
    let fs = RpfFileSystem::open_bytes("dlc.rpf", build_rpf(&[bin("x64/vehicles.rpf", &inner, false)]), Arc::new(NoDecryptor)).unwrap();
    let v = &detect_vehicles(&fs)[0];
    let scene = load_vehicle(&fs, v, &LoadOptions::default()).unwrap();
    let (min0, max0) = scene.bounds().unwrap();

    for web in [None, Some(rpf2glb::optimize::WebOptions::WEB)] {
        let glb = export_glb(&scene, None, &ExportOptions { web, ..Default::default() }).unwrap();
        let back = rpf2glb::import::parse_gltf(&glb, None, "rt").unwrap_or_else(|e| panic!("web={}: {e}", web.is_some()));
        assert_eq!(back.triangle_count(), scene.triangle_count(), "web={}", web.is_some());
        assert_eq!(back.parts[0].group, "bodyshell");
        let (min1, max1) = back.bounds().unwrap();
        for k in 0..3 {
            assert!((min0[k] - min1[k]).abs() < 1e-2 && (max0[k] - max1[k]).abs() < 1e-2, "bounds {min0:?}..{max0:?} vs {min1:?}..{max1:?}");
        }
        assert!(back.parts[0].normals.iter().all(|n| (n[2] - 1.0).abs() < 0.02), "{:?}", back.parts[0].normals);
        let ti = back.materials[back.parts[0].material].base_color_texture.expect("texture survives");
        let t = &back.textures[ti];
        assert_eq!((t.width, t.height), (16, 8));
        let px = &t.rgba[0..4];
        assert!(px[0] > 230 && px[1] < 25 && px[2] < 25, "red pixel, got {px:?}");
    }
}
