# RPF2GLB

<img src="assets/icon.png" width="96" alt="RPF2GLB icon" />

**RPF2GLB: a standalone GTA V vehicle viewer and glTF exporter.** Open a `dlc.rpf`, preview the car in a live 3D viewport with its real textures, fit tuning parts, pick a paint, and export a clean `.glb` (glTF 2.0 binary) with embedded PNG textures. Native Rust, no OpenIV, no game install required for unencrypted mod archives.

Exports open directly in Blender, Three.js, Windows 3D Viewer and anything else that reads glTF 2.0.

---

## Features

**Archives**
- Reads **RPF7** archives and opens nested `.rpf` files automatically (e.g. `dlc.rpf/x64/levels/gta5/vehicles.rpf`).
- Works out of the box with unencrypted / `OPEN` archives, which is what modding tools produce.
- Rockstar-encrypted archives (AES and NG) work if you supply your own key files (see [Encrypted archives](#encrypted-archives)).
- Large archives are read on demand from disk. Parsing runs on a background thread, so the UI never freezes.

**Vehicles**
- Detects vehicles automatically by pairing `name.yft` / `name_hi.yft` with `name.ytd` / `name+hi.ytd`.
- Parses `.yft` fragments: skeleton, shader groups, vertex/index buffers and LODs (High / Med / Low).
- Reads the wheel physics children and instances the wheel mesh onto every wheel bone, as the game does.
- Splits the car into toggleable parts by bone: chassis, doors, hood, trunk, wheels, glass, interior and body parts.

**Textures**
- Decodes `.ytd` dictionaries and embedded textures: **DXT1, DXT3, DXT5, BC4, BC5, BC7, A8R8G8B8, A8B8G8R8**, plus a few legacy formats.
- Shows a per-shader match report: which textures were found, and which are missing.
- GTA's shared textures (`vehicle_generic_*`, `black`, tyre walls, glass…) aren't shipped in mods. RPF2GLB substitutes sensible stand-in colours for them instead of a flat grey.

**Paint**
- Reads the car's factory colour sets from `carvariations.meta`.
- Primary and secondary colour pickers, a menu of all 160 stock GTA colours, and gloss / metal sliders.
- Changes show live in the viewport and are baked into the export.

**Tuning**
- Reads mod kits from `carcols.meta` and offers one dropdown per slot: spoiler, bumpers, skirts, bonnet, exhaust and so on.
- Each part is placed on its attach bone, and the stock geometry it replaces (`turnOffBones`) is removed.
- Tuning parts are hidden from the vehicle list, since they're fitted to a car rather than being cars.

**Presets & memory**
- Each car's last setup (parts and paint) is remembered automatically between sessions.
- Save named presets per car ("Street", "Track"…), apply them with a click, or reset to **Stock**.

**Export**
- One-click **Export .glb** of the car exactly as previewed: fitted parts, paint, and only the visible parts.
- **Export all** batch-exports every vehicle in the archive to a folder (stock parts, factory colour set #0).
- Output is validated against the official Khronos glTF validator (0 errors, 0 warnings on real vehicle files).
- Converts coordinates from RAGE Z-up to glTF Y-up, normalises triangle winding, packs textures as 4-byte-aligned PNGs in the BIN chunk, and names a node per part group.

**Interface**
- Dark UI with rounded cards and a violet → pink accent.
- Drag-and-drop a `.rpf` anywhere on the window, or click the empty viewport to browse.
- Orbit / pan / zoom viewport with Studio and Rim lighting, plus wireframe, texture and ground toggles.
- Inspector with texture thumbnails, shader slots, stats and a conversion log.

---

## Quick start

Requires the Rust toolchain ([rustup.rs](https://rustup.rs)). Developed with Rust 1.100.

```sh
git clone <this repo> rpf2glb-ui
cd rpf2glb-ui
cargo run --release
```

Open an archive with any of these:
- drag a `.rpf` onto the window
- click the empty viewport
- use **Open archive** in the header
- pass the path on the command line:

```sh
cargo run --release -- path/to/dlc.rpf
# or run the built binary directly
./target/release/RPF2GLB path/to/dlc.rpf
```

No game files handy? Generate a small synthetic test archive:

```sh
cargo run --example make_demo_rpf -- demo/dlc.rpf
cargo run --release -- demo/dlc.rpf
```

---

## Using RPF2GLB

| Area | What it does |
|---|---|
| **Header** | Open archive · Load keys · status indicator · **Export all** · **Export .glb** |
| **Left sidebar** | Vehicles (with `HI` / `YTD` / `+HI` tags) · Level of detail · Presets · Paint · Tuning · Parts · Archive tree |
| **Viewport** | Left-drag orbit · Right/Shift-drag pan · Scroll zoom · Double-click reset · floating toolbar for Reset, Wireframe, Textures, Ground, Studio/Rim and Lights |
| **Inspector** | Textures (thumbnails, size, format, source) · Shaders (texture slots, found/missing) · Stats · Log |

**Typical workflow:** open the archive → pick a car → choose a LOD → fit tuning parts → pick a paint or colour set → untick any parts you don't want → **Export .glb**.

### macOS app

Package a proper `RPF2GLB.app`, with an icon, name, version and copyright in Finder, the Dock and **About RPF2GLB**:

```sh
scripts/bundle-macos.sh            # -> target/macos-<arch>/RPF2GLB.app (arm64 or x86_64; default: this Mac)
open target/macos-arm64/RPF2GLB.app
scripts/make-dmg-macos.sh          # -> releases/v<version>/RPF2GLB-<version>-macos-{arm64,x86_64}.dmg
```

The script builds a release binary, generates the `.icns` from `assets/icon.png` with macOS's `sips`/`iconutil`, writes `Info.plist`, and ad-hoc signs the bundle.

### Windows .exe (cross-built from macOS / Linux)

```sh
brew install mingw-w64           # once (Linux: your distro's mingw-w64 package)
scripts/build-windows.sh         # -> releases/v<version>/RPF2GLB-<version>-windows-x64.exe
```

A single self-contained 64-bit `.exe` for Windows 10/11: the C++ runtime is linked statically, so no extra DLLs ship with it. Settings live in `.cargo/config.toml`.

### Release files

Release builds go to `releases/v<version>/` (git-ignored, outside `target/`, so `cargo clean` never deletes them). Each build script refreshes `SHA256SUMS.txt` there; run `scripts/checksums.sh releases/v<version>` to regenerate it by hand. Upload the folder's contents to the GitHub release.

### Headless conversion

Batch-convert every vehicle in an archive without the UI:

```sh
cargo run --release --example convert -- path/to/dlc.rpf out_dir/ [keys_dir]
```

---

## Encrypted archives

Mod archives written by tools are usually unencrypted (`OPEN`) and need nothing extra. For Rockstar-encrypted archives, click **Load keys** and choose a folder containing:

| File | Used for |
|---|---|
| `gtav_aes_key.dat` | AES archives (32-byte key) |
| `gtav_ng_key.dat` + `gtav_ng_decrypt_tables.dat` | NG archives |

Key files are **not** included and never will be; use your own.

---

## Where things are saved

Remembered setups and presets live in a small JSON file:

| OS | Path |
|---|---|
| macOS | `~/Library/Application Support/rpf2glb-ui/tunes.json` |
| Linux | `~/.config/rpf2glb-ui/tunes.json` |
| Windows | `%APPDATA%\rpf2glb-ui\tunes.json` |

RPF2GLB only **reads** archives; it never modifies your `.rpf` files or the game.

---

## How it works

```
dlc.rpf ─► RPF7 parser ─► nested .rpf ─► RSC7 resources (deflate, 0x5…/0x6… pointers)
                                             │
                     ┌───────────────────────┴───────────────────────┐
                  .yft (FragType)                                  .ytd (texture dictionary)
          skeleton · shaders · geometry · LODs                 BCn / RGBA → RGBA8
          physics children (wheels)                                    │
                     └──────────────┬──────────────────────────────────┘
                     scene (glTF space, parts, materials, paint, tuning)
                         │                               │
                three-d viewport                   .glb writer (gltf-json + PNG)
```

- **RPF7**: header, entry table, names, 512-byte block offsets, raw-deflate binaries. AES/NG decryption goes through a pluggable `Decryptor` trait.
- **RSC7**: page flags give the system and graphics segment sizes. A bounds-checked `VirtualReader` translates in-resource pointers, so malformed mods produce errors instead of crashes.
- **Coordinates**: RAGE `[x, y, z]` → glTF `[x, z, -y]`. UVs are kept as-is, because Direct3D and glTF share a top-left UV origin. A *Flip V* option exists for pipelines that need it.

---

## Project layout

```
src/
├─ main.rs          app entry (eframe, glow renderer)
├─ ui.rs            header, sidebars, inspector, presets/paint/tuning panels
├─ viewport.rs      three-d renderer inside an egui paint callback
├─ worker.rs        background thread + crossbeam channels
├─ tunes.rs         remembered setups and presets (JSON)
├─ icons.rs         Font Awesome icon font
└─ core/            UI-independent library (`rpf2glb`)
   ├─ rpf.rs        RPF7 archives, nested traversal, extraction
   ├─ crypto.rs     Decryptor trait, AES / NG
   ├─ rsc7.rs       resources + VirtualReader
   ├─ ytd.rs        texture dictionaries + surface decoding
   ├─ yft.rs        fragments, drawables, skeletons, geometry
   ├─ vehicle.rs    vehicle detection, scene building, tuning fit
   ├─ modkit.rs     carcols.meta mod kits
   ├─ paint.rs      carvariations.meta colours + stock palette
   ├─ scene.rs      shared scene model
   ├─ glb.rs        glTF 2.0 binary writer
   └─ testkit.rs    synthetic RPF / RSC7 / YTD / YFT builders for tests
tests/pipeline.rs   integration tests
examples/           make_demo_rpf, convert, make_icon, dump (debugging)
```

The core is a plain library crate, so you can use it from your own tools:

```rust
use std::sync::Arc;
use rpf2glb::{crypto::NoDecryptor, rpf::RpfFileSystem, vehicle::*, glb::*};

let fs = RpfFileSystem::open("dlc.rpf".as_ref(), Arc::new(NoDecryptor))?;
for v in detect_vehicles(&fs) {
    let scene = load_vehicle(&fs, &v, &LoadOptions::default())?;
    write_glb(format!("{}.glb", v.name).as_ref(), &scene, None, &ExportOptions::default())?;
}
```

---

## Building & testing

```sh
cargo build --release   # binary: target/release/RPF2GLB
cargo test              # unit + integration tests
```

The tests cover RPF7 parsing and nested traversal, AES-encrypted archives, RSC7 pointer translation (including malformed pointers), DXT decoding, `carcols` / `carvariations` parsing, preset storage, and an end-to-end synthetic DXT1 texture + mesh → `.glb` export that checks for an embedded `\x89PNG` in the BIN chunk.

**Stack:** `eframe` / `egui` 0.37 · `three-d` 0.19 · `glow` · `rfd` · `flate2` · `aes` / `ecb` · `bcndecode` + `bcdec_rs` · `image` · `glam` · `gltf-json` · `crossbeam-channel` · `serde`.

---

## Limitations

- **Shared game textures:** textures from the base game's `vehshare.ytd` aren't in mod archives, so those surfaces use stand-in colours.
- **Paint colours are approximate:** the stock palette lives in the base game. RPF2GLB's built-in table is close to the in-game colours, but not exact.
- **Second UV set not read:** overlays that use it (e.g. livery/sign decals) aren't drawn.
- **No rig or animation:** exports are static meshes, with no skin weights or bone animation.
- **Format support:** targets the GTA V PC (legacy / gen8) formats. Enhanced-edition (gen9) resources aren't supported yet.
- **Batch export** uses stock parts and colour set #0.

---

## License

- RPF2GLB source code: **MIT**, © 2026 John Mark Navarro; see [`LICENSE`](LICENSE).
- Bundled icon font: [Font Awesome Free](https://fontawesome.com) (Solid), **SIL OFL 1.1**; see `assets/fonts/LICENSE-FontAwesome.txt`.

RPF2GLB is an unofficial fan tool and is not affiliated with or endorsed by Rockstar Games or Take-Two Interactive. *Grand Theft Auto* is a trademark of its owners. Only use it with content you have the right to use.

## Optimized export for three.js / web games

Click the arrow next to **Export .glb** and pick an optimized preset:

| Preset | Mesh | Textures | Typical result (R34) |
|---|---|---|---|
| Export .glb | lossless | PNG | 8.4 MB, 176k tris |
| Optimized · Web | removes only triangles that move the surface < 0.5 mm | WebP q90, ≤ 2048 px | 2.3 MB, 154k tris |
| Optimized · Lite | ≤ 1.5 mm | WebP q82, ≤ 1024 px | 1.8 MB, 107k tris |

The optimizer is careful with vehicles. The error budget is in millimetres, so small details
like pedals, knobs and dials keep their shape even when GTA has merged them into a car-sized
chassis part. Borders are locked, so panel gaps and window frames never crack, and normals and
UVs count towards the error. Glass, alpha-blended parts and parts under 300 triangles are never
simplified. Files use `KHR_mesh_quantization`, `EXT_meshopt_compression` and `EXT_texture_webp`.

```js
import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';
import { MeshoptDecoder } from 'three/addons/libs/meshopt_decoder.module.js';

const gltf = await new GLTFLoader().setMeshoptDecoder(MeshoptDecoder).loadAsync('adder.web.glb');
scene.add(gltf.scene);

// Doors, bonnet, boot and wheels pivot on their real hinges/axles:
gltf.scene.getObjectByName('wheel_lf').rotation.y = 0.4;   // steer
// …and ready-made clips: WheelsSpin (loop), DoorsOpen, HoodOpen, TrunkOpen
const mixer = new THREE.AnimationMixer(gltf.scene);
const door = mixer.clipAction(THREE.AnimationClip.findByName(gltf.animations, 'DoorsOpen'));
door.setLoop(THREE.LoopOnce).clampWhenFinished = true;
door.play();   // call mixer.update(dt) every frame
```
