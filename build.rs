//! Windows builds: embed the app icon and version info into RPF2GLB.exe so Explorer, the
//! taskbar and file Properties show them. Other targets: nothing to do.
//!
//! Makes a multi-size .ico from assets/icon.png, writes a .rc and compiles it to a COFF object
//! with MinGW's `windres` (GNU target). If windres is missing the build still succeeds, just
//! without the icon.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.png");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if let Err(e) = embed_windows_resources() {
        println!("cargo:warning=Windows icon not embedded: {e}");
    }
}

fn embed_windows_resources() -> Result<(), String> {
    let out = PathBuf::from(std::env::var("OUT_DIR").map_err(|e| e.to_string())?);
    let ico = out.join("RPF2GLB.ico");
    write_ico(Path::new("assets/icon.png"), &ico)?;

    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
    let mut nums: Vec<u32> = version.split(|c: char| !c.is_ascii_digit()).filter_map(|s| s.parse().ok()).take(3).collect();
    nums.resize(4, 0);
    let commas = nums.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    let rc = out.join("RPF2GLB.rc");
    let rc_text = format!(
        r#"1 ICON "{ico}"
1 VERSIONINFO
FILEVERSION {commas}
PRODUCTVERSION {commas}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "John Mark Navarro"
      VALUE "FileDescription", "RPF2GLB - GTA V vehicle viewer and glTF exporter"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "RPF2GLB"
      VALUE "LegalCopyright", "(c) 2026 John Mark Navarro - MIT License"
      VALUE "OriginalFilename", "RPF2GLB.exe"
      VALUE "ProductName", "RPF2GLB"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        ico = ico.display().to_string().replace('\\', "/"),
    );
    std::fs::write(&rc, rc_text).map_err(|e| e.to_string())?;

    let windres = windres_for_target();
    let obj = out.join("RPF2GLB_res.o");
    let status = Command::new(&windres)
        .arg("--input")
        .arg(&rc)
        .arg("--output")
        .arg(&obj)
        .args(["--output-format=coff"])
        .status()
        .map_err(|e| format!("could not run {windres}: {e}"))?;
    if !status.success() {
        return Err(format!("{windres} failed ({status})"));
    }
    // Only the app binary gets the icon (examples/tests stay plain).
    println!("cargo:rustc-link-arg-bin=RPF2GLB={}", obj.display());
    Ok(())
}

fn windres_for_target() -> String {
    if let Ok(w) = std::env::var("WINDRES") {
        return w;
    }
    let target = std::env::var("TARGET").unwrap_or_default();
    let host = std::env::var("HOST").unwrap_or_default();
    if target == host {
        "windres".into()
    } else {
        let arch = target.split('-').next().unwrap_or("x86_64");
        format!("{arch}-w64-mingw32-windres")
    }
}

/// Multi-resolution .ico with PNG-compressed entries (supported since Windows Vista).
fn write_ico(src: &Path, dst: &Path) -> Result<(), String> {
    let img = image::open(src).map_err(|e| format!("{}: {e}", src.display()))?.to_rgba8();
    let sizes = [16u32, 24, 32, 48, 64, 128, 256];
    let mut pngs = Vec::new();
    for s in sizes {
        let resized = image::imageops::resize(&img, s, s, image::imageops::FilterType::Lanczos3);
        let mut buf = std::io::Cursor::new(Vec::new());
        resized.write_to(&mut buf, image::ImageFormat::Png).map_err(|e| e.to_string())?;
        pngs.push((s, buf.into_inner()));
    }
    let mut f = Vec::new();
    f.extend_from_slice(&[0, 0, 1, 0]);
    f.extend_from_slice(&(pngs.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * pngs.len() as u32;
    for (s, data) in &pngs {
        let dim = if *s >= 256 { 0 } else { *s as u8 };
        f.extend_from_slice(&[dim, dim, 0, 0]);
        f.extend_from_slice(&1u16.to_le_bytes()); // planes
        f.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        f.extend_from_slice(&(data.len() as u32).to_le_bytes());
        f.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }
    for (_, data) in &pngs {
        f.extend_from_slice(data);
    }
    std::fs::File::create(dst).and_then(|mut o| o.write_all(&f)).map_err(|e| e.to_string())
}
