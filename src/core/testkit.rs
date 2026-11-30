//! Builders for synthetic RPF7 / RSC7 / YTD / YFT data, used by tests and fixtures.
//! They mirror the layouts the parsers expect; they are not full-fidelity game writers.

use std::collections::BTreeMap;
use std::io::Write;

use flate2::write::DeflateEncoder;
use flate2::Compression;

use super::crypto::{aes_encrypt_in_place, ENC_AES, ENC_OPEN};
use super::hash::joaat;
use super::rsc7::{GRAPHICS_BASE, RSC7_MAGIC, SYSTEM_BASE};
use super::ytd::TexFormat;

/// Bump allocator over the two resource segments.
#[derive(Default)]
pub struct VirtualWriter {
    pub sys: Vec<u8>,
    pub gfx: Vec<u8>,
}

impl VirtualWriter {
    pub fn new() -> Self {
        Self::default()
    }

    fn seg(&mut self, ptr: u64) -> (&mut Vec<u8>, usize) {
        let off = (ptr & 0x0FFF_FFFF) as usize;
        if ptr >= GRAPHICS_BASE {
            (&mut self.gfx, off)
        } else {
            (&mut self.sys, off)
        }
    }

    /// Allocate `size` zeroed bytes (16-byte aligned) in the system segment.
    pub fn alloc(&mut self, size: usize) -> u64 {
        while self.sys.len() % 16 != 0 {
            self.sys.push(0);
        }
        let off = self.sys.len();
        self.sys.resize(off + size, 0);
        SYSTEM_BASE + off as u64
    }

    /// Append bytes to the graphics segment (16-byte aligned).
    pub fn gfx_bytes(&mut self, data: &[u8]) -> u64 {
        while self.gfx.len() % 16 != 0 {
            self.gfx.push(0);
        }
        let off = self.gfx.len();
        self.gfx.extend_from_slice(data);
        GRAPHICS_BASE + off as u64
    }

    pub fn sys_bytes(&mut self, data: &[u8]) -> u64 {
        let p = self.alloc(data.len());
        self.put(p, 0, data);
        p
    }

    pub fn cstr(&mut self, s: &str) -> u64 {
        let mut b = s.as_bytes().to_vec();
        b.push(0);
        self.sys_bytes(&b)
    }

    pub fn put(&mut self, ptr: u64, off: usize, data: &[u8]) {
        let (seg, base) = self.seg(ptr);
        seg[base + off..base + off + data.len()].copy_from_slice(data);
    }
    pub fn u8(&mut self, ptr: u64, off: usize, v: u8) {
        self.put(ptr, off, &[v]);
    }
    pub fn u16(&mut self, ptr: u64, off: usize, v: u16) {
        self.put(ptr, off, &v.to_le_bytes());
    }
    pub fn i16(&mut self, ptr: u64, off: usize, v: i16) {
        self.put(ptr, off, &v.to_le_bytes());
    }
    pub fn u32(&mut self, ptr: u64, off: usize, v: u32) {
        self.put(ptr, off, &v.to_le_bytes());
    }
    pub fn u64(&mut self, ptr: u64, off: usize, v: u64) {
        self.put(ptr, off, &v.to_le_bytes());
    }
    pub fn f32s(&mut self, ptr: u64, off: usize, v: &[f32]) {
        for (i, f) in v.iter().enumerate() {
            self.put(ptr, off + i * 4, &f.to_le_bytes());
        }
    }
    /// Write a `{ptr, count, capacity}` list header pointing at an array of u64 pointers.
    pub fn ptr_list(&mut self, at: u64, off: usize, ptrs: &[u64]) {
        let arr = self.alloc(ptrs.len().max(1) * 8);
        for (i, p) in ptrs.iter().enumerate() {
            self.u64(arr, i * 8, *p);
        }
        self.u64(at, off, arr);
        self.u16(at, off + 8, ptrs.len() as u16);
        self.u16(at, off + 10, ptrs.len() as u16);
    }
}

/// Page flags describing at least `min` bytes, plus the actual size they describe.
pub fn flags_for_size(min: usize, version_nibble: u32) -> (u32, usize) {
    let ver = (version_nibble & 0xF) << 28;
    if min == 0 {
        return (ver, 0);
    }
    let mut ss = 0u32;
    while (0x200usize << ss) < min && ss < 15 {
        ss += 1;
    }
    (ver | (1 << 27) | ss, 0x200usize << ss)
}

/// Build a complete RSC7 file (header + raw-deflate payload).
pub fn build_rsc7(version: u32, mut sys: Vec<u8>, mut gfx: Vec<u8>) -> Vec<u8> {
    let (sf, ss) = flags_for_size(sys.len(), version >> 4);
    let (gf, gs) = flags_for_size(gfx.len(), version & 0xF);
    sys.resize(ss, 0);
    gfx.resize(gs, 0);
    let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
    enc.write_all(&sys).unwrap();
    enc.write_all(&gfx).unwrap();
    let payload = enc.finish().unwrap();
    let mut out = Vec::new();
    out.extend_from_slice(&RSC7_MAGIC.to_le_bytes());
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&sf.to_le_bytes());
    out.extend_from_slice(&gf.to_le_bytes());
    out.extend_from_slice(&payload);
    out
}

pub enum RpfItem {
    Binary { path: String, data: Vec<u8>, compress: bool },
    /// A complete RSC7 file (as produced by [`build_rsc7`]).
    Resource { path: String, data: Vec<u8> },
}

impl RpfItem {
    fn path(&self) -> &str {
        match self {
            RpfItem::Binary { path, .. } | RpfItem::Resource { path, .. } => path,
        }
    }
}

enum Node {
    Dir(BTreeMap<String, Node>),
    File(usize),
}

/// Build an OPEN (unencrypted) RPF7 archive.
pub fn build_rpf(items: &[RpfItem]) -> Vec<u8> {
    build_rpf_inner(items, None)
}

/// Build an AES-encrypted RPF7 archive (entry table + names encrypted).
pub fn build_rpf_aes(items: &[RpfItem], key: &[u8; 32]) -> Vec<u8> {
    build_rpf_inner(items, Some(key))
}

fn build_rpf_inner(items: &[RpfItem], aes: Option<&[u8; 32]>) -> Vec<u8> {
    // Directory tree.
    let mut root = BTreeMap::new();
    for (i, it) in items.iter().enumerate() {
        let parts: Vec<&str> = it.path().split('/').collect();
        let mut cur = &mut root;
        for p in &parts[..parts.len() - 1] {
            let n = cur.entry(p.to_string()).or_insert_with(|| Node::Dir(BTreeMap::new()));
            cur = match n {
                Node::Dir(m) => m,
                Node::File(_) => panic!("path conflict"),
            };
        }
        cur.insert(parts[parts.len() - 1].to_string(), Node::File(i));
    }

    // Flatten breadth-first so each directory's children are contiguous.
    struct E {
        name: String,
        dir: Option<(u32, u32)>,
        file: Option<usize>,
    }
    let mut entries = vec![E { name: String::new(), dir: Some((0, 0)), file: None }];
    let mut queue: std::collections::VecDeque<(usize, &BTreeMap<String, Node>)> = std::collections::VecDeque::new();
    queue.push_back((0, &root));
    while let Some((ei, dir)) = queue.pop_front() {
        let first = entries.len() as u32;
        let mut subdirs = Vec::new();
        for (name, node) in dir {
            let idx = entries.len();
            match node {
                Node::Dir(m) => {
                    entries.push(E { name: name.clone(), dir: Some((0, 0)), file: None });
                    subdirs.push((idx, m));
                }
                Node::File(fi) => entries.push(E { name: name.clone(), dir: None, file: Some(*fi) }),
            }
        }
        entries[ei].dir = Some((first, dir.len() as u32));
        queue.extend(subdirs);
    }

    // Names block.
    let mut names = vec![0u8];
    let mut name_off = Vec::new();
    for e in &entries {
        if e.name.is_empty() {
            name_off.push(0u32);
        } else {
            name_off.push(names.len() as u32);
            names.extend_from_slice(e.name.as_bytes());
            names.push(0);
        }
    }
    while names.len() % 16 != 0 {
        names.push(0);
    }

    let header_len = 16 + entries.len() * 16 + names.len();
    let mut data = vec![0u8; header_len.div_ceil(512) * 512];
    let mut table = vec![0u8; entries.len() * 16];
    for (i, e) in entries.iter().enumerate() {
        let t = &mut table[i * 16..i * 16 + 16];
        if let Some((first, count)) = e.dir {
            t[0..4].copy_from_slice(&name_off[i].to_le_bytes());
            t[4..8].copy_from_slice(&0x7FFF_FF00u32.to_le_bytes());
            t[8..12].copy_from_slice(&first.to_le_bytes());
            t[12..16].copy_from_slice(&count.to_le_bytes());
            continue;
        }
        let offset_blocks = (data.len() / 512) as u64;
        match &items[e.file.unwrap()] {
            RpfItem::Binary { data: d, compress, .. } => {
                let stored = if *compress {
                    let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
                    enc.write_all(d).unwrap();
                    enc.finish().unwrap()
                } else {
                    d.clone()
                };
                let size = if *compress { stored.len() as u64 } else { 0 };
                let w = name_off[i] as u64 | size << 16 | offset_blocks << 40;
                t[0..8].copy_from_slice(&w.to_le_bytes());
                t[8..12].copy_from_slice(&(d.len() as u32).to_le_bytes());
                t[12..16].copy_from_slice(&0u32.to_le_bytes());
                data.extend_from_slice(&stored);
            }
            RpfItem::Resource { data: d, .. } => {
                let size = d.len() as u32;
                let off = offset_blocks as u32 | 0x80_0000;
                t[0..2].copy_from_slice(&(name_off[i] as u16).to_le_bytes());
                t[2..5].copy_from_slice(&size.to_le_bytes()[..3]);
                t[5..8].copy_from_slice(&off.to_le_bytes()[..3]);
                t[8..12].copy_from_slice(&d[8..12]);
                t[12..16].copy_from_slice(&d[12..16]);
                data.extend_from_slice(d);
            }
        }
        data.resize(data.len().div_ceil(512) * 512, 0);
    }

    let mut names_enc = names.clone();
    let enc = if let Some(k) = aes {
        aes_encrypt_in_place(k, &mut table);
        aes_encrypt_in_place(k, &mut names_enc);
        ENC_AES
    } else {
        ENC_OPEN
    };
    data[0..4].copy_from_slice(&super::rpf::RPF7_MAGIC.to_le_bytes());
    data[4..8].copy_from_slice(&(entries.len() as u32).to_le_bytes());
    data[8..12].copy_from_slice(&(names.len() as u32).to_le_bytes());
    data[12..16].copy_from_slice(&enc.to_le_bytes());
    data[16..16 + table.len()].copy_from_slice(&table);
    data[16 + table.len()..16 + table.len() + names_enc.len()].copy_from_slice(&names_enc);
    data
}

#[derive(Clone)]
pub struct TexSpec {
    pub name: String,
    pub width: u16,
    pub height: u16,
    pub format: TexFormat,
    pub data: Vec<u8>,
}

/// A DXT1 surface filled with one solid colour (RGB565, all indices 0).
pub fn solid_dxt1(width: u16, height: u16, rgb565: u16) -> Vec<u8> {
    let blocks = (width as usize).div_ceil(4) * (height as usize).div_ceil(4);
    let mut b = [0u8; 8];
    b[0..2].copy_from_slice(&rgb565.to_le_bytes());
    b.iter().copied().cycle().take(blocks * 8).collect()
}

/// Write a `pgDictionary<grcTexture>` and return its pointer.
pub fn write_texture_dictionary(w: &mut VirtualWriter, textures: &[TexSpec]) -> u64 {
    let dict = w.alloc(0x40);
    w.u32(dict, 0x18, 1);
    let mut sorted: Vec<&TexSpec> = textures.iter().collect();
    sorted.sort_by_key(|t| joaat(&t.name));
    let hashes = w.alloc(sorted.len().max(1) * 4);
    for (i, t) in sorted.iter().enumerate() {
        w.u32(hashes, i * 4, joaat(&t.name));
    }
    w.u64(dict, 0x20, hashes);
    w.u16(dict, 0x28, sorted.len() as u16);
    w.u16(dict, 0x2A, sorted.len() as u16);
    let mut ptrs = Vec::new();
    for t in sorted {
        let tp = w.alloc(0x90);
        let name = w.cstr(&t.name);
        w.u32(tp, 0x04, 1);
        w.u64(tp, 0x28, name);
        w.u16(tp, 0x50, t.width);
        w.u16(tp, 0x52, t.height);
        w.u16(tp, 0x54, 1);
        w.u32(tp, 0x58, t.format.to_u32());
        w.u8(tp, 0x5D, 1);
        let dp = w.gfx_bytes(&t.data);
        w.u64(tp, 0x70, dp);
        ptrs.push(tp);
    }
    w.ptr_list(dict, 0x30, &ptrs);
    dict
}

/// Build the segments of a `.ytd` (dictionary is the root block).
pub fn build_ytd(textures: &[TexSpec]) -> (Vec<u8>, Vec<u8>) {
    let mut w = VirtualWriter::new();
    let root = write_texture_dictionary(&mut w, textures);
    assert_eq!(root, SYSTEM_BASE);
    (w.sys, w.gfx)
}

pub struct MeshSpec {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u16>,
    pub shader: String,
    pub diffuse: String,
    /// Bone the (unskinned) model is bound to.
    pub bone: u16,
}

pub struct BoneSpec {
    pub name: String,
    pub parent: i16,
    pub translation: [f32; 3],
}

/// Build the segments of a `.yft`: one High-LOD model per mesh (each bound to its bone, with
/// its own shader), a skeleton and optional embedded textures.
pub fn build_yft(name: &str, meshes: &[MeshSpec], bones: &[BoneSpec], embedded: &[TexSpec]) -> (Vec<u8>, Vec<u8>) {
    let mut w = VirtualWriter::new();
    let frag = w.alloc(0x130);
    let drawable = w.alloc(0x150);
    let fname = w.cstr(name);
    w.u64(frag, 0x30, drawable);
    w.u64(frag, 0x58, fname);

    // Shader group: one shader per mesh + optional embedded textures.
    let sg = w.alloc(0x40);
    w.u64(drawable, 0x10, sg);
    if !embedded.is_empty() {
        let td = write_texture_dictionary(&mut w, embedded);
        w.u64(sg, 0x08, td);
    }
    let mut shaders = Vec::new();
    for mesh in meshes {
        let shader = w.alloc(0x30);
        let stub = w.alloc(0x50);
        let tname = w.cstr(&mesh.diffuse);
        w.u64(stub, 0x28, tname);
        let params = w.alloc(16 + 4);
        w.u8(params, 0, 0);
        w.u64(params, 8, stub);
        w.u32(params, 16, joaat("DiffuseSampler"));
        w.u64(shader, 0x00, params);
        w.u32(shader, 0x08, joaat(&mesh.shader));
        w.u8(shader, 0x10, 1);
        shaders.push(shader);
    }
    w.ptr_list(sg, 0x10, &shaders);

    // Skeleton.
    if !bones.is_empty() {
        let sk = w.alloc(0x70);
        w.u64(drawable, 0x18, sk);
        let barr = w.alloc(bones.len() * 0x50);
        for (i, b) in bones.iter().enumerate() {
            let bp = barr + i as u64 * 0x50;
            w.f32s(bp, 0x00, &[0.0, 0.0, 0.0, 1.0]);
            w.f32s(bp, 0x10, &b.translation);
            w.f32s(bp, 0x20, &[1.0, 1.0, 1.0]);
            w.i16(bp, 0x32, b.parent);
            let n = w.cstr(&b.name);
            w.u64(bp, 0x38, n);
            w.u16(bp, 0x42, i as u16);
        }
        w.u64(sk, 0x20, barr);
        w.u16(sk, 0x5E, bones.len() as u16);
    }

    // Vertex declaration shared by all meshes: position (Float3), normal (Float3), texcoord0 (Float2).
    let decl = w.alloc(0x10);
    w.u32(decl, 0x00, (1 << 0) | (1 << 3) | (1 << 6));
    w.u16(decl, 0x04, 32);
    w.u8(decl, 0x07, 3);
    w.u64(decl, 0x08, 0x7755_5555_5599_6996);

    let mut models = Vec::new();
    for (si, mesh) in meshes.iter().enumerate() {
        let mut vdata = Vec::new();
        for i in 0..mesh.positions.len() {
            for f in mesh.positions[i].iter().chain(mesh.normals[i].iter()).chain(mesh.uvs[i].iter()) {
                vdata.extend_from_slice(&f.to_le_bytes());
            }
        }
        let vdp = w.gfx_bytes(&vdata);
        let vb = w.alloc(0x80);
        w.u16(vb, 0x08, 32);
        w.u64(vb, 0x10, vdp);
        w.u32(vb, 0x18, mesh.positions.len() as u32);
        w.u64(vb, 0x20, vdp);
        w.u64(vb, 0x30, decl);
        let idata: Vec<u8> = mesh.indices.iter().flat_map(|i| i.to_le_bytes()).collect();
        let idp = w.gfx_bytes(&idata);
        let ib = w.alloc(0x60);
        w.u32(ib, 0x08, mesh.indices.len() as u32);
        w.u64(ib, 0x10, idp);

        let geom = w.alloc(0x98);
        w.u64(geom, 0x18, vb);
        w.u64(geom, 0x38, ib);
        w.u32(geom, 0x58, mesh.indices.len() as u32);
        w.u32(geom, 0x5C, mesh.indices.len() as u32 / 3);
        w.u16(geom, 0x60, mesh.positions.len() as u16);
        w.u16(geom, 0x62, 3);
        w.u16(geom, 0x70, 32);
        w.u64(geom, 0x78, vdp);

        let model = w.alloc(0x30);
        w.ptr_list(model, 0x08, &[geom]);
        let mapping = w.alloc(2);
        w.u16(mapping, 0, si as u16);
        w.u64(model, 0x20, mapping);
        w.u32(model, 0x28, (mesh.bone as u32) << 24);
        w.u16(model, 0x2E, 1);
        models.push(model);
    }

    let list = w.alloc(0x10);
    w.ptr_list(list, 0x00, &models);
    w.u64(drawable, 0x50, list);
    (w.sys, w.gfx)
}

/// Axis-aligned box (RAGE space) with per-face normals and 0..1 UVs per face.
pub fn box_mesh(min: [f32; 3], max: [f32; 3]) -> (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<[f32; 2]>, Vec<u16>) {
    let (mut p, mut n, mut uv, mut idx) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let c = |x: usize, y: usize, z: usize| [[min[0], max[0]][x], [min[1], max[1]][y], [min[2], max[2]][z]];
    // Each face: 4 corners counter-clockwise when seen from outside, plus its normal.
    let faces: [([[usize; 3]; 4], [f32; 3]); 6] = [
        ([[1, 0, 0], [1, 1, 0], [1, 1, 1], [1, 0, 1]], [1.0, 0.0, 0.0]),
        ([[0, 1, 0], [0, 0, 0], [0, 0, 1], [0, 1, 1]], [-1.0, 0.0, 0.0]),
        ([[1, 1, 0], [0, 1, 0], [0, 1, 1], [1, 1, 1]], [0.0, 1.0, 0.0]),
        ([[0, 0, 0], [1, 0, 0], [1, 0, 1], [0, 0, 1]], [0.0, -1.0, 0.0]),
        ([[0, 0, 1], [1, 0, 1], [1, 1, 1], [0, 1, 1]], [0.0, 0.0, 1.0]),
        ([[0, 1, 0], [1, 1, 0], [1, 0, 0], [0, 0, 0]], [0.0, 0.0, -1.0]),
    ];
    for (corners, normal) in faces {
        let base = p.len() as u16;
        for (k, cc) in corners.iter().enumerate() {
            p.push(c(cc[0], cc[1], cc[2]));
            n.push(normal);
            // UV origin top-left (D3D/glTF): v grows downwards.
            uv.push([[0.0, 1.0, 1.0, 0.0][k], [1.0, 1.0, 0.0, 0.0][k]]);
        }
        idx.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    (p, n, uv, idx)
}

/// Cylinder around the X axis (a wheel), centred at the origin, in RAGE space.
pub fn wheel_mesh(radius: f32, width: f32, segments: usize) -> (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<[f32; 2]>, Vec<u16>) {
    let (mut p, mut n, mut uv, mut idx) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let hw = width * 0.5;
    for s in 0..=segments {
        let a = s as f32 / segments as f32 * std::f32::consts::TAU;
        let (sa, ca) = a.sin_cos();
        for (k, x) in [-hw, hw].into_iter().enumerate() {
            p.push([x, ca * radius, sa * radius]);
            n.push([0.0, ca, sa]);
            uv.push([s as f32 / segments as f32 * 4.0, k as f32]);
        }
    }
    for s in 0..segments as u16 {
        let i = s * 2;
        idx.extend_from_slice(&[i, i + 2, i + 1, i + 1, i + 2, i + 3]);
    }
    // Caps.
    for (x, nx) in [(-hw, -1.0f32), (hw, 1.0)] {
        let center = p.len() as u16;
        p.push([x, 0.0, 0.0]);
        n.push([nx, 0.0, 0.0]);
        uv.push([0.5, 0.5]);
        for s in 0..=segments {
            let a = s as f32 / segments as f32 * std::f32::consts::TAU;
            let (sa, ca) = a.sin_cos();
            p.push([x, ca * radius, sa * radius]);
            n.push([nx, 0.0, 0.0]);
            uv.push([0.5 + ca * 0.5, 0.5 - sa * 0.5]);
        }
        for s in 0..segments as u16 {
            let (a, b) = (center + 1 + s, center + 2 + s);
            if nx > 0.0 { idx.extend_from_slice(&[center, a, b]) } else { idx.extend_from_slice(&[center, b, a]) }
        }
    }
    (p, n, uv, idx)
}
