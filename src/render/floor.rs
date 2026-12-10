use std::collections::HashMap;

use super::buffer::{MeshBuffer, Vertex};
use super::lightmap::LightmapRect;
use crate::config::{CHUNK_SIZE, COLOR_GROUND, UV_SCALE};

pub struct DynamicFloorRenderer {
    pub mesh: Option<MeshBuffer>,
    last_cx: Option<i32>,
    last_cz: Option<i32>,
    last_radius: Option<i32>,
    last_lm_version: u64,
}

impl DynamicFloorRenderer {
    pub fn new() -> Self {
        Self {
            mesh: None,
            last_cx: None,
            last_cz: None,
            last_radius: None,
            last_lm_version: u64::MAX,
        }
    }

    pub fn update(
        &mut self,
        center_cx: i32,
        center_cz: i32,
        radius_chunks: i32,
        floor_rects: &HashMap<(i32, i32), LightmapRect>,
        lm_version: u64,
    ) {
        if self.last_cx == Some(center_cx)
            && self.last_cz == Some(center_cz)
            && self.last_radius == Some(radius_chunks)
            && self.last_lm_version == lm_version
        {
            return;
        }

        self.last_cx = Some(center_cx);
        self.last_cz = Some(center_cz);
        self.last_radius = Some(radius_chunks);
        self.last_lm_version = lm_version;

        let mut vertices: Vec<Vertex> = Vec::new();
        let mut lm_uvs: Vec<[f32; 3]> = Vec::new();
        let color = [COLOR_GROUND.x, COLOR_GROUND.y, COLOR_GROUND.z, 1.0];
        let normal = [0.0, 1.0, 0.0];
        let emission = 0.0;
        let gloss = 0.0;
        let reflect = 0.0;

        let r2 = radius_chunks * radius_chunks;

        for dx in -radius_chunks..=radius_chunks {
            for dz in -radius_chunks..=radius_chunks {
                if dx * dx + dz * dz > r2 {
                    continue;
                }
                let cx = center_cx + dx;
                let cz = center_cz + dz;

                let x0 = cx as f32 * CHUNK_SIZE;
                let z0 = cz as f32 * CHUNK_SIZE;
                let x1 = x0 + CHUNK_SIZE;
                let z1 = z0 + CHUNK_SIZE;
                let y = 0.0;

                let u0 = x0 * UV_SCALE;
                let v0 = z0 * UV_SCALE;
                let u1 = x1 * UV_SCALE;
                let v1 = z1 * UV_SCALE;

                let p1 = Vertex::new([x0, y, z1], color, normal, [u0, v1], emission, gloss, reflect);
                let p2 = Vertex::new([x1, y, z1], color, normal, [u1, v1], emission, gloss, reflect);
                let p3 = Vertex::new([x1, y, z0], color, normal, [u1, v0], emission, gloss, reflect);
                let p4 = Vertex::new([x0, y, z0], color, normal, [u0, v0], emission, gloss, reflect);

                vertices.push(p1);
                vertices.push(p2);
                vertices.push(p3);

                vertices.push(p1);
                vertices.push(p3);
                vertices.push(p4);

                let (lu1, lu2, lu3, lu4) = if let Some(rect) = floor_rects.get(&(cx, cz)) {
                    let lyr = rect.layer as f32;
                    (
                        [rect.uv_min[0], rect.uv_min[1], lyr],
                        [rect.uv_max[0], rect.uv_min[1], lyr],
                        [rect.uv_max[0], rect.uv_max[1], lyr],
                        [rect.uv_min[0], rect.uv_max[1], lyr],
                    )
                } else {
                    ([-2.0, -2.0, 0.0], [-2.0, -2.0, 0.0], [-2.0, -2.0, 0.0], [-2.0, -2.0, 0.0])
                };
                lm_uvs.push(lu1);
                lm_uvs.push(lu2);
                lm_uvs.push(lu3);

                lm_uvs.push(lu1);
                lm_uvs.push(lu3);
                lm_uvs.push(lu4);
            }
        }

        if vertices.is_empty() {
            self.mesh = None;
        } else {
            self.mesh = Some(MeshBuffer::new_with_lm(&vertices, &lm_uvs));
        }
    }

    pub fn draw(&self) {
        if let Some(mesh) = &self.mesh {
            mesh.draw();
        }
    }
}