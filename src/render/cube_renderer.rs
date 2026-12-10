use super::buffer::{MeshBuffer, Vertex};

pub struct CubeRenderer {
    mesh: MeshBuffer,
}

impl CubeRenderer {
    pub fn new() -> Self {
        let half = 0.5f32;
        let c = [1.0, 1.0, 1.0, 1.0];
        let norm_px = [1.0, 0.0, 0.0];
        let norm_nx = [-1.0, 0.0, 0.0];
        let norm_py = [0.0, 1.0, 0.0];
        let norm_ny = [0.0, -1.0, 0.0];
        let norm_pz = [0.0, 0.0, 1.0];
        let norm_nz = [0.0, 0.0, -1.0];

        let p0 = [-half, -half,  half];
        let p1 = [ half, -half,  half];
        let p2 = [ half,  half,  half];
        let p3 = [-half,  half,  half];
        let p4 = [ half, -half, -half];
        let p5 = [-half, -half, -half];
        let p6 = [-half,  half, -half];
        let p7 = [ half,  half, -half];

        let mut vertices = Vec::with_capacity(36);
        let mut add_quad = |v0: [f32; 3], v1: [f32; 3], v2: [f32; 3], v3: [f32; 3], n: [f32; 3]| {
            vertices.push(Vertex::new(v0, c, n, [0.0, 0.0], 0.0, 0.0, 0.0));
            vertices.push(Vertex::new(v1, c, n, [1.0, 0.0], 0.0, 0.0, 0.0));
            vertices.push(Vertex::new(v2, c, n, [1.0, 1.0], 0.0, 0.0, 0.0));

            vertices.push(Vertex::new(v0, c, n, [0.0, 0.0], 0.0, 0.0, 0.0));
            vertices.push(Vertex::new(v2, c, n, [1.0, 1.0], 0.0, 0.0, 0.0));
            vertices.push(Vertex::new(v3, c, n, [0.0, 1.0], 0.0, 0.0, 0.0));
        };

        // Front (+Z)
        add_quad(p0, p1, p2, p3, norm_pz);
        // Back (-Z)
        add_quad(p4, p5, p6, p7, norm_nz);
        // Top (+Y)
        add_quad(p3, p2, p7, p6, norm_py);
        // Bottom (-Y)
        add_quad(p5, p4, p1, p0, norm_ny);
        // Right (+X)
        add_quad(p1, p4, p7, p2, norm_px);
        // Left (-X)
        add_quad(p5, p0, p3, p6, norm_nx);

        Self {
            mesh: MeshBuffer::new(&vertices),
        }
    }

    pub fn draw(&self) {
        self.mesh.draw();
    }
}