use anterio::config::{
    MAX_CAM_MEDIA, MAX_GLASS_OCCLUDERS, MAX_LIGHT_PORTALS, MAX_MIRRORS, MAX_OCCLUDERS,
    MAX_POINT_LIGHTS, MAX_ROT_OCCLUDERS,
};
use anterio::math::Ray;
use anterio::render::{build_default_frag_shader, TextureManager};
use anterio::scene::{ChunkMeshBuilder, Entity, LightWorker, Scene};
use glam::Vec3;
use std::time::Instant;

#[test]
fn test_shader_constant_register_budget() {
    assert!(MAX_MIRRORS > 100);
    let frag_src = build_default_frag_shader();

    assert!(frag_src.contains("uniform vec4 uLightPosRange[NR_POINT_LIGHTS]"));
    assert!(frag_src.contains("uniform vec4 uLightColor[NR_POINT_LIGHTS]"));
    assert!(frag_src.contains("uniform vec4 uLightAtten[NR_POINT_LIGHTS]"));
    assert!(frag_src.contains("uniform ivec3 uLightBoxData[NR_POINT_LIGHTS]"));
    assert!(frag_src.contains("uniform vec3 uOccBoundsMin"));
    assert!(frag_src.contains("uniform vec3 uOccBoundsMax"));
    assert!(frag_src.contains("uniform int uIsReflectionPass"));
    assert!(frag_src.contains("uniform sampler2D uMirrorDataTex"));
    assert!(!frag_src.contains("uniform vec3 uMirrorPos["));
    assert!(!frag_src.contains("uniform vec3 uMirrorNormal["));
    assert!(!frag_src.contains("uniform vec2 uMirrorUVScale["));
    assert!(!frag_src.contains("uniform int uBounceLayer["));

    let estimated_vec4_regs = 3 * MAX_OCCLUDERS
        + 7 * MAX_ROT_OCCLUDERS
        + 3 * MAX_GLASS_OCCLUDERS
        + 4 * MAX_CAM_MEDIA
        + 4 * MAX_LIGHT_PORTALS
        + 4 * MAX_POINT_LIGHTS
        + 25;
    assert!(
        estimated_vec4_regs < 700,
        "Shader constant register footprint too large ({} >= 700, risk of C6020 on NVIDIA)",
        estimated_vec4_regs
    );
}

#[test]
fn test_light_worker_parallel_2000_entities_latency() {
    let mut entities = Vec::with_capacity(2000);
    for i in 0..2000 {
        let x = ((i % 40) as f32 - 20.0) * 2.5;
        let z = ((i / 40) as f32 - 25.0) * 2.5;
        let mut ent = Entity::new(Vec3::new(x, 1.5, z), Vec3::new(1.5, 3.0, 0.2));
        if i % 40 == 0 {
            ent.faces_colors = [[1.0, 0.85, 0.5, 1.0, 0.9, 0.0]; 6];
        }
        entities.push(ent);
    }

    let lw = LightWorker::new();
    let t0 = Instant::now();
    lw.sync_now(&entities, Vec3::new(0.0, 1.8, 0.0), &[]);
    let elapsed_ms = t0.elapsed().as_secs_f32() * 1000.0;

    let state = lw.state.read();
    assert!(!state.occluders.is_empty());
    assert!(!state.visible_lights.is_empty());
    assert_eq!(state.light_box_data.len(), state.visible_lights.len());
    assert!(
        elapsed_ms < 50.0,
        "LightWorker sync_now on 2000 entities took too long: {:.2} ms",
        elapsed_ms
    );
}

#[test]
fn test_chunk_mesh_builder_dense_500_entities() {
    let mut entities = Vec::with_capacity(500);
    for i in 0..500 {
        let x = (i % 10) as f32 * 1.0;
        let y = ((i / 10) % 5) as f32 * 1.0;
        let z = (i / 50) as f32 * 1.0;
        entities.push(Entity::new(Vec3::new(x, y, z), Vec3::splat(0.8)));
    }

    let mut tex_mgr = TextureManager::new();
    let t0 = Instant::now();
    let batches = ChunkMeshBuilder::build_chunk_data_with_neighbors_and_lm(
        &entities,
        &entities,
        &mut tex_mgr,
        &anterio::render::LightmapLayout::empty(),
    );
    let elapsed_ms = t0.elapsed().as_secs_f32() * 1000.0;

    assert!(!batches.is_empty());
    assert!(
        elapsed_ms < 100.0,
        "ChunkMeshBuilder on 500 entities took too long: {:.2} ms",
        elapsed_ms
    );
}

#[test]
fn test_spatial_grid_raycast_2000_entities_speed() {
    let mut scene = Scene::new();
    for i in 0..2000 {
        let x = ((i % 45) as f32 - 22.0) * 2.0;
        let z = ((i / 45) as f32 - 22.0) * 2.0;
        scene.entities.push(Entity::new(Vec3::new(x, 1.0, z), Vec3::new(1.0, 2.0, 1.0)));
    }
    scene.rebuild_spatial_grid();

    let ray = Ray::new(Vec3::new(0.0, 1.0, 50.0), Vec3::NEG_Z);
    let t0 = Instant::now();
    for _ in 0..1000 {
        let _ = scene.raycast_fast(&ray, true, 120.0);
    }
    let total_ms = t0.elapsed().as_secs_f32() * 1000.0;

    assert!(
        total_ms < 80.0,
        "1000 fast raycasts over 2000 entities took too long: {:.2} ms",
        total_ms
    );
}