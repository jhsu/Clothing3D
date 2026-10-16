//! Solver benchmark: four 600 × 700 mm panels dropped onto a sphere.
//! `RHO` sets the Chebyshev acceleration (default 0.9).
use clothes3d_core::mesh::{MeshOptions, mesh_pattern};
use clothes3d_core::model::{Pattern, Piece, Point, Vec2};
use clothes3d_sim::{Cloth, Collider, PieceSetup, Placement, SimParams};
use clothes3d_sim::glam::DVec3;
fn main() {
    let mut pat = Pattern::default();
    for _ in 0..4 {
        let mut p = Piece::new("p");
        for (x, y) in [(0.0, 0.0), (600.0, 0.0), (600.0, 700.0), (0.0, 700.0)] {
            p.points.push(Point::turn(Vec2::new(x - 300.0, y - 350.0)));
        }
        p.closed = true;
        pat.pieces.push(p);
    }
    for h in [20.0, 10.0] {
        let gm = mesh_pattern(&pat, &MeshOptions { edge_length: h });
        let setup: Vec<PieceSetup> = (0..4)
            .map(|k| PieceSetup {
                placement: Placement { origin: DVec3::new(0.0, 0.3 + 0.05 * k as f64, 0.0), x_axis: DVec3::X, y_axis: DVec3::NEG_Z },
                ..Default::default()
            })
            .collect();
        let mut c = Cloth::new(&gm, &setup, SimParams { acceleration: std::env::var("RHO").map_or(0.9, |r| r.parse().unwrap()), ..SimParams::default() });
        let cols = [Collider::Sphere { center: DVec3::ZERO, radius: 0.2 }];
        let t = std::time::Instant::now();
        for _ in 0..60 {
            c.step(&cols);
        }
        println!("{h} mm: {} vertices, {} colors, {:.1?} per step", c.positions().len(), c.color_count(), t.elapsed() / 60);
    }
}
