use std::time::Instant;

pub const GPU_STAGE_REFLECTIONS: usize = 0;
pub const GPU_STAGE_SKY: usize = 1;
pub const GPU_STAGE_OPAQUE: usize = 2;
pub const GPU_STAGE_FLOOR: usize = 3;
pub const GPU_STAGE_TRANS: usize = 4;
pub const GPU_STAGE_UI: usize = 5;
pub const NUM_GPU_STAGES: usize = 6;

const PROF_RING_SLOTS: usize = 5;

pub struct FrameProfiler {
    pub enabled: bool,
    queries: [[u32; NUM_GPU_STAGES]; PROF_RING_SLOTS],
    recorded: [[bool; NUM_GPU_STAGES]; PROF_RING_SLOTS],
    read_slot: [usize; NUM_GPU_STAGES],
    initialized: bool,
    frame_idx: usize,
    active_stage: Option<usize>,

    pub gpu_ms: [f32; NUM_GPU_STAGES],
    pub cpu_update_ms: f32,
    pub cpu_refl_ms: f32,
    pub cpu_main_ms: f32,
    pub cpu_ui_ms: f32,
    pub cpu_swap_ms: f32,
    pub total_frame_ms: f32,

    pub active_mirrors: usize,
    pub occluders_count: usize,
    pub lights_count: usize,
    pub visible_chunks: usize,

    frame_start: Instant,
}

impl FrameProfiler {
    pub fn new() -> Self {
        Self {
            enabled: false,
            queries: [[0; NUM_GPU_STAGES]; PROF_RING_SLOTS],
            recorded: [[false; NUM_GPU_STAGES]; PROF_RING_SLOTS],
            read_slot: [0; NUM_GPU_STAGES],
            initialized: false,
            frame_idx: 0,
            active_stage: None,
            gpu_ms: [0.0; NUM_GPU_STAGES],
            cpu_update_ms: 0.0,
            cpu_refl_ms: 0.0,
            cpu_main_ms: 0.0,
            cpu_ui_ms: 0.0,
            cpu_swap_ms: 0.0,
            total_frame_ms: 16.6,
            active_mirrors: 0,
            occluders_count: 0,
            lights_count: 0,
            visible_chunks: 0,
            frame_start: Instant::now(),
        }
    }

    fn ensure_init(&mut self) {
        if self.initialized || !gl::GenQueries::is_loaded() {
            return;
        }
        unsafe {
            for slot in 0..PROF_RING_SLOTS {
                gl::GenQueries(NUM_GPU_STAGES as i32, self.queries[slot].as_mut_ptr());
            }
        }
        self.initialized = true;
    }

    pub fn begin_frame(&mut self) {
        self.frame_start = Instant::now();
        if !self.enabled {
            return;
        }
        self.ensure_init();
        if !self.initialized {
            return;
        }

        for stage in 0..NUM_GPU_STAGES {
            for _ in 0..PROF_RING_SLOTS {
                let r_slot = self.read_slot[stage];
                if !self.recorded[r_slot][stage] {
                    break;
                }
                let q = self.queries[r_slot][stage];
                let mut avail: i32 = 0;
                unsafe {
                    gl::GetQueryObjectiv(q, gl::QUERY_RESULT_AVAILABLE, &mut avail);
                }
                if avail == 0 {
                    break;
                }
                let mut ns: u64 = 0;
                unsafe {
                    gl::GetQueryObjectui64v(q, gl::QUERY_RESULT, &mut ns);
                }
                let ms = ns as f32 / 1_000_000.0;
                self.gpu_ms[stage] = if self.gpu_ms[stage] == 0.0 {
                    ms
                } else {
                    self.gpu_ms[stage] * 0.75 + ms * 0.25
                };
                self.recorded[r_slot][stage] = false;
                self.read_slot[stage] = (r_slot + 1) % PROF_RING_SLOTS;
            }
        }
    }

    pub fn begin_gpu_stage(&mut self, stage: usize) {
        if !self.enabled || !self.initialized || stage >= NUM_GPU_STAGES || self.active_stage.is_some() {
            return;
        }
        let slot = self.frame_idx % PROF_RING_SLOTS;
        if self.recorded[slot][stage] {
            return;
        }
        let q = self.queries[slot][stage];
        unsafe {
            gl::BeginQuery(gl::TIME_ELAPSED, q);
        }
        self.active_stage = Some(stage);
    }

    pub fn end_gpu_stage(&mut self, stage: usize) {
        if self.active_stage != Some(stage) {
            return;
        }
        let slot = self.frame_idx % PROF_RING_SLOTS;
        unsafe {
            gl::EndQuery(gl::TIME_ELAPSED);
        }
        self.recorded[slot][stage] = true;
        self.active_stage = None;
    }

    pub fn end_frame(&mut self) {
        let elapsed_ms = self.frame_start.elapsed().as_secs_f32() * 1000.0;
        self.total_frame_ms = self.total_frame_ms * 0.9 + elapsed_ms * 0.1;
        if self.enabled && self.initialized {
            self.frame_idx = self.frame_idx.wrapping_add(1);
        }
    }

    #[inline]
    pub fn record_cpu(dst: &mut f32, ms: f32) {
        *dst = if *dst == 0.0 { ms } else { *dst * 0.85 + ms * 0.15 };
    }
}

impl Drop for FrameProfiler {
    fn drop(&mut self) {
        if self.initialized && gl::DeleteQueries::is_loaded() {
            unsafe {
                for slot in 0..PROF_RING_SLOTS {
                    gl::DeleteQueries(NUM_GPU_STAGES as i32, self.queries[slot].as_ptr());
                }
            }
            self.initialized = false;
        }
    }
}