//! Writes the app icon to assets/icon.png (1024×1024): cargo run --release --example make_icon
fn main() {
    let size = 1024;
    let img = image::RgbaImage::from_raw(size, size, rpf2glb::branding::app_icon_rgba(size)).unwrap();
    std::fs::create_dir_all("assets").unwrap();
    img.save("assets/icon.png").unwrap();
    println!("wrote assets/icon.png");
}
