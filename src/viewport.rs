//! Interactive 3D viewport: three-d renders into eframe's glow context through an egui paint
//! callback. GPU objects live in a thread-local (they are not `Send`); the callback only
//! carries `Send + Sync` data (an `Arc<Scene>` plus camera/settings).

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use eframe::{egui, egui_glow};
use glow::HasContext;
use three_d::*;

use rpf2glb::paint::Paint;
use rpf2glb::scene::{composite_livery, AlphaMode, PaintSlot, Scene};

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum LightingPreset {
    Studio,
    Rim,
}

#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct RenderSettings {
    pub wireframe: bool,
    pub textures: bool,
    pub ground: bool,
    /// Light up emissive shaders (head/tail lights, dash).
    pub lamps: bool,
    /// Hover-to-inspect parts in the 3D view.
    pub inspect: bool,
    pub lighting: LightingPreset,
    /// Environment (reflection) intensity.
    pub ambient: f32,
    /// Shadow-casting key light.
    pub key: f32,
    /// Rim strip intensity (Rim preset).
    pub rim: f32,
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self { wireframe: false, textures: true, ground: true, lamps: false, inspect: true, lighting: LightingPreset::Studio, ambient: 1.0, key: 1.6, rim: 1.0 }
    }
}

#[derive(Clone, Copy)]
pub struct OrbitCamera {
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub target: glam::Vec3,
    pub fov_deg: f32,
    pub radius: f32,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self { yaw: 2.4, pitch: 0.28, distance: 8.0, target: glam::Vec3::ZERO, fov_deg: 40.0, radius: 3.0 }
    }
}

impl OrbitCamera {
    /// Unit vector from the pivot to the eye.
    fn offset(&self) -> glam::Vec3 {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        glam::Vec3::new(cp * sy, sp, cp * cy)
    }

    fn eye(&self) -> glam::Vec3 {
        self.target + self.offset() * self.distance
    }

    /// Frame the given bounds with a front-three-quarter view.
    pub fn frame(&mut self, bounds: Option<([f32; 3], [f32; 3])>) {
        let (min, max) = bounds.map(|(a, b)| (glam::Vec3::from(a), glam::Vec3::from(b))).unwrap_or((glam::Vec3::splat(-2.0), glam::Vec3::splat(2.0)));
        let radius = ((max - min).length() * 0.5).max(0.1);
        *self = OrbitCamera {
            target: (min + max) * 0.5,
            radius,
            distance: radius / (self.fov_deg.to_radians() * 0.5).sin() * 0.95,
            ..OrbitCamera::default()
        };
    }

    fn pan(&mut self, dx: f32, dy: f32) {
        let fwd = (self.target - self.eye()).normalize_or_zero();
        let right = fwd.cross(glam::Vec3::Y).normalize_or_zero();
        let up = right.cross(fwd);
        self.target += (-right * dx + up * dy) * self.distance;
    }

    fn zoom(&mut self, factor: f32) {
        self.distance = (self.distance * factor).clamp(self.radius * 0.05, self.radius * 40.0);
    }

    /// Ease `self` toward `goal`. Returns true while still moving.
    fn approach(&mut self, goal: &OrbitCamera, dt: f32, rate: f32) -> bool {
        let k = 1.0 - (-rate * dt).exp();
        self.yaw += (goal.yaw - self.yaw) * k;
        self.pitch += (goal.pitch - self.pitch) * k;
        // Zoom in log space so it feels even at every distance.
        self.distance = (self.distance.ln() + (goal.distance.ln() - self.distance.ln()) * k).exp();
        self.target += (goal.target - self.target) * k;
        self.radius = goal.radius;
        let moving = (goal.yaw - self.yaw).abs() > 1e-4
            || (goal.pitch - self.pitch).abs() > 1e-4
            || (goal.distance / self.distance - 1.0).abs() > 1e-4
            || (goal.target - self.target).length() > self.radius * 1e-4;
        if !moving {
            *self = *goal;
        }
        moving
    }
}

/// Set by the renderer while a part-swap animation is playing (UI keeps repainting).
static SWAP_ANIMATING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Per-frame data handed to the paint callback.
#[derive(Clone)]
struct FrameParams {
    generation: u64,
    scene: Option<Arc<Scene>>,
    visible: Arc<Vec<bool>>,
    eye: glam::Vec3,
    target: glam::Vec3,
    fov_deg: f32,
    near: f32,
    far: f32,
    ground_y: f32,
    ground_size: f32,
    settings: RenderSettings,
    paint: [Paint; 2],
    highlight: Arc<Vec<usize>>,
    time: f32,
    /// Start time of a tuning-part swap animation (remove old, install new).
    swap_start: Option<f32>,
}

/// What happened in the viewport this frame.
#[derive(Default)]
pub struct ViewportEvents {
    /// The empty-state drop zone was clicked.
    pub zone_clicked: bool,
    /// A part was clicked in the 3D view (reveal it in the Parts list).
    pub part_clicked: Option<usize>,
}

#[derive(Default)]
pub struct Viewport3d {
    /// Rendered camera; eases toward `goal` every frame.
    pub camera: OrbitCamera,
    /// Where input wants the camera to be.
    goal: OrbitCamera,
    /// Orbit momentum after a flick (radians/second).
    spin: egui::Vec2,
    pub settings: RenderSettings,
    /// Live body paint `[primary, secondary]`, applied without re-uploading meshes.
    pub paint: [Paint; 2],
    /// Part indices to pulse-highlight (hovered in the Parts list).
    pub highlight: Vec<usize>,
    /// Part under the mouse in the 3D view.
    pub hovered: Option<usize>,
    /// Per-part bounding boxes (glTF space) for fast picking.
    part_bounds: Vec<Option<([f32; 3], [f32; 3])>>,
    /// Whole-scene bounds, cached: walking every vertex each frame is costly on 700k+ tri cars.
    scene_bounds: Option<([f32; 3], [f32; 3])>,
    /// Camera still gliding/coasting/zooming this frame (hover picking waits until it settles).
    camera_moving: bool,
    /// (pointer, eye, generation) of the last pick, to skip redundant ray casts.
    pick_key: Option<(egui::Pos2, [f32; 3], u64, usize)>,
    /// Vertex sample used to frame the car's on-screen silhouette.
    frame_points: Vec<glam::Vec3>,
    /// Keep re-framing on viewport resize until the user moves the camera.
    auto_frame: bool,
    /// Frame instantly (new vehicle) instead of gliding.
    snap_frame: bool,
    /// Viewport rect the current framing was computed for.
    framed_rect: Option<egui::Rect>,
    /// (part, time) the hover label started showing, for its fade-in.
    hover_since: Option<(usize, f64)>,
    /// Space is held: free-move mode.
    free_move: bool,
    /// The next scene change is a part swap on the same vehicle.
    pending_swap: bool,
    swap_start: Option<f32>,
    /// A vehicle is loading (set by the UI): hide the empty-state drop zone.
    pub loading: bool,
    scene: Option<Arc<Scene>>,
    generation: u64,
}


impl Viewport3d {
    pub fn set_scene(&mut self, scene: Option<Arc<Scene>>, reframe: bool) {
        // Same car reloaded without reframing = tuning/LOD/texture change; the renderer
        // animates only if part groups actually changed.
        self.pending_swap = !reframe && matches!((&self.scene, &scene), (Some(a), Some(b)) if a.name == b.name && !Arc::ptr_eq(a, b));
        if reframe {
            // New vehicle: frame instantly (no fly-in from the previous car).
            self.goal.frame(scene.as_ref().and_then(|s| s.bounds()));
            self.camera = self.goal;
            self.spin = egui::Vec2::ZERO;
            self.auto_frame = true;
            self.snap_frame = true;
            self.framed_rect = None;
            self.swap_start = None;
        }
        // ~4k evenly strided vertices: enough for a tight silhouette fit, cheap to project.
        self.frame_points = scene
            .as_ref()
            .map(|s| {
                let total: usize = s.parts.iter().map(|p| p.positions.len()).sum();
                let stride = (total / 4000).max(1);
                s.parts.iter().flat_map(|p| p.positions.iter().step_by(stride)).map(|p| glam::Vec3::from(*p)).collect()
            })
            .unwrap_or_default();
        self.part_bounds = scene.as_ref().map(|s| s.parts.iter().map(|p| p.bounds()).collect()).unwrap_or_default();
        self.scene_bounds = rpf2glb::scene::bounds_of(self.part_bounds.iter().flatten().flat_map(|(a, b)| [a, b]));
        self.hovered = None;
        self.pick_key = None;
        self.scene = scene;
        self.generation += 1;
    }

    /// World-space ray through a screen position in `rect`.
    fn ray(&self, rect: egui::Rect, pos: egui::Pos2) -> (glam::Vec3, glam::Vec3) {
        let c = &self.camera;
        let eye = c.eye();
        let fwd = (c.target - eye).normalize_or_zero();
        let right = fwd.cross(glam::Vec3::Y).normalize_or_zero();
        let up = right.cross(fwd);
        let x = (pos.x - rect.left()) / rect.width() * 2.0 - 1.0;
        let y = 1.0 - (pos.y - rect.top()) / rect.height() * 2.0;
        let t = (c.fov_deg.to_radians() * 0.5).tan();
        let aspect = rect.width() / rect.height().max(1.0);
        (eye, (fwd + right * (x * t * aspect) + up * (y * t)).normalize())
    }

    /// Nearest visible part hit by the ray (Möller–Trumbore, AABB-culled).
    fn pick(&self, origin: glam::Vec3, dir: glam::Vec3, visible: &[bool]) -> Option<usize> {
        let scene = self.scene.as_ref()?;
        let inv = glam::Vec3::new(1.0 / dir.x, 1.0 / dir.y, 1.0 / dir.z);
        let mut best: Option<(f32, usize)> = None;
        for (pi, part) in scene.parts.iter().enumerate() {
            if !visible.get(pi).copied().unwrap_or(true) {
                continue;
            }
            let Some((mn, mx)) = self.part_bounds.get(pi).copied().flatten() else { continue };
            // Slab test.
            let t1 = (glam::Vec3::from(mn) - origin) * inv;
            let t2 = (glam::Vec3::from(mx) - origin) * inv;
            let tmin = t1.min(t2).max_element();
            let tmax = t1.max(t2).min_element();
            if tmax < tmin.max(0.0) || best.is_some_and(|(bd, _)| tmin > bd) {
                continue;
            }
            for tri in part.indices.chunks_exact(3) {
                let a = glam::Vec3::from(part.positions[tri[0] as usize]);
                let b = glam::Vec3::from(part.positions[tri[1] as usize]);
                let c = glam::Vec3::from(part.positions[tri[2] as usize]);
                let e1 = b - a;
                let e2 = c - a;
                let pv = dir.cross(e2);
                let det = e1.dot(pv);
                if det.abs() < 1e-9 {
                    continue;
                }
                let id = 1.0 / det;
                let tv = origin - a;
                let u = tv.dot(pv) * id;
                if !(0.0..=1.0).contains(&u) {
                    continue;
                }
                let qv = tv.cross(e1);
                let v = dir.dot(qv) * id;
                if v < 0.0 || u + v > 1.0 {
                    continue;
                }
                let t = e2.dot(qv) * id;
                if t > 1e-4 && best.is_none_or(|(bd, _)| t < bd) {
                    best = Some((t, pi));
                }
            }
        }
        best.map(|(_, i)| i)
    }

    /// Glide back to the framed view.
    pub fn reset_camera(&mut self) {
        self.goal.frame(self.scene_bounds);
        self.spin = egui::Vec2::ZERO;
        self.auto_frame = true;
        self.framed_rect = None;
    }

    /// Adjust the goal camera (keeping its angle) so the car's projected silhouette is centred
    /// in, and fills, the free area of `rect` (excluding the floating toolbar and the label).
    fn fit_to_view(&mut self, rect: egui::Rect) {
        if self.frame_points.is_empty() || rect.width() < 50.0 || rect.height() < 50.0 {
            return;
        }
        // Safe area inside the viewport, in pixels relative to rect.
        let safe = egui::Rect::from_min_max(rect.min + egui::vec2(36.0, 76.0), rect.max - egui::vec2(36.0, 96.0));
        let to_ndc_x = |x: f32| (x - rect.left()) / rect.width() * 2.0 - 1.0;
        let to_ndc_y = |y: f32| 1.0 - (y - rect.top()) / rect.height() * 2.0;
        let (sx0, sx1, sy0, sy1) = (to_ndc_x(safe.left()), to_ndc_x(safe.right()), to_ndc_y(safe.bottom()), to_ndc_y(safe.top()));
        let aspect = rect.width() / rect.height();
        let t = (self.goal.fov_deg.to_radians() * 0.5).tan();
        for _ in 0..8 {
            let g = &self.goal;
            let eye = g.eye();
            let fwd = (g.target - eye).normalize_or_zero();
            let right = fwd.cross(glam::Vec3::Y).normalize_or_zero();
            let up = right.cross(fwd);
            let (mut x0, mut x1, mut y0, mut y1) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
            for p in &self.frame_points {
                let v = *p - eye;
                let z = v.dot(fwd).max(1e-3);
                let x = v.dot(right) / (z * t * aspect);
                let y = v.dot(up) / (z * t);
                x0 = x0.min(x);
                x1 = x1.max(x);
                y0 = y0.min(y);
                y1 = y1.max(y);
            }
            // Recentre: shift the aim point so the silhouette centre lands on the safe-area centre.
            let d = g.distance;
            let dx = (x0 + x1) * 0.5 - (sx0 + sx1) * 0.5;
            let dy = (y0 + y1) * 0.5 - (sy0 + sy1) * 0.5;
            let target = g.target + right * (dx * d * t * aspect) + up * (dy * d * t);
            // Rescale distance so the silhouette fits (approximately linear in distance).
            let fit = ((x1 - x0) / (sx1 - sx0)).max((y1 - y0) / (sy1 - sy0)) / 0.9; // 10% breathing room
            let g = &mut self.goal;
            g.target = target;
            g.distance = (g.distance * (0.5 + 0.5 * fit.clamp(0.2, 5.0))).clamp(g.radius * 0.3, g.radius * 40.0);
        }
    }

    /// Mouse, trackpad and keyboard input -> goal camera, then ease the real camera toward it.
    fn update_camera(&mut self, ui: &egui::Ui, response: &egui::Response) {
        let dt = ui.input(|i| i.stable_dt).clamp(1.0 / 240.0, 1.0 / 20.0);
        let g = &mut self.goal;

        // Space held over the viewport: hand tool. Dragging slides the view 1:1 with the
        // cursor (the grabbed point stays under the mouse); arrows slide it too.
        let typing = ui.ctx().egui_wants_keyboard_input();
        let space = !typing && (response.hovered() || response.dragged()) && ui.input(|i| i.key_down(egui::Key::Space));
        self.free_move = space;
        if space {
            // Don't let Space "click" a focused button while it's used as a modifier.
            ui.ctx().input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Space));
            self.spin = egui::Vec2::ZERO;
            // World units per screen pixel at the pivot's depth.
            let per_px = 2.0 * (g.fov_deg.to_radians() * 0.5).tan() / response.rect.height().max(1.0);
            let d = response.drag_delta();
            if response.dragged() && d != egui::Vec2::ZERO {
                g.pan(d.x * per_px, d.y * per_px);
                // Move the rendered camera by the same amount so the grab feels exact (no lag).
                self.camera.pan(d.x * per_px, d.y * per_px);
                self.auto_frame = false;
            }
            let scroll = ui.input(|i| i.smooth_scroll_delta.y + (i.zoom_delta() - 1.0) * 200.0);
            if scroll != 0.0 {
                g.zoom((-scroll * 0.0015).exp());
                self.auto_frame = false;
            }
            let (l, r, u, dn) = ui.input(|i| (i.key_down(egui::Key::ArrowLeft), i.key_down(egui::Key::ArrowRight), i.key_down(egui::Key::ArrowUp), i.key_down(egui::Key::ArrowDown)));
            let x = (r as i32 - l as i32) as f32;
            let y = (u as i32 - dn as i32) as f32;
            if x != 0.0 || y != 0.0 {
                g.pan(-x * 0.9 * dt, y * 0.9 * dt);
                self.auto_frame = false;
            }
        } else {
            // Drag: left orbits, right/middle/shift pans.
            let d = response.drag_delta();
            let (primary, secondary, middle, shift) = ui.input(|i| {
                (i.pointer.button_down(egui::PointerButton::Primary), i.pointer.button_down(egui::PointerButton::Secondary), i.pointer.button_down(egui::PointerButton::Middle), i.modifiers.shift)
            });
            let orbiting = response.dragged() && primary && !shift && !secondary && !middle;
            if response.dragged() && d != egui::Vec2::ZERO {
                self.auto_frame = false;
            }
            if orbiting {
                let delta = egui::vec2(-d.x, d.y) * 0.008;
                g.yaw += delta.x;
                g.pitch = (g.pitch + delta.y).clamp(-1.5, 1.5);
                // Remember flick speed for momentum (smoothed).
                self.spin = self.spin * 0.6 + (delta / dt) * 0.4;
            } else if response.dragged() {
                g.pan(d.x * 0.0016, d.y * 0.0016);
                self.spin = egui::Vec2::ZERO;
            } else if self.spin.length() > 0.02 {
                // Coast after release, decaying smoothly.
                g.yaw += self.spin.x * dt;
                g.pitch = (g.pitch + self.spin.y * dt).clamp(-1.5, 1.5);
                self.spin *= (-4.5 * dt).exp();
            } else {
                self.spin = egui::Vec2::ZERO;
            }
            if response.drag_stopped() && self.spin.length() < 0.3 {
                self.spin = egui::Vec2::ZERO; // slow release: no drift
            }

            // Scroll / pinch zoom.
            if response.hovered() {
                let scroll = ui.input(|i| i.smooth_scroll_delta.y + (i.zoom_delta() - 1.0) * 200.0);
                if scroll != 0.0 {
                    g.zoom((-scroll * 0.0015).exp());
                    self.auto_frame = false;
                }
            }

            // Keyboard: arrows orbit, Shift+arrows pan, +/- zoom (ignored while typing).
            if !ui.ctx().egui_wants_keyboard_input() {
                let (l, r, u, dn, plus, minus, kshift) = ui.input(|i| {
                    (
                        i.key_down(egui::Key::ArrowLeft),
                        i.key_down(egui::Key::ArrowRight),
                        i.key_down(egui::Key::ArrowUp),
                        i.key_down(egui::Key::ArrowDown),
                        i.key_down(egui::Key::Equals) || i.key_down(egui::Key::Plus),
                        i.key_down(egui::Key::Minus),
                        i.modifiers.shift,
                    )
                });
                let x = (r as i32 - l as i32) as f32;
                let y = (u as i32 - dn as i32) as f32;
                if x != 0.0 || y != 0.0 || plus != minus {
                    self.auto_frame = false;
                }
                if x != 0.0 || y != 0.0 {
                    self.spin = egui::Vec2::ZERO;
                    if kshift {
                        g.pan(-x * 0.9 * dt, y * 0.9 * dt);
                    } else {
                        g.yaw -= x * 1.7 * dt;
                        g.pitch = (g.pitch + y * 1.2 * dt).clamp(-1.5, 1.5);
                    }
                }
                if plus != minus {
                    g.zoom(if plus { (-1.6 * dt).exp() } else { (1.6 * dt).exp() });
                }
            }

        }

        // Ease toward the goal; keep repainting until settled.
        let goal = self.goal;
        self.camera_moving = self.camera.approach(&goal, dt, 16.0) || self.spin != egui::Vec2::ZERO;
        if self.camera_moving {
            ui.ctx().request_repaint();
        }
    }

    /// Draw the viewport and report clicks.
    pub fn show(&mut self, ui: &mut egui::Ui, visible: &[bool]) -> ViewportEvents {
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
        self.update_camera(ui, &response);
        // Screen-space framing: on new scene / reset, and again whenever the viewport resizes
        // (e.g. a sidebar opens) until the user takes control of the camera.
        let resized = self.framed_rect.is_none_or(|r| (r.size() - rect.size()).length() > 1.0 || (r.min - rect.min).length() > 1.0);
        if self.auto_frame && resized && self.scene.is_some() {
            self.fit_to_view(rect);
            if self.snap_frame {
                self.camera = self.goal;
                self.snap_frame = false;
            }
            self.framed_rect = Some(rect);
            ui.ctx().request_repaint();
        }
        let mut events = ViewportEvents::default();

        // 3D hover picking: a CPU ray cast over every triangle, so it only runs once the camera
        // has settled (not while dragging, coasting, gliding or zooming) and the pointer moved.
        if !self.settings.inspect || self.free_move {
            self.hovered = None;
            self.pick_key = None;
        } else if self.camera_moving || response.dragged() {
            self.hovered = None;
        } else if self.scene.is_some() && response.hovered() {
            if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
                let eye = self.camera.eye().to_array();
                let key = (pos, eye, self.generation, visible.iter().filter(|v| **v).count());
                if self.pick_key != Some(key) {
                    let (o, d) = self.ray(rect, pos);
                    self.hovered = self.pick(o, d, visible);
                    self.pick_key = Some(key);
                }
            }
        } else if !response.hovered() {
            self.hovered = None;
            self.pick_key = None;
        }
        if response.double_clicked() {
            self.reset_camera();
        } else if response.clicked() {
            events.part_clicked = self.hovered;
        }
        // Pulse every part in the hovered part's group.
        let mut highlight = self.highlight.clone();
        if let (Some(h), Some(scene)) = (self.hovered, &self.scene) {
            let group = &scene.parts[h].group;
            highlight.extend(scene.parts.iter().enumerate().filter(|(_, p)| &p.group == group).map(|(i, _)| i));
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        let now_f = ui.input(|i| i.time) as f32;
        if self.pending_swap {
            self.swap_start = Some(now_f);
            self.pending_swap = false;
        }
        if let Some(t0) = self.swap_start {
            // The renderer starts the timeline after its rebuild, so keep repainting while it runs.
            if now_f - t0 < 1.6 || SWAP_ANIMATING.load(std::sync::atomic::Ordering::Relaxed) {
                ui.ctx().request_repaint();
            } else {
                self.swap_start = None;
            }
        }
        let bounds = self.scene_bounds;
        let (ground_y, ground_size) = bounds.map(|(mn, _)| (mn[1] - 0.005, self.camera.radius * 6.0)).unwrap_or((0.0, 10.0));
        let params = FrameParams {
            generation: self.generation,
            scene: self.scene.clone(),
            visible: Arc::new(visible.to_vec()),
            eye: self.camera.eye(),
            target: self.camera.target,
            fov_deg: self.camera.fov_deg,
            near: (self.camera.distance * 0.01).max(0.005),
            far: self.camera.distance * 20.0 + self.camera.radius * 10.0,
            ground_y,
            ground_size,
            settings: self.settings,
            paint: self.paint,
            highlight: Arc::new(highlight.clone()),
            time: ui.input(|i| i.time) as f32,
            swap_start: self.swap_start,
        };
        if !highlight.is_empty() {
            ui.ctx().request_repaint(); // keep the pulse animating
        }
        let callback = egui_glow::CallbackFn::new(move |info, painter| {
            GPU.with(|cell| {
                let mut slot = cell.borrow_mut();
                if slot.is_none() {
                    match Context::from_gl_context(painter.gl().clone()) {
                        Ok(ctx) => *slot = Some(GpuState::new(ctx)),
                        Err(e) => {
                            eprintln!("three-d context error: {e:?}");
                            return;
                        }
                    }
                }
                if let Some(state) = slot.as_mut() {
                    state.render(&info, painter, &params);
                }
            });
        });
        // Midnight backdrop (the 3D pass only clears depth, so this shows through).
        let mut bg = egui::Mesh::default();
        let stops = [(0.0, egui::Color32::from_rgb(20, 21, 27)), (0.65, egui::Color32::from_rgb(16, 17, 21)), (1.0, egui::Color32::from_rgb(13, 14, 17))];
        for (i, (t, c)) in stops.iter().enumerate() {
            let y = rect.top() + rect.height() * t;
            bg.colored_vertex(egui::pos2(rect.left(), y), *c);
            bg.colored_vertex(egui::pos2(rect.right(), y), *c);
            if i > 0 {
                let b = i as u32 * 2;
                bg.add_triangle(b - 2, b - 1, b);
                bg.add_triangle(b - 1, b + 1, b);
            }
        }
        ui.painter().add(egui::Shape::mesh(bg));
        ui.painter().add(egui::PaintCallback { rect, callback: Arc::new(callback) });

        // Hover label near the cursor (fades + slides in when the hovered part changes).
        let now = ui.input(|i| i.time);
        match (self.hovered, self.hover_since) {
            (Some(h), Some((p, _))) if p == h => {}
            (Some(h), _) => self.hover_since = Some((h, now)),
            (None, _) => self.hover_since = None,
        }
        let label_t = self.hover_since.map(|(_, t0)| (((now - t0) / 0.14) as f32).clamp(0.0, 1.0)).unwrap_or(0.0);
        let label_t = 1.0 - (1.0 - label_t).powi(3);
        if label_t < 1.0 && self.hovered.is_some() {
            ui.ctx().request_repaint();
        }
        if let (Some(h), Some(scene), Some(pos)) = (self.hovered, &self.scene, ui.input(|i| i.pointer.hover_pos())) {
            let part = &scene.parts[h];
            let tris: usize = scene.parts.iter().filter(|p| p.group == part.group).map(|p| p.triangle_count()).sum();
            let p = ui.painter();
            let title = p.layout_no_wrap(part.group.clone(), egui::FontId::proportional(13.0), egui::Color32::WHITE);
            let sub = p.layout_no_wrap(format!("{} · {} tris · click to find in Parts", part.category.label(), tris), egui::FontId::proportional(11.0), egui::Color32::from_rgb(140, 143, 156));
            let size = egui::vec2(title.size().x.max(sub.size().x) + 20.0, title.size().y + sub.size().y + 14.0);
            let mut at = pos + egui::vec2(16.0, 16.0);
            if at.x + size.x > rect.right() - 8.0 {
                at.x = pos.x - 16.0 - size.x;
            }
            if at.y + size.y > rect.bottom() - 8.0 {
                at.y = pos.y - 16.0 - size.y;
            }
            let r = egui::Rect::from_min_size(at + egui::vec2(0.0, (1.0 - label_t) * 6.0), size);
            let a = label_t;
            p.rect(r, 10.0, egui::Color32::from_rgba_unmultiplied(17, 18, 22, (235.0 * a) as u8), egui::Stroke::new(1.0, egui::Color32::from_rgb(110, 80, 190).gamma_multiply(a)), egui::StrokeKind::Inside);
            p.rect_filled(egui::Rect::from_min_size(r.min + egui::vec2(0.0, 8.0), egui::vec2(3.0, (size.y - 16.0) * a)), 2.0, egui::Color32::from_rgb(167, 139, 250).gamma_multiply(a));
            let ty = r.top() + 7.0;
            p.galley_with_override_text_color(egui::pos2(r.left() + 11.0, ty), title.clone(), egui::Color32::WHITE.gamma_multiply(a));
            p.galley_with_override_text_color(egui::pos2(r.left() + 11.0, ty + title.size().y + 1.0), sub, egui::Color32::from_rgb(140, 143, 156).gamma_multiply(a));
        }

        // Free-move hint + cursor.
        let fm = ui.ctx().animate_bool_with_time(egui::Id::unique("free_move_hint"), self.free_move && self.scene.is_some(), 0.15);
        if self.free_move && self.scene.is_some() {
            ui.ctx().set_cursor_icon(if response.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::AllScroll });
        }
        if fm > 0.01 {
            let p = ui.painter();
            let text = "Move  ·  drag to slide the view  ·  arrows to nudge";
            let g = p.layout_no_wrap(text.into(), egui::FontId::proportional(12.5), egui::Color32::WHITE);
            let size = egui::vec2(g.size().x + 44.0, 32.0);
            let r = egui::Rect::from_center_size(egui::pos2(rect.center().x, rect.top() + 84.0 - (1.0 - fm) * 8.0), size);
            p.rect(r, 16.0, egui::Color32::from_rgba_unmultiplied(17, 18, 22, (225.0 * fm) as u8), egui::Stroke::new(1.0, egui::Color32::from_rgb(110, 80, 190).gamma_multiply(fm)), egui::StrokeKind::Inside);
            p.text(egui::pos2(r.left() + 18.0, r.center().y), egui::Align2::CENTER_CENTER, crate::icons::ARROWS_MOVE, egui::FontId::proportional(12.5), egui::Color32::from_rgb(200, 180, 255).gamma_multiply(fm));
            p.galley_with_override_text_color(egui::pos2(r.left() + 32.0, r.center().y - g.size().y * 0.5), g, egui::Color32::WHITE.gamma_multiply(fm));
        }

        let mut zone_clicked = false;
        if self.scene.is_none() && !self.loading {
            let zone = rect.shrink(28.0);
            let hovered = response.hovered() && ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| zone.contains(p));
            if hovered {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            zone_clicked = response.clicked() && hovered;
            let p = ui.painter();
            let accent = egui::Color32::from_rgb(240, 82, 156);
            let (fill, border) = if hovered {
                (accent.gamma_multiply(0.05), egui::Stroke::new(1.5, accent))
            } else {
                (egui::Color32::from_white_alpha(3), egui::Stroke::new(1.5, egui::Color32::from_rgb(70, 72, 88)))
            };
            p.rect_filled(zone, 20.0, fill);
            crate::ui::dashed_rounded_rect(p, zone, 20.0, border);
            let c = zone.center();
            p.text(c - egui::vec2(0.0, 52.0), egui::Align2::CENTER_CENTER, crate::icons::CLOUD_UP, egui::FontId::proportional(if hovered { 50.0 } else { 46.0 }), accent);
            p.text(c + egui::vec2(0.0, 4.0), egui::Align2::CENTER_CENTER, "Drop a dlc.rpf or .glb here", egui::FontId::proportional(20.0), egui::Color32::WHITE);
            p.text(
                c + egui::vec2(0.0, 32.0),
                egui::Align2::CENTER_CENTER,
                "or click to browse",
                egui::FontId::proportional(13.5),
                if hovered { accent } else { egui::Color32::from_rgb(140, 143, 156) },
            );
            // Controls as small pills (bright key, dim action), wrapped into centred rows that
            // always fit inside the dashed zone.
            let hints = [("Drag / arrows", "orbit"), ("Right-drag / Shift+arrows", "pan"), ("Scroll / +−", "zoom"), ("Click a part", "find it in the list")];
            let (key_col, act_col) = (egui::Color32::from_rgb(186, 188, 200), egui::Color32::from_rgb(110, 113, 128));
            let font = egui::FontId::proportional(12.0);
            let pills: Vec<(std::sync::Arc<egui::Galley>, std::sync::Arc<egui::Galley>, f32)> = hints
                .iter()
                .map(|(k, a)| {
                    let kg = p.layout_no_wrap((*k).into(), font.clone(), key_col);
                    let ag = p.layout_no_wrap((*a).into(), font.clone(), act_col);
                    let w = kg.size().x + 6.0 + ag.size().x + 20.0;
                    (kg, ag, w)
                })
                .collect();
            let (gap, pill_h, row_gap) = (8.0, 24.0, 8.0);
            let max_w = (zone.width() - 48.0).max(120.0);
            let mut rows: Vec<Vec<usize>> = vec![Vec::new()];
            let mut row_w = 0.0;
            for (i, pill) in pills.iter().enumerate() {
                let add = if rows.last().unwrap().is_empty() { pill.2 } else { gap + pill.2 };
                if row_w + add > max_w && !rows.last().unwrap().is_empty() {
                    rows.push(Vec::new());
                    row_w = pill.2;
                } else {
                    row_w += add;
                }
                rows.last_mut().unwrap().push(i);
            }
            let mut y = c.y + 64.0;
            for row in &rows {
                let w: f32 = row.iter().map(|&i| pills[i].2).sum::<f32>() + gap * (row.len() as f32 - 1.0);
                let mut x = c.x - w / 2.0;
                for &i in row {
                    let (kg, ag, pw) = &pills[i];
                    let r = egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(*pw, pill_h));
                    p.rect(r, pill_h / 2.0, egui::Color32::from_white_alpha(4), egui::Stroke::new(1.0, egui::Color32::from_rgb(40, 42, 52)), egui::StrokeKind::Inside);
                    let ty = r.center().y - kg.size().y / 2.0;
                    p.galley(egui::pos2(r.left() + 10.0, ty), kg.clone(), key_col);
                    p.galley(egui::pos2(r.left() + 10.0 + kg.size().x + 6.0, ty), ag.clone(), act_col);
                    x += pw + gap;
                }
                y += pill_h + row_gap;
            }
        }
        events.zone_clicked = zone_clicked;
        events
    }
}

thread_local! {
    static GPU: RefCell<Option<GpuState>> = const { RefCell::new(None) };
}

/// Entry motion for a newly installed part.
#[derive(Clone, Copy)]
enum SwapMotion {
    /// Slide in along this unit direction (offset scaled by `dist`).
    Slide { dir: Vec3, dist: f32 },
    /// Spread out from the car's centreline in X (side skirts: one mesh covering both sides).
    SpreadX { cx: f32 },
}

impl SwapMotion {
    /// Transform at remaining offset `k` (1 = start, 0 = in place).
    fn at(self, k: f32) -> Mat4 {
        match self {
            SwapMotion::Slide { dir, dist } => Mat4::from_translation(dir * (dist * k)),
            SwapMotion::SpreadX { cx } => {
                let s = 1.0 + 0.35 * k;
                Mat4::from_translation(vec3(cx, 0.0, 0.0)) * Mat4::from_nonuniform_scale(s, 1.0, 1.0) * Mat4::from_translation(vec3(-cx, 0.0, 0.0))
            }
        }
    }
}

struct GpuPart {
    /// Triangle count (heavy parts skip line-mode wireframe overlays).
    tris: usize,
    paint: Option<PaintSlot>,
    /// Material index if this part shows a livery (baked over its paint colour).
    livery_mat: Option<usize>,
    /// Emissive texture to use when lamps are on (emissive shaders only).
    emissive: Option<Texture2DRef>,
    gm: Gm<Mesh, PhysicalMaterial>,
    textured: PhysicalMaterial,
    plain: PhysicalMaterial,
    showing_textured: bool,
    /// How this part moves into place during a swap animation.
    swap_motion: SwapMotion,
}

struct GpuState {
    context: Context,
    generation: u64,
    applied_paint: Option<[Paint; 2]>,
    applied_lamps: Option<bool>,
    parts: Vec<GpuPart>,
    wire: ColorMaterial,
    ground: Gm<Mesh, PhysicalMaterial>,
    /// Image-based lighting: a studio and a rim environment (prefiltered once).
    env_studio: AmbientLight,
    env_rim: AmbientLight,
    /// Fixed overhead key light that casts the contact shadow.
    key: DirectionalLight,
    shadow_sig: u64,
    hl_fill: ColorMaterial,
    hl_xray: ColorMaterial,
    hl_wire: ColorMaterial,
    grid: Option<Gm<Mesh, ColorMaterial>>,
    /// Group name per part (to diff part swaps).
    part_groups: Vec<String>,
    /// Swap animation: meshes of removed parts, indices of newly installed parts.
    /// Removed parts (own material, switched to transparent) and their original albedo alpha.
    leaving: Vec<(Gm<Mesh, PhysicalMaterial>, u8)>,
    /// (part index, delay, duration) in seconds from `anim_t0`.
    arriving: Vec<(usize, f32, f32)>,
    anim_t0: Option<f32>,
    anim_wire: ColorMaterial,
}

/// sRGB8 -> linear8 lookup table (three-d samples albedo textures as linear).
fn srgb_to_linear_lut() -> &'static [u8; 256] {
    static LUT: std::sync::OnceLock<[u8; 256]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let mut t = [0u8; 256];
        for (i, v) in t.iter_mut().enumerate() {
            let c = i as f32 / 255.0;
            let l = if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
            *v = (l * 255.0).round() as u8;
        }
        t
    })
}

/// Preview texture size cap: larger textures are box-downscaled for the viewport only
/// (exports always use full resolution).
const PREVIEW_MAX: u32 = 2048;

/// Upload sRGB RGBA8 pixels as a linear texture, downscaling anything above PREVIEW_MAX.
fn upload_rgba(ctx: &Context, name: &str, w: u32, h: u32, rgba: &[u8]) -> Texture2DRef {
    let lut = srgb_to_linear_lut();
    let step = (w.max(h) / PREVIEW_MAX).max(1);
    let (ow, oh) = ((w / step).max(1), (h / step).max(1));
    let mut data: Vec<[u8; 4]> = Vec::with_capacity((ow * oh) as usize);
    if step == 1 {
        for p in rgba.as_chunks::<4>().0 {
            data.push([lut[p[0] as usize], lut[p[1] as usize], lut[p[2] as usize], p[3]]);
        }
    } else {
        let n = (step * step) as u32;
        for y in 0..oh {
            for x in 0..ow {
                let mut acc = [0u32; 4];
                for dy in 0..step {
                    let row = ((y * step + dy) * w) as usize;
                    for dx in 0..step {
                        let i = (row + (x * step + dx) as usize) * 4;
                        for k in 0..4 {
                            acc[k] += rgba[i + k] as u32;
                        }
                    }
                }
                data.push([lut[(acc[0] / n) as usize], lut[(acc[1] / n) as usize], lut[(acc[2] / n) as usize], (acc[3] / n) as u8]);
            }
        }
    }
    Texture2DRef::from_cpu_texture(ctx, &CpuTexture { name: name.into(), data: TextureData::RgbaU8(data), width: ow, height: oh, wrap_s: Wrapping::Repeat, wrap_t: Wrapping::Repeat, ..Default::default() })
}

/// Linear 0..1 colour -> sRGB8 for three-d's `Srgba`.
fn srgba(c: [f32; 4]) -> Srgba {
    let enc = |v: f32| {
        let v = v.clamp(0.0, 1.0);
        let s = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
        (s * 255.0).round() as u8
    };
    Srgba::new(enc(c[0]), enc(c[1]), enc(c[2]), (c[3].clamp(0.0, 1.0) * 255.0).round() as u8)
}

fn v3(a: glam::Vec3) -> Vec3 {
    vec3(a.x, a.y, a.z)
}

/// Procedural HDR studio as an equirectangular map: soft overhead box, vertical strip lights
/// and a dim floor. `rim` gives a dark stage lit by two strong back strips instead.
fn studio_environment(rim: bool) -> CpuTexture {
    let (w, h) = (512u32, 256u32);
    let mut data = Vec::with_capacity((w * h) as usize);
    let strip = |theta: f32, c: f32, width: f32| {
        let d = ((theta - c + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI).abs();
        (1.0 - (d / width)).clamp(0.0, 1.0).powf(0.35)
    };
    for y in 0..h {
        let phi = (0.5 - (y as f32 + 0.5) / h as f32) * std::f32::consts::PI; // +up
        for x in 0..w {
            let theta = (x as f32 + 0.5) / w as f32 * std::f32::consts::TAU - std::f32::consts::PI;
            let up = phi.sin();
            let mut c = if rim {
                // Dark stage.
                let base = if up > 0.0 { 0.025 + 0.03 * up } else { 0.012 };
                let mut v = base;
                let band = (1.0 - (phi.abs() / 0.55)).clamp(0.0, 1.0);
                v += 7.0 * band * (strip(theta, 2.5, 0.10) + strip(theta, -2.5, 0.10));
                v += 0.8 * ((up - 0.8) / 0.2).clamp(0.0, 1.0);
                [v, v, v * 1.05]
            } else {
                // Bright neutral studio.
                let base = if up > 0.0 { 0.32 + 0.25 * up } else { 0.10 + 0.08 * (1.0 + up) };
                let mut v = base;
                v += 5.0 * ((up - 0.78) / 0.12).clamp(0.0, 1.0); // big overhead softbox
                let band = (1.0 - ((phi - 0.12).abs() / 0.42)).clamp(0.0, 1.0);
                v += 3.2 * band * (strip(theta, 1.15, 0.07) + strip(theta, -1.15, 0.07)); // side strips
                v += 1.6 * band * strip(theta, std::f32::consts::PI, 0.18); // back fill
                v += 0.9 * band * strip(theta, 0.0, 0.35); // front fill
                [v, v, v]
            };
            // Gentle horizon line for nicer reflections on body sides.
            let horizon = (1.0 - (phi.abs() / 0.03)).clamp(0.0, 1.0) * if rim { 0.15 } else { 0.6 };
            c = [c[0] + horizon, c[1] + horizon, c[2] + horizon];
            data.push(c);
        }
    }
    CpuTexture { name: "studio_env".into(), data: TextureData::RgbF32(data), width: w, height: h, ..Default::default() }
}

/// World-scale floor grid as thin quads (crisp at any zoom): minor lines every `step`,
/// brighter major lines every 5 steps, alpha fading out with distance from the centre.
fn grid_mesh(cx: f32, cz: f32, y: f32, half: f32, step: f32) -> CpuMesh {
    let n = (half / step).ceil() as i32;
    let (mut pos, mut col, mut idx) = (Vec::new(), Vec::new(), Vec::new());
    let fade = |x: f32, z: f32| {
        let r = ((x - cx).powi(2) + (z - cz).powi(2)).sqrt() / half;
        (1.0 - r).clamp(0.0, 1.0).powf(1.6)
    };
    let mut quad = |a: Vec3, b: Vec3, side: Vec3, alpha_a: f32, alpha_b: f32, base: f32| {
        let i = pos.len() as u32;
        pos.extend_from_slice(&[a - side, a + side, b + side, b - side]);
        for al in [alpha_a, alpha_a, alpha_b, alpha_b] {
            col.push(Srgba::new(255, 255, 255, (base * al * 255.0) as u8));
        }
        idx.extend_from_slice(&[i, i + 1, i + 2, i, i + 2, i + 3]);
    };
    for i in -n..=n {
        let major = i % 5 == 0;
        let (w, base) = if major { (0.011, 0.16) } else { (0.006, 0.07) };
        let o = i as f32 * step;
        for k in -n..n {
            let (t0, t1) = (k as f32 * step, (k + 1) as f32 * step);
            // Line along Z at x = cx + o.
            let (x, za, zb) = (cx + o, cz + t0, cz + t1);
            quad(vec3(x, y, za), vec3(x, y, zb), vec3(w, 0.0, 0.0), fade(x, za), fade(x, zb), base);
            // Line along X at z = cz + o.
            let (z, xa, xb) = (cz + o, cx + t0, cx + t1);
            quad(vec3(xa, y, z), vec3(xb, y, z), vec3(0.0, 0.0, w), fade(xa, z), fade(xb, z), base);
        }
    }
    CpuMesh { positions: Positions::F32(pos), colors: Some(col), indices: Indices::U32(idx), ..Default::default() }
}

/// Radial alpha falloff so the floor fades into the backdrop instead of showing an edge.
fn floor_texture() -> CpuTexture {
    let n = 256u32;
    let mut data = Vec::with_capacity((n * n) as usize);
    for y in 0..n {
        for x in 0..n {
            let dx = (x as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let dy = (y as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let r = (dx * dx + dy * dy).sqrt();
            let a = (1.0 - ((r - 0.25) / 0.75).clamp(0.0, 1.0)).powf(1.6);
            data.push([255, 255, 255, (a * 255.0) as u8]);
        }
    }
    CpuTexture { name: "floor".into(), data: TextureData::RgbaU8(data), width: n, height: n, ..Default::default() }
}

impl GpuState {
    fn new(context: Context) -> Self {
        let mut wire = ColorMaterial::new_opaque(&context, &CpuMaterial { albedo: Srgba::new(240, 82, 156, 255), ..Default::default() });
        wire.render_states.depth_test = DepthTest::LessOrEqual;
        wire.render_states.cull = Cull::None;

        let mut gmat = PhysicalMaterial::new_transparent(&context, &CpuMaterial { albedo: Srgba::new(9, 10, 13, 255), roughness: 1.0, metallic: 0.0, ..Default::default() });
        gmat.albedo_texture = Some(Texture2DRef::from_cpu_texture(&context, &floor_texture()));
        gmat.render_states.cull = Cull::None;
        let ground = Gm::new(Mesh::new(&context, &CpuMesh::square()), gmat);

        let studio = TextureCubeMap::new_from_equirectangular::<f32>(&context, &studio_environment(false));
        let rim = TextureCubeMap::new_from_equirectangular::<f32>(&context, &studio_environment(true));
        let env_studio = AmbientLight::new_with_environment(&context, 1.0, Srgba::WHITE, &studio);
        let env_rim = AmbientLight::new_with_environment(&context, 1.0, Srgba::WHITE, &rim);
        let key = DirectionalLight::new(&context, 1.6, Srgba::WHITE, vec3(-0.2, -1.0, -0.3));

        let violet = Srgba::new(167, 139, 250, 90);
        let mut hl_fill = ColorMaterial::new_transparent(&context, &CpuMaterial { albedo: violet, ..Default::default() });
        hl_fill.render_states.depth_test = DepthTest::LessOrEqual;
        hl_fill.render_states.cull = Cull::None;
        let mut hl_xray = ColorMaterial::new_transparent(&context, &CpuMaterial { albedo: Srgba::new(167, 139, 250, 28), ..Default::default() });
        hl_xray.render_states.depth_test = DepthTest::Always;
        hl_xray.render_states.write_mask = WriteMask::COLOR;
        hl_xray.render_states.cull = Cull::None;
        let mut hl_wire = ColorMaterial::new_transparent(&context, &CpuMaterial { albedo: Srgba::new(196, 170, 255, 160), ..Default::default() });
        hl_wire.render_states.depth_test = DepthTest::LessOrEqual;
        hl_wire.render_states.cull = Cull::None;

        let anim_wire_mat = {
            let mut m = ColorMaterial::new_transparent(&context, &CpuMaterial { albedo: Srgba::new(196, 170, 255, 200), ..Default::default() });
            m.render_states.depth_test = DepthTest::LessOrEqual;
            m.render_states.write_mask = WriteMask::COLOR;
            m.render_states.cull = Cull::None;
            m
        };
        Self {
            context,
            generation: u64::MAX,
            applied_paint: None,
            applied_lamps: None,
            parts: Vec::new(),
            wire,
            ground,
            env_studio,
            env_rim,
            key,
            shadow_sig: 0,
            hl_fill,
            hl_xray,
            hl_wire,
            grid: None,
            part_groups: Vec::new(),
            leaving: Vec::new(),
            arriving: Vec::new(),
            anim_t0: None,
            anim_wire: anim_wire_mat,
        }
    }

    fn rebuild(&mut self, scene: Option<&Scene>) {
        self.parts.clear();
        self.part_groups.clear();
        self.grid = None;
        let Some(scene) = scene else { return };
        let ctx = &self.context;
        if let Some((mn, mx)) = scene.bounds() {
            let (cx, cz) = ((mn[0] + mx[0]) * 0.5, (mn[2] + mx[2]) * 0.5);
            let radius = ((mx[0] - mn[0]).powi(2) + (mx[1] - mn[1]).powi(2) + (mx[2] - mn[2]).powi(2)).sqrt() * 0.5;
            let mut m = ColorMaterial::new_transparent(ctx, &CpuMaterial { albedo: Srgba::WHITE, ..Default::default() });
            m.render_states.depth_test = DepthTest::LessOrEqual;
            m.render_states.write_mask = WriteMask::COLOR;
            m.render_states.cull = Cull::None;
            let mesh = grid_mesh(cx, cz, mn[1] - 0.003, (radius * 3.5).max(4.0), 0.5);
            self.grid = Some(Gm::new(Mesh::new(ctx, &mesh), m));
        }
        let (car_cx, car_cz) = scene.bounds().map(|(mn, mx)| ((mn[0] + mx[0]) * 0.5, (mn[2] + mx[2]) * 0.5)).unwrap_or((0.0, 0.0));
        let mut tex_cache: HashMap<usize, Texture2DRef> = HashMap::new();
        let mut mats: HashMap<usize, (PhysicalMaterial, PhysicalMaterial, Option<Texture2DRef>)> = HashMap::new();

        for part in &scene.parts {
            let (textured, plain, emissive) = mats
                .entry(part.material)
                .or_insert_with(|| {
                    let m = &scene.materials[part.material];
                    let transparent = !matches!(m.alpha, AlphaMode::Opaque);
                    let cpu = CpuMaterial { albedo: srgba(m.base_color), metallic: m.metallic, roughness: m.roughness.max(0.05), ..Default::default() };
                    // Cull back faces unless the material is double-sided (glass, thin parts):
                    // GTA cars are dense, so not shading hidden back faces matters.
                    let cull = if m.double_sided || transparent { Cull::None } else { Cull::Back };
                    let mk = |c: &CpuMaterial| {
                        let mut pm = if transparent { PhysicalMaterial::new_transparent(ctx, c) } else { PhysicalMaterial::new_opaque(ctx, c) };
                        pm.render_states.cull = cull;
                        pm
                    };
                    let mut textured = mk(&cpu);
                    let mut tex_ref = None;
                    if let Some(ti) = m.base_color_texture {
                        let tex = tex_cache.entry(ti).or_insert_with(|| {
                            let t = &scene.textures[ti];
                            upload_rgba(ctx, &t.name, t.width, t.height, &t.rgba)
                        });
                        textured.albedo_texture = Some(tex.clone());
                        tex_ref = Some(tex.clone());
                    }
                    let plain_cpu = CpuMaterial { albedo: if m.base_color_texture.is_some() { Srgba::new(190, 190, 195, cpu.albedo.a) } else { cpu.albedo }, ..cpu.clone() };
                    let emissive = if m.shader.to_ascii_lowercase().contains("emissive") { tex_ref } else { None };
                    (textured, mk(&plain_cpu), emissive)
                })
                .clone();

            // Liveried paint parts are textured through the second UV channel.
            let m = &scene.materials[part.material];
            let livery_mat = match (&part.uvs1, m.livery, m.paint) {
                (Some(u1), Some(_), Some(_)) if u1.len() == part.positions.len() => Some(part.material),
                _ => None,
            };
            let uv_src = if livery_mat.is_some() { part.uvs1.as_ref().unwrap() } else { &part.uvs };
            let cpu_mesh = CpuMesh {
                positions: Positions::F32(part.positions.iter().map(|p| vec3(p[0], p[1], p[2])).collect()),
                // Vertex-cache order (lossless): fewer vertex shader runs per frame.
                indices: Indices::U32(meshopt::optimize_vertex_cache(&part.indices, part.positions.len())),
                normals: Some(part.normals.iter().map(|n| vec3(n[0], n[1], n[2])).collect()),
                uvs: Some(uv_src.iter().map(|u| vec2(u[0], u[1])).collect()),
                ..Default::default()
            };
            let mesh = Mesh::new(ctx, &cpu_mesh);
            let paint = scene.materials[part.material].paint;
            self.part_groups.push(part.group.clone());
            let swap_motion = {
                let (pcx, pcz) = part.bounds().map(|(mn, mx)| ((mn[0] + mx[0]) * 0.5, (mn[2] + mx[2]) * 0.5)).unwrap_or((car_cx, car_cz));
                let g = part.group.to_ascii_lowercase();
                let b = part.bone.to_ascii_lowercase();
                let is = |slot: &str, bone: &str| g.starts_with(slot) || b == bone;
                // Bumpers slide along the car's length, away from its centre (works whichever
                // way the model faces).
                let lengthwise = || SwapMotion::Slide { dir: vec3(0.0, 0.0, if pcz < car_cz { -1.0 } else { 1.0 }), dist: 0.7 };
                if is("front bumper", "bumper_f") || is("rear bumper", "bumper_r") {
                    lengthwise()
                } else if g.starts_with("side skirts") || b.starts_with("skirt") || b == "misc_skirt" {
                    if (pcx - car_cx).abs() > 0.2 {
                        SwapMotion::Slide { dir: vec3((pcx - car_cx).signum(), 0.0, 0.0), dist: 0.5 }
                    } else {
                        SwapMotion::SpreadX { cx: car_cx }
                    }
                } else if part.category == rpf2glb::scene::PartCategory::Wheels {
                    SwapMotion::Slide { dir: vec3(if pcx < car_cx { -1.0 } else { 1.0 }, 0.0, 0.0), dist: 0.6 }
                } else {
                    SwapMotion::Slide { dir: vec3(0.0, 1.0, 0.0), dist: 0.4 }
                }
            };
            self.parts.push(GpuPart { tris: part.indices.len() / 3, paint, livery_mat, emissive, gm: Gm::new(mesh, textured.clone()), textured, plain, showing_textured: true, swap_motion });
        }
    }

    fn render(&mut self, info: &egui::PaintCallbackInfo, painter: &egui_glow::Painter, p: &FrameParams) {
        if self.generation != p.generation {
            let old_groups = std::mem::take(&mut self.part_groups);
            let old_parts = std::mem::take(&mut self.parts);
            let rebuild_start = std::time::Instant::now();
            self.rebuild(p.scene.as_deref());
            // Start the swap timeline after the (possibly slow) rebuild, otherwise the short
            // "remove" phase is already over by the time the first frame is drawn.
            let rebuild_secs = rebuild_start.elapsed().as_secs_f32();
            // Part swap: keep removed meshes for the "remove" animation, mark new parts.
            self.leaving.clear();
            self.arriving.clear();
            self.anim_t0 = None;
            if let (Some(_), false) = (p.swap_start, old_groups.is_empty()) {
                let new_set: std::collections::HashSet<&String> = self.part_groups.iter().collect();
                let old_set: std::collections::HashSet<&String> = old_groups.iter().collect();
                for (part, g) in old_parts.into_iter().zip(old_groups.iter()) {
                    if !new_set.contains(g) {
                        let mut gm = part.gm;
                        let a = gm.material.albedo.a;
                        gm.material.is_transparent = true;
                        gm.material.render_states.blend = Blend::TRANSPARENCY;
                        gm.material.render_states.write_mask = WriteMask::COLOR;
                        self.leaving.push((gm, a));
                    }
                }
                self.arriving = self.part_groups.iter().enumerate().filter(|(_, g)| !old_set.contains(g)).map(|(i, _)| (i, 0.3, 0.75)).collect();
                if !self.leaving.is_empty() || !self.arriving.is_empty() {
                    self.anim_t0 = Some(p.time + rebuild_secs);
                }
            }
            self.generation = p.generation;
            self.applied_paint = None;
            self.applied_lamps = None;
            self.shadow_sig = 0;
        }
        if self.applied_paint != Some(p.paint) {
            // Re-bake liveries for the new paint (one texture per liveried material).
            let mut baked: HashMap<usize, Texture2DRef> = HashMap::new();
            if let Some(scene) = p.scene.as_deref() {
                for part in &self.parts {
                    let Some(mi) = part.livery_mat else { continue };
                    if baked.contains_key(&mi) {
                        continue;
                    }
                    let m = &scene.materials[mi];
                    let paint = if m.paint == Some(PaintSlot::Secondary) { p.paint[1] } else { p.paint[0] };
                    if let Some(li) = m.livery {
                        let (w, h, rgba) = composite_livery(paint.rgb, &scene.textures[li], 2048);
                        let tex = upload_rgba(&self.context, "livery", w, h, &rgba);
                        baked.insert(mi, tex);
                    }
                }
            }
            for part in &mut self.parts {
                if let Some(tex) = part.livery_mat.and_then(|mi| baked.get(&mi)).cloned() {
                    let paint = if part.paint == Some(PaintSlot::Secondary) { p.paint[1] } else { p.paint[0] };
                    // Textured variant: baked paint+livery; plain variant: flat paint.
                    part.textured.albedo = Srgba::WHITE;
                    part.textured.albedo_texture = Some(tex);
                    part.textured.metallic = paint.metallic;
                    part.textured.roughness = paint.roughness.max(0.06);
                    part.plain.albedo = srgba([paint.rgb[0], paint.rgb[1], paint.rgb[2], 1.0]);
                    part.plain.metallic = paint.metallic;
                    part.plain.roughness = paint.roughness.max(0.06);
                    part.gm.material = if part.showing_textured { part.textured.clone() } else { part.plain.clone() };
                    continue;
                }
                let Some(slot) = part.paint else { continue };
                let paint = if slot == PaintSlot::Primary { p.paint[0] } else { p.paint[1] };
                for m in [&mut part.textured, &mut part.plain, &mut part.gm.material] {
                    let a = m.albedo.a;
                    m.albedo = srgba([paint.rgb[0], paint.rgb[1], paint.rgb[2], 1.0]);
                    m.albedo.a = a;
                    m.metallic = paint.metallic;
                    m.roughness = paint.roughness.max(0.06);
                }
            }
            self.applied_paint = Some(p.paint);
        }
        let s = p.settings;
        if self.applied_lamps != Some(s.lamps) {
            for part in &mut self.parts {
                let Some(tex) = part.emissive.clone() else { continue };
                for m in [&mut part.textured, &mut part.plain, &mut part.gm.material] {
                    if s.lamps {
                        m.emissive = Srgba::WHITE;
                        m.emissive_texture = Some(tex.clone());
                    } else {
                        m.emissive = Srgba::BLACK;
                        m.emissive_texture = None;
                    }
                }
            }
            self.applied_lamps = Some(s.lamps);
        }
        for part in &mut self.parts {
            if part.showing_textured != s.textures {
                part.gm.material = if s.textures { part.textured.clone() } else { part.plain.clone() };
                part.showing_textured = s.textures;
            }
        }

        let vp = info.viewport_in_pixels();
        let clip = info.clip_rect_in_pixels();
        if vp.width_px <= 0 || vp.height_px <= 0 || clip.width_px <= 0 || clip.height_px <= 0 {
            return;
        }
        let viewport = Viewport { x: vp.left_px, y: vp.from_bottom_px, width: vp.width_px as u32, height: vp.height_px as u32 };
        let scissor = ScissorBox { x: clip.left_px, y: clip.from_bottom_px, width: clip.width_px as u32, height: clip.height_px as u32 };
        let [sw, sh] = info.screen_size_px;
        let target = match painter.intermediate_fbo() {
            Some(fbo) => RenderTarget::from_framebuffer(&self.context, sw, sh, fbo),
            None => RenderTarget::screen(&self.context, sw, sh),
        };

        let mut camera = Camera::new_perspective(viewport, v3(p.eye), v3(p.target), vec3(0.0, 1.0, 0.0), degrees(p.fov_deg), p.near, p.far);
        camera.tone_mapping = ToneMapping::Aces;
        target.clear_partially(scissor, ClearState::depth(1.0));

        let visible = |i: usize| p.visible.get(i).copied().unwrap_or(true);

        // Contact shadow: regenerate only when geometry/visibility changes.
        let sig = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            self.generation.hash(&mut h);
            p.visible.hash(&mut h);
            h.finish() | 1
        };
        if sig != self.shadow_sig && !self.parts.is_empty() {
            let geoms: Vec<&Mesh> = self.parts.iter().enumerate().filter(|(i, _)| visible(*i)).map(|(_, part)| &part.gm.geometry).collect();
            let _ = self.key.generate_shadow_map(2048, geoms);
            self.shadow_sig = sig;
        }
        self.key.intensity = s.key;

        // Lighting: environment (reflections) + shadowed key + preset accents.
        let view_dir = (p.target - p.eye).normalize_or_zero();
        let side = view_dir.cross(glam::Vec3::Y).normalize_or_zero();
        let accents: Vec<DirectionalLight> = match s.lighting {
            LightingPreset::Studio => {
                self.env_studio.intensity = s.ambient;
                vec![DirectionalLight::new(&self.context, s.key * 0.25, Srgba::new(220, 228, 255, 255), v3((view_dir - side * 0.7 - glam::Vec3::Y * 0.3).normalize()))]
            }
            LightingPreset::Rim => {
                self.env_rim.intensity = s.ambient * s.rim;
                vec![
                    DirectionalLight::new(&self.context, s.rim * 1.6, Srgba::new(255, 215, 175, 255), v3((-view_dir + side * 0.9 - glam::Vec3::Y * 0.2).normalize())),
                    DirectionalLight::new(&self.context, s.rim * 1.6, Srgba::new(170, 195, 255, 255), v3((-view_dir - side * 0.9 - glam::Vec3::Y * 0.2).normalize())),
                ]
            }
        };
        let env: &AmbientLight = if s.lighting == LightingPreset::Studio { &self.env_studio } else { &self.env_rim };
        let mut lights: Vec<&dyn Light> = vec![env, &self.key];
        lights.extend(accents.iter().map(|l| l as &dyn Light));

        // Part-swap animation timeline.
        let anim_t = self.anim_t0.map(|t0| p.time - t0);
        let anim_end = self.arriving.iter().map(|a| a.1 + a.2).fold(0.6f32, f32::max) + 0.45;
        if anim_t.is_some_and(|t| t > anim_end) {
            for &(i, _, _) in &self.arriving {
                if let Some(part) = self.parts.get_mut(i) {
                    part.gm.geometry.set_transformation(Mat4::identity());
                }
            }
            self.leaving.clear();
            self.arriving.clear();
            self.anim_t0 = None;
        }
        SWAP_ANIMATING.store(self.anim_t0.is_some(), std::sync::atomic::Ordering::Relaxed);
        let anim_t = self.anim_t0.map(|t0| (p.time - t0).max(0.0));
        let arriving = self.arriving.clone();
        // Parts still dropping in skip the normal pass: they're drawn fading in (plus a wireframe,
        // except heavy meshes where line-mode rasterisation of 100k+ triangles is slow).
        const HEAVY: usize = 25_000;
        let pending: std::collections::HashSet<usize> = match anim_t {
            Some(t) => arriving.iter().filter(|a| t < a.1 + a.2).map(|a| a.0).collect(),
            None => Default::default(),
        };

        // Car first, then the translucent fading floor (receives the contact shadow).
        let objects = self.parts.iter().enumerate().filter(|(i, _)| visible(*i) && !pending.contains(i)).map(|(_, part)| &part.gm);
        target.render_partially(scissor, &camera, objects, &lights);
        if s.ground && !self.parts.is_empty() {
            let t = Mat4::from_translation(vec3(p.target.x, p.ground_y, p.target.z)) * Mat4::from_scale(p.ground_size) * Mat4::from_angle_x(degrees(-90.0));
            self.ground.set_transformation(t);
            target.render_partially(scissor, &camera, std::iter::once(&self.ground), &lights);
            if let Some(grid) = &self.grid {
                target.render_partially(scissor, &camera, std::iter::once(grid), &[]);
            }
        }

        if s.wireframe {
            let gl = painter.gl();
            unsafe { gl.polygon_mode(glow::FRONT_AND_BACK, glow::LINE) };
            let geoms = self.parts.iter().enumerate().filter(|(i, _)| visible(*i)).map(|(_, part)| &part.gm.geometry);
            target.render_partially_with_material(scissor, &self.wire, &camera, geoms, &[]);
            unsafe { gl.polygon_mode(glow::FRONT_AND_BACK, glow::FILL) };
        }

        // Part swap: old parts fade out in place; new parts drop in as a
        // brightening wireframe, then lock in solid with a short glow.
        if let Some(t) = anim_t {
            let ease = |x: f32| 1.0 - (1.0 - x.clamp(0.0, 1.0)).powi(3);
            let gl = painter.gl().clone();
            // Remove.
            let rt = t / 0.55;
            if rt < 1.0 && !self.leaving.is_empty() {
                // Fade out in place.
                let fade = 1.0 - ease(rt);
                for (gm, a) in &mut self.leaving {
                    gm.material.albedo.a = (*a as f32 * fade) as u8;
                }
                target.render_partially(scissor, &camera, self.leaving.iter().map(|(gm, _)| gm), &lights);
            }
            // Install: each part drops in as a brightening wireframe, then locks in solid.
            let gl2 = gl.clone();
            let mut wires: Vec<(usize, f32)> = Vec::new();
            let mut glows: Vec<(usize, f32)> = Vec::new();
            for &(i, delay, dur) in &arriving {
                if !visible(i) {
                    continue;
                }
                let u = (t - delay) / dur;
                let Some(part) = self.parts.get_mut(i) else { continue };
                if u < 1.0 {
                    part.gm.geometry.set_transformation(part.swap_motion.at(1.0 - ease(u.max(0.0))));
                    if u > 0.0 && part.tris <= HEAVY {
                        wires.push((i, ease(u)));
                    }
                } else {
                    part.gm.geometry.set_transformation(Mat4::identity());
                    let g = 1.0 - ((t - delay - dur) / 0.4).clamp(0.0, 1.0);
                    if g > 0.0 {
                        glows.push((i, g));
                    }
                }
            }
            // Fade in: a transparent copy of each part's own material, alpha rising with progress.
            for &(i, delay, dur) in &arriving {
                let u = (t - delay) / dur;
                if !visible(i) || u <= 0.0 || u >= 1.0 {
                    continue;
                }
                let Some(part) = self.parts.get(i) else { continue };
                let mut m = part.gm.material.clone();
                m.albedo.a = (m.albedo.a as f32 * ease(u)) as u8;
                m.is_transparent = true;
                m.render_states.blend = Blend::TRANSPARENCY;
                m.render_states.write_mask = WriteMask::COLOR;
                target.render_partially_with_material(scissor, &m, &camera, std::iter::once(&part.gm.geometry), &lights);
            }
            if !wires.is_empty() {
                // Bucket by brightness so each draw shares one colour.
                unsafe { gl2.polygon_mode(glow::FRONT_AND_BACK, glow::LINE) };
                for bucket in 0..4 {
                    let lo = bucket as f32 / 4.0;
                    let geoms: Vec<&Mesh> = wires.iter().filter(|w| w.1 >= lo && w.1 < lo + 0.25 || (bucket == 3 && w.1 >= 1.0)).filter_map(|w| self.parts.get(w.0)).map(|p| &p.gm.geometry).collect();
                    if geoms.is_empty() {
                        continue;
                    }
                    self.anim_wire.color = Srgba::new(205, 185, 255, (40.0 + 200.0 * (lo + 0.125)) as u8);
                    target.render_partially_with_material(scissor, &self.anim_wire, &camera, geoms.iter().copied(), &[]);
                }
                unsafe { gl2.polygon_mode(glow::FRONT_AND_BACK, glow::FILL) };
            }
            if !glows.is_empty() {
                let g = glows.iter().map(|x| x.1).fold(0.0f32, f32::max);
                self.hl_fill.color = Srgba::new(167, 139, 250, (120.0 * g) as u8);
                let geoms: Vec<&Mesh> = glows.iter().filter_map(|x| self.parts.get(x.0)).map(|p| &p.gm.geometry).collect();
                target.render_partially_with_material(scissor, &self.hl_fill, &camera, geoms.iter().copied(), &[]);
            }
        }

        // Hover highlight: pulsing violet tint + outline wire, with a faint x-ray so parts
        // hidden inside the body can still be located.
        if !p.highlight.is_empty() {
            let pulse = 0.5 + 0.5 * (p.time * 5.0).sin();
            self.hl_fill.color = Srgba::new(167, 139, 250, (55.0 + 80.0 * pulse) as u8);
            self.hl_wire.color = Srgba::new(205, 180, 255, (90.0 + 120.0 * pulse) as u8);
            self.hl_xray.color = Srgba::new(167, 139, 250, (18.0 + 22.0 * pulse) as u8);
            let hl: Vec<&Mesh> = p.highlight.iter().filter_map(|&i| self.parts.get(i)).map(|part| &part.gm.geometry).collect();
            target.render_partially_with_material(scissor, &self.hl_xray, &camera, hl.iter().copied(), &[]);
            target.render_partially_with_material(scissor, &self.hl_fill, &camera, hl.iter().copied(), &[]);
            let light: Vec<&Mesh> = p.highlight.iter().filter_map(|&i| self.parts.get(i)).filter(|part| part.tris <= 25_000).map(|part| &part.gm.geometry).collect();
            if !light.is_empty() {
                let gl = painter.gl();
                unsafe { gl.polygon_mode(glow::FRONT_AND_BACK, glow::LINE) };
                target.render_partially_with_material(scissor, &self.hl_wire, &camera, light.iter().copied(), &[]);
                unsafe { gl.polygon_mode(glow::FRONT_AND_BACK, glow::FILL) };
            }
        }

        // Never let three-d delete egui's framebuffer.
        let _ = target.into_framebuffer();
    }
}
