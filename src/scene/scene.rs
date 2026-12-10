use glam::Vec3;
use std::collections::HashMap;

use super::entity::{Entity, EntitySnapshot};
use super::spatial_grid::SpatialGrid;
use super::undo::{UndoAction, UndoStack};
use crate::math::{sat_polyhedron_vs_polyhedron, Aabb, Ray};

pub struct Scene {
    pub entities: Vec<Entity>,
    pub spatial_grid: SpatialGrid,
    pub undo_stack: UndoStack,
    pub active_subspace: u8,
}

impl Scene {
    pub fn new() -> Self {
        Self {
            entities: Vec::new(),
            spatial_grid: SpatialGrid::new(),
            undo_stack: UndoStack::new(100),
            active_subspace: 0,
        }
    }

    pub fn add_entity(&mut self, ent: Entity, record_undo: bool) {
        if record_undo {
            let snap = ent.to_snapshot();
            self.undo_stack.push(UndoAction {
                added: vec![snap],
                removed: Vec::new(),
                modified: Vec::new(),
            });
        }
        self.entities.push(ent);
        self.rebuild_spatial_grid();
    }

    pub fn get_entity_by_uid(&self, uid: &str) -> Option<&Entity> {
        self.entities.iter().find(|e| e.uid == uid)
    }

    pub fn get_entity_by_uid_mut(&mut self, uid: &str) -> Option<&mut Entity> {
        self.entities.iter_mut().find(|e| e.uid == uid)
    }

    pub fn rebuild_spatial_grid(&mut self) {
        self.spatial_grid.build(&self.entities);
    }

    #[inline]
    fn check_entity_ray(
        &self,
        subspace: u8,
        idx: usize,
        ray: &Ray,
        ignore_holes: bool,
        ignore_transparent: bool,
        closest_dist: &mut f32,
        closest_idx: &mut Option<usize>,
        closest_normal: &mut Vec3,
    ) {
        if idx >= self.entities.len() {
            return;
        }
        let ent = &self.entities[idx];
        if ent.subspace != subspace {
            return;
        }
        if ignore_holes && (ent.is_hole || ent.is_portal) {
            return;
        }
        if ignore_transparent {
            if ent.is_portal || ent.density < 0.99 || ent.has_any_transparent_face() {
                return;
            }
        }

        if ent.is_identity_rot() && !ent.is_poly() {
            let (mut b_min, mut b_max) = ent.get_aabb();
            if ent.is_hole {
                let height = b_max.y - b_min.y;
                if height < 0.5 {
                    let center_y = (b_min.y + b_max.y) * 0.5;
                    b_min.y = center_y - 0.25;
                    b_max.y = center_y + 0.25;
                }
            } else if ent.is_portal {
                for ax in 0..3 {
                    if b_max[ax] - b_min[ax] < 0.08 {
                        let c = (b_min[ax] + b_max[ax]) * 0.5;
                        b_min[ax] = c - 0.04;
                        b_max[ax] = c + 0.04;
                    }
                }
            }

            let aabb = Aabb::new(b_min, b_max);
            if let Some((dist, _point, normal)) = aabb.intersects_ray(ray) {
                if dist < *closest_dist {
                    *closest_dist = dist;
                    *closest_idx = Some(idx);
                    *closest_normal = normal;
                }
            }
        } else {
            let mut extra_half = Vec3::ZERO;
            if ent.is_hole && ent.scale.y < 0.5 {
                extra_half.y = 0.25 - ent.scale.y * 0.5;
            } else if ent.is_portal {
                for ax in 0..3 {
                    if ent.scale[ax] < 0.08 {
                        extra_half[ax] = 0.04 - ent.scale[ax] * 0.5;
                    }
                }
            }
            if let Some((dist, _point, normal, _face_idx)) = ent.raycast_shape(ray, extra_half) {
                if dist < *closest_dist {
                    *closest_dist = dist;
                    *closest_idx = Some(idx);
                    *closest_normal = normal;
                }
            }
        }
    }

    pub fn raycast_filtered_in_subspace(
        &self,
        subspace: u8,
        ray: &Ray,
        ignore_holes: bool,
        ignore_transparent: bool,
        candidate_indices: Option<&[usize]>,
    ) -> Option<(usize, f32, Vec3)> {
        let mut closest_dist = f32::INFINITY;
        let mut closest_idx = None;
        let mut closest_normal = Vec3::ZERO;

        match candidate_indices {
            Some(indices) => {
                for &idx in indices {
                    self.check_entity_ray(
                        subspace,
                        idx,
                        ray,
                        ignore_holes,
                        ignore_transparent,
                        &mut closest_dist,
                        &mut closest_idx,
                        &mut closest_normal,
                    );
                }
            }
            None => {
                for idx in 0..self.entities.len() {
                    self.check_entity_ray(
                        subspace,
                        idx,
                        ray,
                        ignore_holes,
                        ignore_transparent,
                        &mut closest_dist,
                        &mut closest_idx,
                        &mut closest_normal,
                    );
                }
            }
        }

        closest_idx.map(|idx| (idx, closest_dist, closest_normal))
    }

    pub fn raycast_filtered(
        &self,
        ray: &Ray,
        ignore_holes: bool,
        ignore_transparent: bool,
        candidate_indices: Option<&[usize]>,
    ) -> Option<(usize, f32, Vec3)> {
        self.raycast_filtered_in_subspace(
            self.active_subspace,
            ray,
            ignore_holes,
            ignore_transparent,
            candidate_indices,
        )
    }

    pub fn raycast(
        &self,
        ray: &Ray,
        ignore_holes: bool,
        candidate_indices: Option<&[usize]>,
    ) -> Option<(usize, f32, Vec3)> {
        self.raycast_filtered(ray, ignore_holes, false, candidate_indices)
    }

    #[inline]
    fn raycast_dda(
        &self,
        subspace: u8,
        ray: &Ray,
        ignore_holes: bool,
        ignore_transparent: bool,
        max_dist: f32,
    ) -> Option<(usize, f32, Vec3)> {
        if self.entities.len() <= 48 {
            return self.raycast_filtered_in_subspace(subspace, ray, ignore_holes, ignore_transparent, None);
        }
        let mut closest_dist = f32::INFINITY;
        let mut closest_idx = None;
        let mut closest_normal = Vec3::ZERO;
        let pad = if ignore_holes { 0.0 } else { 0.5 };

        self.spatial_grid.traverse_ray_chunks_in_subspace(subspace, ray, max_dist, |indices, _t_enter| {
            for &idx in indices {
                self.check_entity_ray(
                    subspace,
                    idx,
                    ray,
                    ignore_holes,
                    ignore_transparent,
                    &mut closest_dist,
                    &mut closest_idx,
                    &mut closest_normal,
                );
            }
            if closest_dist.is_finite() {
                Some(closest_dist + pad)
            } else {
                None
            }
        });

        closest_idx.map(|idx| (idx, closest_dist, closest_normal))
    }

    pub fn raycast_fast(&self, ray: &Ray, ignore_holes: bool, max_dist: f32) -> Option<(usize, f32, Vec3)> {
        self.raycast_dda(self.active_subspace, ray, ignore_holes, false, max_dist)
    }

    pub fn raycast_opaque_in_subspace(&self, subspace: u8, ray: &Ray, max_dist: f32) -> Option<(usize, f32, Vec3)> {
        self.raycast_dda(subspace, ray, true, true, max_dist)
    }

    /// Рейкаст для взаимодействия с дверьми: у раздвижных дверей (DoorType::Slide) хитбокс
    /// увеличен в 2 раза (+50% с каждой стороны) по нормали к плоскости раздвижения,
    /// чтобы дверь, уехавшую в стену, можно было легко нажать и вернуть обратно.
    pub fn raycast_door_interaction(&self, ray: &Ray, max_dist: f32) -> Option<(usize, f32, Vec3)> {
        let sub = self.active_subspace;
        let base_hit = self.raycast_fast(ray, true, max_dist);
        let mut best_dist = base_hit.map_or(f32::INFINITY, |(_, d, _)| d);
        let mut best_idx = base_hit.map(|(i, _, _)| i);
        let mut best_normal = base_hit.map_or(Vec3::ZERO, |(_, _, n)| n);

        for (idx, ent) in self.entities.iter().enumerate() {
            if ent.subspace != sub || !ent.is_door || ent.door_type != super::entity::DoorType::Slide {
                continue;
            }
            let norm_axis = crate::tools::DoorManager::get_slide_normal_axis(ent, &self.entities);
            let hit_res = if ent.is_identity_rot() {
                let mut half = ent.scale * 0.5;
                half[norm_axis] *= 2.0;
                let aabb = Aabb::new(ent.pos - half, ent.pos + half);
                aabb.intersects_ray(ray)
            } else {
                let mut extra = Vec3::ZERO;
                extra[norm_axis] = ent.scale[norm_axis] * 0.5;
                ent.raycast_obb(ray, extra).map(|(d, p, n, _)| (d, p, n))
            };
            if let Some((dist, _point, normal)) = hit_res {
                if dist <= max_dist && dist <= best_dist + 0.002 {
                    let is_better = dist < best_dist - 0.002
                        || best_idx.map_or(true, |bi| !self.entities[bi].is_door);
                    if is_better {
                        best_dist = dist;
                        best_idx = Some(idx);
                        best_normal = normal;
                    }
                }
            }
        }

        best_idx.map(|idx| (idx, best_dist, best_normal))
    }

    pub fn push_modification(
        &mut self,
        before_states: &HashMap<String, EntitySnapshot>,
        after_states: &HashMap<String, EntitySnapshot>,
    ) {
        let mut mod_list = Vec::new();
        for (uid, before) in before_states {
            if let Some(after) = after_states.get(uid) {
                if before != after {
                    mod_list.push((uid.clone(), before.clone(), after.clone()));
                }
            }
        }
        if !mod_list.is_empty() {
            self.undo_stack.push(UndoAction {
                added: Vec::new(),
                removed: Vec::new(),
                modified: mod_list,
            });
        }
    }

    pub fn push_transaction(
        &mut self,
        added_ents: &[Entity],
        removed_ents: &[Entity],
        modified_triplets: &[(String, EntitySnapshot, EntitySnapshot)],
    ) {
        self.undo_stack.push(UndoAction {
            added: added_ents.iter().map(|e| e.to_snapshot()).collect(),
            removed: removed_ents.iter().map(|e| e.to_snapshot()).collect(),
            modified: modified_triplets.to_vec(),
        });
    }

    pub fn undo(&mut self) -> Vec<String> {
        let mut affected_uids = Vec::new();
        if let Some(action) = self.undo_stack.undo_stack.pop() {
            for s in &action.added {
                if let Some(pos) = self.entities.iter().position(|e| e.uid == s.uid) {
                    affected_uids.push(s.uid.clone());
                    self.entities.remove(pos);
                }
            }
            for s in &action.removed {
                let ent = Entity::from_snapshot(s);
                affected_uids.push(s.uid.clone());
                self.entities.push(ent);
            }
            for (uid, before, _) in &action.modified {
                if let Some(ent) = self.get_entity_by_uid_mut(uid) {
                    affected_uids.push(uid.clone());
                    ent.update_from_snapshot(before);
                }
            }
            self.undo_stack.redo_stack.push(action);
            self.rebuild_spatial_grid();
        }
        affected_uids
    }

    pub fn redo(&mut self) -> Vec<String> {
        let mut affected_uids = Vec::new();
        if let Some(action) = self.undo_stack.redo_stack.pop() {
            for s in &action.added {
                let ent = Entity::from_snapshot(s);
                affected_uids.push(s.uid.clone());
                self.entities.push(ent);
            }
            for s in &action.removed {
                if let Some(pos) = self.entities.iter().position(|e| e.uid == s.uid) {
                    affected_uids.push(s.uid.clone());
                    self.entities.remove(pos);
                }
            }
            for (uid, _, after) in &action.modified {
                if let Some(ent) = self.get_entity_by_uid_mut(uid) {
                    affected_uids.push(uid.clone());
                    ent.update_from_snapshot(after);
                }
            }
            self.undo_stack.undo_stack.push(action);
            self.rebuild_spatial_grid();
        }
        affected_uids
    }

    pub fn find_connected_entities(&self, target_uid: &str) -> Vec<Entity> {
        let target = match self.get_entity_by_uid(target_uid) {
            Some(e) => e.clone(),
            None => return Vec::new(),
        };

        let mut connected = vec![target.clone()];
        let mut to_process = vec![target.clone()];
        let mut processed_uids = std::collections::HashSet::new();

        if let Some(gid) = &target.group_id {
            for ent in &self.entities {
                if ent.group_id.as_ref() == Some(gid) && !connected.iter().any(|e| e.uid == ent.uid) {
                    connected.push(ent.clone());
                    to_process.push(ent.clone());
                }
            }
        }

        while let Some(current) = to_process.pop() {
            if !processed_uids.insert(current.uid.clone()) {
                continue;
            }

            let (min_c, max_c) = current.get_aabb();
            let margin = Vec3::splat(0.015);
            let min_c = min_c - margin;
            let max_c = max_c + margin;
            let cur_is_id = current.is_identity_rot();
            let cur_is_poly = current.is_poly();
            let cur_obb = if !cur_is_id && !cur_is_poly {
                Some(current.get_obb())
            } else {
                None
            };
            let cur_poly_data = if cur_is_poly {
                Some((
                    current.get_world_vertices(),
                    current.get_world_face_normals(),
                    current.get_world_edge_dirs(),
                ))
            } else {
                None
            };

            for other in &self.entities {
                if other.subspace != target.subspace
                    || other.is_hole
                    || other.is_portal
                    || connected.iter().any(|e| e.uid == other.uid)
                {
                    continue;
                }

                let (min_o, max_o) = other.get_aabb();
                if min_c.x < max_o.x && max_c.x > min_o.x
                    && min_c.y < max_o.y && max_c.y > min_o.y
                    && min_c.z < max_o.z && max_c.z > min_o.z
                {
                    let overlaps = if cur_is_poly || other.is_poly() {
                        let (cv, cn, ce) = if let Some((ref v, ref n, ref e)) = cur_poly_data {
                            (v.clone(), n.clone(), e.clone())
                        } else {
                            (
                                current.get_world_vertices(),
                                current.get_world_face_normals(),
                                current.get_world_edge_dirs(),
                            )
                        };
                        sat_polyhedron_vs_polyhedron(
                            &cv,
                            &cn,
                            &ce,
                            &other.get_world_vertices(),
                            &other.get_world_face_normals(),
                            &other.get_world_edge_dirs(),
                            0.015,
                        )
                    } else if cur_is_id && other.is_identity_rot() {
                        true
                    } else if let Some(ref c_obb) = cur_obb {
                        c_obb.sat_overlaps(&other.get_obb(), 0.015)
                    } else {
                        other.get_obb().sat_overlaps(&current.get_obb(), 0.015)
                    };
                    if overlaps {
                        connected.push(other.clone());
                        to_process.push(other.clone());
                    }
                }
            }
        }

        connected
    }

    pub fn clear(&mut self) {
        self.entities.clear();
        self.active_subspace = 0;
        self.spatial_grid.build(&self.entities);
        self.undo_stack.clear();
    }
}