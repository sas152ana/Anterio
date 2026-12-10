use glam::Vec3;

pub struct FpsCamera {
    pub pos: Vec3,
    pub visual_y: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub speed: f32,
    pub mouse_sensitivity: f32,
    pub front: Vec3,
    pub right: Vec3,
    pub up: Vec3,
}

impl FpsCamera {
    pub fn new(pos: Vec3) -> Self {
        let mut cam = Self {
            pos,
            visual_y: pos.y,
            yaw: -90.0,
            pitch: 0.0,
            speed: 5.0,
            mouse_sensitivity: 0.1,
            front: Vec3::NEG_Z,
            right: Vec3::X,
            up: Vec3::Y,
        };
        cam.update_vectors();
        cam
    }

    pub fn update_vectors(&mut self) {
        let yaw_rad = self.yaw.to_radians();
        let pitch_rad = self.pitch.to_radians();

        let front = Vec3::new(
            yaw_rad.cos() * pitch_rad.cos(),
            pitch_rad.sin(),
            yaw_rad.sin() * pitch_rad.cos(),
        );

        self.front = front.normalize_or_zero();
        self.right = self.front.cross(Vec3::Y).normalize_or_zero();
        self.up = self.right.cross(self.front).normalize_or_zero();
    }

    pub fn process_mouse(&mut self, dx: f32, dy: f32) {
        self.yaw += dx * self.mouse_sensitivity;
        self.pitch -= dy * self.mouse_sensitivity;
        self.pitch = self.pitch.clamp(-89.0, 89.0);
        self.update_vectors();
    }

    pub fn move_flying(
        &mut self,
        forward: bool,
        backward: bool,
        left: bool,
        right: bool,
        up: bool,
        down: bool,
        dt: f32,
    ) {
        let velocity = self.speed * dt;
        let flat_front = Vec3::new(self.front.x, 0.0, self.front.z).normalize_or_zero();
        let flat_right = self.right;

        if forward {
            self.pos += flat_front * velocity;
        }
        if backward {
            self.pos -= flat_front * velocity;
        }
        if right {
            self.pos += flat_right * velocity;
        }
        if left {
            self.pos -= flat_right * velocity;
        }
        if up {
            self.pos += Vec3::Y * velocity;
        }
        if down {
            self.pos -= Vec3::Y * velocity;
        }

        self.visual_y = self.pos.y;
    }

    pub fn update_smooth_y(&mut self, dt: f32, speed: f32) {
        let diff = self.pos.y - self.visual_y;
        if diff.abs() > 20.0 {
            self.visual_y = self.pos.y;
        } else {
            self.visual_y += diff * speed * dt;
        }
    }

    pub fn adjust_creative_speed(&mut self, y_delta: f32) {
        if y_delta.abs() < 1e-5 {
            return;
        }
        let cur = self
            .speed
            .clamp(crate::config::CREATIVE_SPEED_MIN, crate::config::CREATIVE_SPEED_MAX);
        let step = if cur < 5.0 - 1e-3 || (cur <= 5.0 + 1e-3 && y_delta < 0.0) {
            0.5
        } else if cur < 20.0 - 1e-3 || (cur <= 20.0 + 1e-3 && y_delta < 0.0) {
            1.0
        } else if cur < 50.0 - 1e-3 || (cur <= 50.0 + 1e-3 && y_delta < 0.0) {
            2.5
        } else {
            5.0
        };
        let next = cur + y_delta * step;
        self.speed = ((next * 100.0).round() / 100.0)
            .clamp(crate::config::CREATIVE_SPEED_MIN, crate::config::CREATIVE_SPEED_MAX);
    }
}