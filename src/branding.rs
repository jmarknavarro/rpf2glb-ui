//! App icon: the gradient ring on a dark rounded square, rendered procedurally so there are
//! no binary assets to keep in sync.

fn lerp(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// Same stops and direction as the header logo: violet at 12 o'clock, then clockwise
/// through pink and coral to orange.
fn ring_color(t: f32) -> [f32; 3] {
    const STOPS: [[f32; 3]; 4] = [[139.0, 92.0, 246.0], [236.0, 72.0, 153.0], [244.0, 63.0, 94.0], [251.0, 146.0, 60.0]];
    let x = t.clamp(0.0, 1.0) * 3.0;
    let i = (x.floor() as usize).min(2);
    lerp(STOPS[i], STOPS[i + 1], x - i as f32)
}

/// Signed distance to a rounded square of half-size `h` and corner radius `r` centred at 0.
fn rounded_box(px: f32, py: f32, h: f32, r: f32) -> f32 {
    let qx = px.abs() - (h - r);
    let qy = py.abs() - (h - r);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - r
}

/// RGBA8 pixels of the app icon at `size`×`size` (macOS icon-grid proportions).
pub fn app_icon_rgba(size: u32) -> Vec<u8> {
    let s = size as f32;
    let c = s * 0.5;
    let half = s * 0.41; // ~824/1024 content area
    let corner = s * 0.185;
    let ring_r = s * 0.235;
    let ring_w = s * 0.075;
    let ss = 4; // supersampling per axis
    let mut out = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let mut acc = [0.0f32; 4];
            for sy in 0..ss {
                for sx in 0..ss {
                    let px = x as f32 + (sx as f32 + 0.5) / ss as f32 - c;
                    let py = y as f32 + (sy as f32 + 0.5) / ss as f32 - c;
                    if rounded_box(px, py, half, corner) > 0.0 {
                        continue;
                    }
                    // Tile: soft vertical charcoal gradient with a faint violet glow.
                    let v = (py / half + 1.0) * 0.5;
                    let mut col = lerp([26.0, 27.0, 34.0], [10.0, 11.0, 14.0], v);
                    let d = (px * px + py * py).sqrt();
                    let glow = (1.0 - ((d - ring_r).abs() / (s * 0.22))).max(0.0).powi(2) * 0.16;
                    col = lerp(col, [200.0, 70.0, 170.0], glow);
                    // Hairline border.
                    if rounded_box(px, py, half, corner) > -s * 0.006 {
                        col = lerp(col, [70.0, 72.0, 88.0], 0.8);
                    }
                    // Ring.
                    if (d - ring_r).abs() <= ring_w * 0.5 {
                        let ang = px.atan2(-py); // 0 at 12 o'clock, clockwise
                        let t = (ang / std::f32::consts::TAU).rem_euclid(1.0);
                        col = ring_color(t);
                    }
                    acc[0] += col[0];
                    acc[1] += col[1];
                    acc[2] += col[2];
                    acc[3] += 255.0;
                }
            }
            let n = (ss * ss) as f32;
            let a = acc[3] / n;
            let i = ((y * size + x) * 4) as usize;
            if a > 0.0 {
                // Un-premultiply: colour average over covered samples only.
                let cov = acc[3] / 255.0;
                out[i] = (acc[0] / cov).round() as u8;
                out[i + 1] = (acc[1] / cov).round() as u8;
                out[i + 2] = (acc[2] / cov).round() as u8;
                out[i + 3] = a.round() as u8;
            }
        }
    }
    out
}
