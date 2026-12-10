use glam::Vec3;
use std::collections::{HashMap, HashSet};

use super::entity::Entity;
use crate::config::CHUNK_SIZE;
use crate::math::Ray;

pub type ChunkCoord = (i32, i32, i32);

#[inline]
pub fn get_chunk_coord(pos: Vec3) -> ChunkCoord {
    let cx = (pos.x / CHUNK_SIZE).floor() as i32;
    let cy = (pos.y / CHUNK_SIZE).floor() as i32;
    let cz = (pos.z / CHUNK_SIZE).floor() as i32;
    (cx, cy, cz)
}

pub struct SpatialGrid {
    grids: [HashMap<ChunkCoord, Vec<usize>>; 10],
}

impl SpatialGrid {
    pub fn new() -> Self {
        Self {
            grids: std::array::from_fn(|_| HashMap::new()),
        }
    }

    pub fn build(&mut self, entities: &[Entity]) {
        for g in &mut self.grids {
            g.clear();
        }

        for (idx, ent) in entities.iter().enumerate() {
            let sub = (ent.subspace as usize).min(9);
            let (min, max) = ent.get_aabb();
            let (scx, scy, scz) = get_chunk_coord(min);
            let (ecx, ecy, ecz) = get_chunk_coord(max);

            for cx in scx..=ecx {
                for cy in scy..=ecy {
                    for cz in scz..=ecz {
                        self.grids[sub].entry((cx, cy, cz)).or_default().push(idx);
                    }
                }
            }
        }
    }

    pub fn get_entities_in_chunk_subspace(&self, subspace: u8, coord: ChunkCoord) -> &[usize] {
        let sub = (subspace as usize).min(9);
        if let Some(list) = self.grids[sub].get(&coord) {
            list.as_slice()
        } else {
            &[]
        }
    }

    pub fn get_nearby_entities_in_subspace(&self, subspace: u8, pos: Vec3, radius_chunks: i32) -> Vec<usize> {
        let sub = (subspace as usize).min(9);
        let (cx, cy, cz) = get_chunk_coord(pos);
        let mut seen = HashSet::new();
        let mut result = Vec::new();

        for dx in -radius_chunks..=radius_chunks {
            for dy in -radius_chunks..=radius_chunks {
                for dz in -radius_chunks..=radius_chunks {
                    if let Some(list) = self.grids[sub].get(&(cx + dx, cy + dy, cz + dz)) {
                        for &idx in list {
                            if seen.insert(idx) {
                                result.push(idx);
                            }
                        }
                    }
                }
            }
        }

        result
    }

    pub fn traverse_ray_chunks_in_subspace<F>(&self, subspace: u8, ray: &Ray, max_dist: f32, mut visitor: F)
    where
        F: FnMut(&[usize], f32) -> Option<f32>,
    {
        let sub = (subspace as usize).min(9);
        let grid = &self.grids[sub];
        if grid.is_empty() {
            return;
        }

        let mut limit = max_dist.min(crate::config::FAR_CLIP);
        let (mut cx, mut cy, mut cz) = get_chunk_coord(ray.origin);

        let setup_axis = |origin_v: f32, dir_v: f32, cell_i: i32| -> (i32, f32, f32) {
            if dir_v.abs() < 1e-8 {
                (0, f32::INFINITY, f32::INFINITY)
            } else if dir_v > 0.0 {
                let next_bound = (cell_i as f32 + 1.0) * CHUNK_SIZE;
                (1, (next_bound - origin_v) / dir_v, CHUNK_SIZE / dir_v)
            } else {
                let next_bound = cell_i as f32 * CHUNK_SIZE;
                (-1, (next_bound - origin_v) / dir_v, -CHUNK_SIZE / dir_v)
            }
        };

        let (step_x, mut t_max_x, t_delta_x) = setup_axis(ray.origin.x, ray.dir.x, cx);
        let (step_y, mut t_max_y, t_delta_y) = setup_axis(ray.origin.y, ray.dir.y, cy);
        let (step_z, mut t_max_z, t_delta_z) = setup_axis(ray.origin.z, ray.dir.z, cz);

        let max_steps = ((limit / CHUNK_SIZE).ceil() as usize * 3 + 16).min(512);
        let mut t_enter = 0.0f32;

        for _ in 0..max_steps {
            if let Some(list) = grid.get(&(cx, cy, cz)) {
                if let Some(new_limit) = visitor(list, t_enter) {
                    limit = limit.min(new_limit);
                }
            }

            let t_curr = if t_max_x <= t_max_y && t_max_x <= t_max_z {
                let t = t_max_x;
                t_max_x += t_delta_x;
                cx += step_x;
                t
            } else if t_max_y <= t_max_z {
                let t = t_max_y;
                t_max_y += t_delta_y;
                cy += step_y;
                t
            } else {
                let t = t_max_z;
                t_max_z += t_delta_z;
                cz += step_z;
                t
            };

            if t_curr > limit {
                break;
            }
            t_enter = t_curr;
        }
    }
}