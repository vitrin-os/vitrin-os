// SPDX-License-Identifier: Apache-2.0
//! A software rasterizer for egui's tessellated meshes.
//!
//! The demo is a plain `wl_shm` client: a realm has no GPU, and neither does
//! CI's runner, so egui's output is drawn on the CPU. egui hands over
//! triangles whose vertices carry a position, a texture coordinate and a
//! premultiplied colour, plus the textures (its font atlas, mostly) they
//! sample. Each triangle is filled pixel by pixel with barycentric
//! interpolation and blended "over" what is there. That is all an egui
//! backend has to do; this one does it simply rather than fast, which a
//! three-field form at a few hundred pixels a side can afford.

use std::collections::HashMap;

use egui::epaint::{ClippedPrimitive, ImageData, Primitive, TextureId};
use egui::Color32;
use egui::TexturesDelta;

/// One texture egui asked for, as premultiplied RGBA pixels.
struct Texture {
    width: usize,
    height: usize,
    pixels: Vec<Color32>,
}

#[derive(Default)]
pub struct Painter {
    textures: HashMap<TextureId, Texture>,
}

impl Painter {
    /// Applies the new and changed textures of a pass. Called before
    /// painting the pass; [`Painter::free`] after.
    pub fn set_textures(&mut self, delta: &TexturesDelta) {
        for (id, image_delta) in &delta.set {
            let ImageData::Color(image) = &image_delta.image;
            let [w, h] = image.size;
            match image_delta.pos {
                None => {
                    self.textures.insert(
                        *id,
                        Texture {
                            width: w,
                            height: h,
                            pixels: image.pixels.clone(),
                        },
                    );
                }
                Some([x0, y0]) => {
                    let Some(tex) = self.textures.get_mut(id) else {
                        continue;
                    };
                    for y in 0..h {
                        for x in 0..w {
                            let (tx, ty) = (x0 + x, y0 + y);
                            if tx < tex.width && ty < tex.height {
                                tex.pixels[ty * tex.width + tx] = image.pixels[y * w + x];
                            }
                        }
                    }
                }
            }
        }
    }

    pub fn free(&mut self, delta: &TexturesDelta) {
        for id in &delta.free {
            self.textures.remove(id);
        }
    }

    /// Paints `primitives` over `frame`, `width` × `height` premultiplied
    /// RGBA pixels as `[f32; 4]` in 0..=1, already cleared by the caller.
    pub fn paint(
        &self,
        frame: &mut [[f32; 4]],
        width: usize,
        height: usize,
        primitives: &[ClippedPrimitive],
    ) {
        for clipped in primitives {
            let Primitive::Mesh(mesh) = &clipped.primitive else {
                continue; // a paint callback needs a GPU; the demo draws none
            };
            let Some(tex) = self.textures.get(&mesh.texture_id) else {
                continue;
            };
            let clip = clipped.clip_rect;
            let cx0 = clip.min.x.max(0.0).floor() as i64;
            let cy0 = clip.min.y.max(0.0).floor() as i64;
            let cx1 = (clip.max.x.ceil() as i64).min(width as i64);
            let cy1 = (clip.max.y.ceil() as i64).min(height as i64);
            for tri in mesh.indices.chunks_exact(3) {
                let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| &mesh.vertices[i as usize]);
                let area = edge(a.pos, b.pos, c.pos);
                if area.abs() < 1e-6 {
                    continue;
                }
                let x0 = (a.pos.x.min(b.pos.x).min(c.pos.x).floor() as i64).max(cx0);
                let y0 = (a.pos.y.min(b.pos.y).min(c.pos.y).floor() as i64).max(cy0);
                let x1 = (a.pos.x.max(b.pos.x).max(c.pos.x).ceil() as i64).min(cx1);
                let y1 = (a.pos.y.max(b.pos.y).max(c.pos.y).ceil() as i64).min(cy1);
                for py in y0..y1 {
                    for px in x0..x1 {
                        let p = egui::pos2(px as f32 + 0.5, py as f32 + 0.5);
                        let wa = edge(b.pos, c.pos, p) / area;
                        let wb = edge(c.pos, a.pos, p) / area;
                        let wc = 1.0 - wa - wb;
                        if wa < 0.0 || wb < 0.0 || wc < 0.0 {
                            continue;
                        }
                        let u = wa * a.uv.x + wb * b.uv.x + wc * c.uv.x;
                        let v = wa * a.uv.y + wb * b.uv.y + wc * c.uv.y;
                        let t = sample(tex, u, v);
                        let src: [f32; 4] = std::array::from_fn(|k| {
                            let vc = wa * channel(a.color, k)
                                + wb * channel(b.color, k)
                                + wc * channel(c.color, k);
                            vc * t[k]
                        });
                        let dst = &mut frame[py as usize * width + px as usize];
                        let keep = 1.0 - src[3];
                        for k in 0..4 {
                            dst[k] = src[k] + dst[k] * keep;
                        }
                    }
                }
            }
        }
    }
}

fn edge(a: egui::Pos2, b: egui::Pos2, p: egui::Pos2) -> f32 {
    (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)
}

fn channel(c: Color32, k: usize) -> f32 {
    f32::from(c.to_array()[k]) / 255.0
}

/// Nearest-texel sample, premultiplied RGBA in 0..=1.
fn sample(tex: &Texture, u: f32, v: f32) -> [f32; 4] {
    let x = ((u * tex.width as f32) as usize).min(tex.width.saturating_sub(1));
    let y = ((v * tex.height as f32) as usize).min(tex.height.saturating_sub(1));
    let c = tex.pixels[y * tex.width + x];
    std::array::from_fn(|k| channel(c, k))
}

/// Packs a premultiplied pixel as `wl_shm` XRGB8888: `0x00RRGGBB`, stored
/// little-endian.
pub fn xrgb(px: [f32; 4]) -> u32 {
    let q = |f: f32| (f.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    (q(px[0]) << 16) | (q(px[1]) << 8) | q(px[2])
}
