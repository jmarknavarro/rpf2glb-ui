<p align="center">
  <img src="assets/icon.png" width="128" alt="RPF2GLB icon" />
</p>

<h1 align="center">RPF2GLB</h1>

<p align="center"><i>A GTA V dlc.rpf to .glb exporter and viewer for vehicles, weapons and peds. Native app for Windows and macOS.</i></p>

RPF2GLB opens a `dlc.rpf`, shows the car in a live 3D viewport with its real textures, and exports a clean `.glb` you can use in Blender, Three.js or any glTF 2.0 app. You can fit tuning parts, pick a paint, hide parts, and export one car or the whole archive. It also has optimized presets for web games. It's written in native Rust and doesn't need OpenIV or a game install.

<p align="center"><img src="docs/screenshot.png" width="700" alt="RPF2GLB screenshot" /></p>

## Download

**Get the latest version from the [Releases](../../releases) page.** Builds are available for macOS (`.app`) and Windows (`.exe`).

## Build

- Install Rust from [rustup.rs](https://rustup.rs) and clone this repo.
- Run `cargo run --release`, then drag a `.rpf` onto the window.
- Package it with `scripts/bundle-macos.sh` (macOS app) or `scripts/build-windows.sh` (Windows exe).

Note: Rockstar-encrypted archives need your own key files (**Load keys** in the app). Mod archives usually don't. See [docs/DETAILS.md](docs/DETAILS.md) for the full feature list, headless conversion, and the library API.

## License

Copyright © 2026 John Mark Navarro. Released under the [MIT License](LICENSE).

RPF2GLB is an unofficial fan tool. It isn't affiliated with Rockstar Games or Take-Two Interactive.
