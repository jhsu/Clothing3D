//! Drape a pattern on the form without a window and export it for Blender.
//!
//!     cargo run --release -p clothes3d-drape --example export_glb -- \
//!         examples/test/tshirt.json /tmp/tshirt.glb [fabric-preset] [seconds]
//!
//! A fabric preset given here (such as `denim`) goes on every piece that
//! isn't already cut from a fabric of its own. The drape runs until it
//! settles or for `seconds` of simulated time (default 8).

use std::time::{Duration, Instant};

use clothes3d_core::model::{DrapeForm, Pattern};
use clothes3d_drape::gltf::{ExportOptions, export_glb};
use clothes3d_drape::{DrapeSim, FabricPreset, SimSettings};

fn main() -> Result<(), String> {
    let mut gravity = true;
    let mut positional = Vec::new();
    for arg in std::env::args().skip(1) {
        if arg == "--no-gravity" {
            gravity = false;
        } else {
            positional.push(arg);
        }
    }
    let [input, output, rest @ ..] = positional.as_slice() else {
        return Err("usage: export_glb [--no-gravity] <pattern.json> <out.glb> [fabric-preset] [seconds]".into());
    };
    let text = std::fs::read_to_string(input).map_err(|e| format!("{input}: {e}"))?;
    let mut pattern: Pattern = serde_json::from_str(&text).map_err(|e| format!("{input}: {e}"))?;
    pattern.assign_piece_ids();
    if let Some(slug) = rest.first().filter(|s| !s.is_empty()) {
        for pi in 0..pattern.pieces.len() {
            if pattern.pieces[pi].fabric.is_none() && !pattern.set_piece_fabric(pi, Some(slug)) {
                let known: Vec<_> = clothes3d_core::fabric::presets().iter().map(|p| p.slug).collect();
                return Err(format!("no preset {slug:?}; try one of {}", known.join(", ")));
            }
        }
    }
    let seconds: f64 = rest.get(1).and_then(|s| s.parse().ok()).unwrap_or(8.0);

    let settings = SimSettings { gravity, ..SimSettings::default() };
    let mut sim = DrapeSim::new(|| {}, FabricPreset::default(), settings);
    sim.update_pattern(&pattern);
    let started = Instant::now();
    let frame = loop {
        std::thread::sleep(Duration::from_millis(100));
        let f = sim.frame();
        if f.settled_after.is_some() || f.sim_time >= seconds || started.elapsed() > Duration::from_secs(600) {
            break f;
        }
    };
    eprintln!(
        "draped {:.1} s of cloth in {:.1} s ({})",
        frame.sim_time,
        started.elapsed().as_secs_f64(),
        if frame.settled_after.is_some() { "settled" } else { "still moving" }
    );
    let base_dir = std::path::Path::new(input).parent();
    let opts = ExportOptions {
        default_fabric: FabricPreset::default().def(),
        dress_form: pattern.form == DrapeForm::DressForm,
        base_dir,
    };
    let out = export_glb(&pattern, &frame, &opts)?;
    for w in &out.warnings {
        eprintln!("warning: {w}");
    }
    std::fs::write(output, &out.glb).map_err(|e| format!("{output}: {e}"))?;
    eprintln!("wrote {} piece(s), {} KB, to {output}", out.pieces, out.glb.len() / 1024);
    Ok(())
}
