//! Export the draped garment as binary glTF (`.glb`), laid out for
//! Blender's importer.
//!
//! Each pattern piece becomes its own object under a "Garment" empty, in
//! metres with +Y up and the form facing +Z (glTF's own conventions, which
//! Blender turns into its Z-up on import). Every piece carries:
//!
//! - `TEXCOORD_0`, the cloth coordinates: metres across the weft and along
//!   the warp from the middle of the grain line (V flipped, as glTF images
//!   run top-down). A texture scaled to its real size repeats correctly
//!   and follows the grain on every piece, bias cuts included.
//! - `TEXCOORD_1`, the layout: the pattern as laid out on the table, fitted
//!   into the unit square, for baking or painting across pieces.
//! - `_SEAM` (1 on vertices sewn to another piece) and `_STRAIN` (the
//!   stretch around each vertex, 0.05 = 5%), as custom attributes.
//!
//! Each fabric becomes one material shared by its pieces: base color,
//! roughness, opacity and `KHR_materials_sheen`, with a print as a base
//! color texture sized by `KHR_texture_transform`. The fabric's whole
//! definition rides along in the material's `extras.clothes3d` (Blender
//! shows it as custom properties), so a tool on the other side can build a
//! richer, procedural material from the weave and thread count.

use std::collections::HashMap;
use std::path::Path;

use clothes3d_core::fabric::FabricDef;
use clothes3d_core::model::{DrapeForm, Pattern, Polycurve, Vec2};
use clothes3d_sim::glam::Vec3;
use serde_json::{Value, json};

use crate::DrapeFrame;
use crate::body;

const ARRAY_BUFFER: u32 = 34962;
const ELEMENT_ARRAY_BUFFER: u32 = 34963;
const FLOAT: u32 = 5126;
const UNSIGNED_INT: u32 = 5125;
const REPEAT: u32 = 10497;
const LINEAR: u32 = 9729;
const LINEAR_MIPMAP_LINEAR: u32 = 9987;

/// The form's color in the export: the drape view's.
const FORM: [u8; 3] = [0xE2, 0xDF, 0xD9];

pub struct ExportOptions<'a> {
    /// What pieces cut from no fabric of their own are made of.
    pub default_fabric: FabricDef,
    /// Include the dress form as an object of its own.
    pub dress_form: bool,
    /// Where print images with relative paths are found: the pattern
    /// file's folder.
    pub base_dir: Option<&'a Path>,
}

pub struct Export {
    pub glb: Vec<u8>,
    /// Pieces written.
    pub pieces: usize,
    /// Things left out, such as a print image that couldn't be read.
    pub warnings: Vec<String>,
}

/// Export `frame` as a `.glb` file at `path`, returning a user-facing status
/// message on both success and failure.
pub fn export_to(
    path: &Path,
    pattern: &Pattern,
    frame: &DrapeFrame,
    default_fabric: FabricDef,
    base_dir: Option<&Path>,
) -> Result<String, String> {
    let opts = ExportOptions {
        default_fabric,
        dress_form: pattern.form == DrapeForm::DressForm,
        base_dir,
    };
    let out = export_glb(pattern, frame, &opts).map_err(|e| format!("Export failed: {e}"))?;
    std::fs::write(path, &out.glb).map_err(|e| format!("Export failed: {e}"))?;
    if out.warnings.is_empty() {
        Ok(format!("Exported {} draped piece(s) to {}", out.pieces, path.display()))
    } else {
        Ok(format!("Exported {} draped piece(s) to {}; {}", out.pieces, path.display(), out.warnings.join("; ")))
    }
}

/// The garment in `frame`, draped from `pattern`, as a `.glb` file.
pub fn export_glb(pattern: &Pattern, frame: &DrapeFrame, opts: &ExportOptions) -> Result<Export, String> {
    if frame.positions.is_empty() || frame.flat.len() != frame.positions.len() {
        return Err("Nothing is draped yet: open a drape view and let the garment settle".into());
    }
    let mut gl = Builder::default();
    let mut warnings = Vec::new();

    // Pieces by the vertices they own.
    let mut by_piece: Vec<Vec<u32>> = vec![Vec::new(); pattern.pieces.len()];
    for (v, &pi) in frame.vertex_piece.iter().enumerate() {
        if let Some(list) = by_piece.get_mut(pi as usize) {
            list.push(v as u32);
        }
    }
    let mut piece_tris: Vec<Vec<[u32; 3]>> = vec![Vec::new(); pattern.pieces.len()];
    for t in &frame.triangles {
        if let Some(list) = frame.vertex_piece.get(t[0] as usize).and_then(|&pi| piece_tris.get_mut(pi as usize)) {
            list.push(*t);
        }
    }
    let seamed: std::collections::HashSet<u32> = frame.seam_edges.iter().flat_map(|&(_, a, b)| [a, b]).collect();
    let layout = Layout::new(pattern);

    let mut materials: Vec<Value> = Vec::new();
    let mut material_of: HashMap<u64, usize> = HashMap::new();
    let mut garment_children = Vec::new();
    let mut written = 0;
    for (pi, piece) in pattern.pieces.iter().enumerate() {
        let (verts, tris) = (&by_piece[pi], &piece_tris[pi]);
        if verts.is_empty() || tris.is_empty() {
            continue;
        }
        let fabric = pattern.fabric_of(pi).unwrap_or(&opts.default_fabric);
        let material = *material_of.entry(fabric.id).or_insert_with(|| {
            materials.push(material(&mut gl, fabric, opts.base_dir, &mut warnings));
            materials.len() - 1
        });

        let mut local = HashMap::with_capacity(verts.len());
        for (k, &v) in verts.iter().enumerate() {
            local.insert(v, k as u32);
        }
        let indices: Vec<u32> = tris.iter().flatten().map(|v| local[v]).collect();
        let positions: Vec<Vec3> = verts.iter().map(|&v| frame.positions[v as usize]).collect();
        let normals = normals(&positions, &indices);
        let flat = |v: u32| {
            let [x, y] = frame.flat[v as usize];
            Vec2::new(x as f64, y as f64)
        };
        let cloth: Vec<[f32; 2]> = verts.iter().map(|&v| {
            let [u, w] = piece.cloth_coords(flat(v));
            [u as f32, -w as f32]
        }).collect();
        let table: Vec<[f32; 2]> = verts.iter().map(|&v| layout.uv(flat(v))).collect();
        let seam: Vec<f32> = verts.iter().map(|v| if seamed.contains(v) { 1.0 } else { 0.0 }).collect();
        let strain: Vec<f32> = verts.iter().map(|&v| frame.strain.get(v as usize).copied().unwrap_or(0.0)).collect();

        let attributes = json!({
            "POSITION": gl.vec3(&positions, true),
            "NORMAL": gl.vec3(&normals, false),
            "TEXCOORD_0": gl.vec2(&cloth),
            "TEXCOORD_1": gl.vec2(&table),
            "_SEAM": gl.scalar(&seam),
            "_STRAIN": gl.scalar(&strain),
        });
        let indices = gl.indices(&indices);
        let mesh = gl.meshes.len();
        gl.meshes.push(json!({
            "name": piece.name,
            "primitives": [{ "attributes": attributes, "indices": indices, "material": material }],
        }));
        garment_children.push(gl.nodes.len());
        gl.nodes.push(json!({
            "name": piece.name,
            "mesh": mesh,
            "extras": { "clothes3d": {
                "piece_id": piece.id,
                "fabric": fabric.name,
                "grain_angle": piece.grain_line().angle(),
            }},
        }));
        written += 1;
    }
    if written == 0 {
        return Err("No draped pieces to export".into());
    }

    let mut roots = vec![gl.nodes.len()];
    gl.nodes.push(json!({ "name": "Garment", "children": garment_children }));
    if opts.dress_form {
        let form = body::mesh();
        let material = materials.len();
        let [r, g, b] = clothes3d_core::fabric::Rgb(FORM).linear();
        materials.push(json!({
            "name": "Dress form",
            "pbrMetallicRoughness": { "baseColorFactor": [r, g, b, 1.0], "metallicFactor": 0.0, "roughnessFactor": 0.9 },
        }));
        let attributes = json!({ "POSITION": gl.vec3(&form.positions, true), "NORMAL": gl.vec3(&form.normals, false) });
        let indices = gl.indices(&facing_out(&form.positions, &form.normals, &form.indices));
        let mesh = gl.meshes.len();
        gl.meshes.push(json!({
            "name": "Dress form",
            "primitives": [{ "attributes": attributes, "indices": indices, "material": material }],
        }));
        roots.push(gl.nodes.len());
        gl.nodes.push(json!({ "name": "Dress form", "mesh": mesh }));
    }

    let mut used = vec!["KHR_materials_sheen"];
    if !gl.textures.is_empty() {
        used.push("KHR_texture_transform");
    }
    let mut doc = json!({
        "asset": { "version": "2.0", "generator": concat!("clothes3d ", env!("CARGO_PKG_VERSION")) },
        "extensionsUsed": used,
        "scene": 0,
        "scenes": [{
            "name": "clothes3d",
            "nodes": roots,
            "extras": { "clothes3d": {
                "format": 1,
                "units": "m",
                "uv_maps": { "TEXCOORD_0": "cloth: metres across weft (U) and along warp (-V) from the grain line's middle", "TEXCOORD_1": "layout: pattern on the table fitted into 0..1" },
            }},
        }],
        "nodes": gl.nodes,
        "meshes": gl.meshes,
        "materials": materials,
        "accessors": gl.accessors,
        "bufferViews": gl.views,
        "buffers": [{ "byteLength": gl.bin.len() }],
    });
    if !gl.textures.is_empty() {
        doc["samplers"] = json!([{ "magFilter": LINEAR, "minFilter": LINEAR_MIPMAP_LINEAR, "wrapS": REPEAT, "wrapT": REPEAT }]);
        doc["images"] = Value::Array(gl.images);
        doc["textures"] = Value::Array(gl.textures);
    }
    Ok(Export { glb: glb(&doc, &gl.bin), pieces: written, warnings })
}

/// A fabric's glTF material, its print (if it can be read) embedded.
fn material(gl: &mut Builder, fabric: &FabricDef, base_dir: Option<&Path>, warnings: &mut Vec<String>) -> Value {
    let look = &fabric.look;
    let [r, g, b] = look.color.linear();
    let mut pbr = json!({
        "baseColorFactor": [r, g, b, look.opacity],
        "metallicFactor": 0.0,
        "roughnessFactor": look.roughness,
    });
    if let Some(print) = &look.print {
        let path = match base_dir {
            Some(dir) if Path::new(&print.image).is_relative() => dir.join(&print.image),
            _ => Path::new(&print.image).to_path_buf(),
        };
        let mime = match path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
            Some("png") => Some("image/png"),
            Some("jpg" | "jpeg") => Some("image/jpeg"),
            _ => None,
        };
        match (std::fs::read(&path), mime) {
            (Ok(bytes), Some(mime)) if print.width > 0.0 && print.height > 0.0 => {
                let view = gl.view(&bytes, None);
                gl.images.push(json!({ "name": print.image, "bufferView": view, "mimeType": mime }));
                let texture = gl.textures.len();
                gl.textures.push(json!({ "sampler": 0, "source": gl.images.len() - 1 }));
                // Cloth coordinates are metres; one repeat covers width × height mm.
                let scale = [1e3 / print.width, 1e3 / print.height];
                let offset = [-print.offset[0] / print.width, print.offset[1] / print.height];
                pbr["baseColorFactor"] = json!([1.0, 1.0, 1.0, look.opacity]);
                pbr["baseColorTexture"] = json!({
                    "index": texture,
                    "texCoord": 0,
                    "extensions": { "KHR_texture_transform": { "scale": scale, "offset": offset, "rotation": print.rotation.to_radians() } },
                });
            }
            (Ok(_), None) => warnings.push(format!("{}: print {} isn't PNG or JPEG", fabric.name, print.image)),
            (Ok(_), Some(_)) => warnings.push(format!("{}: print {} has no size", fabric.name, print.image)),
            (Err(e), _) => warnings.push(format!("{}: print {}: {e}", fabric.name, path.display())),
        }
    }
    let [sr, sg, sb] = look.sheen_color.linear();
    let mut m = json!({
        "name": fabric.name,
        "doubleSided": true,
        "pbrMetallicRoughness": pbr,
        "extensions": { "KHR_materials_sheen": { "sheenColorFactor": [sr, sg, sb], "sheenRoughnessFactor": look.sheen_roughness } },
        "extras": { "clothes3d": serde_json::to_value(fabric).unwrap_or(Value::Null) },
    });
    if look.opacity < 1.0 {
        m["alphaMode"] = json!("BLEND");
    }
    m
}

/// `indices` with each triangle wound counter-clockwise as seen from the
/// side its vertex normals point to, as glTF's front faces are. The drape
/// view draws both sides, so the form's mesh needn't care which way it winds.
fn facing_out(positions: &[Vec3], normals: &[Vec3], indices: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(indices.len());
    for &[i, j, k] in indices.as_chunks::<3>().0 {
        let [a, b, c] = [i, j, k].map(|v| positions[v as usize]);
        let face = (b - a).cross(c - a);
        let n: Vec3 = [i, j, k].iter().map(|&v| normals[v as usize]).sum();
        out.extend(if face.dot(n) < 0.0 { [i, k, j] } else { [i, j, k] });
    }
    out
}

/// Area-weighted vertex normals.
fn normals(positions: &[Vec3], indices: &[u32]) -> Vec<Vec3> {
    let mut n = vec![Vec3::ZERO; positions.len()];
    for t in indices.as_chunks::<3>().0 {
        let [a, b, c] = t.map(|i| positions[i as usize]);
        let face = (b - a).cross(c - a);
        for &i in t {
            n[i as usize] += face;
        }
    }
    n.into_iter().map(|v| v.normalize_or(Vec3::Y)).collect()
}

/// The pattern's table layout fitted into the unit square, top up.
struct Layout {
    lo: Vec2,
    top: f64,
    size: f64,
}

impl Layout {
    fn new(pattern: &Pattern) -> Self {
        let mut lo = Vec2::new(f64::MAX, f64::MAX);
        let mut hi = Vec2::new(f64::MIN, f64::MIN);
        for (a, b) in pattern.pieces.iter().filter(|p| p.closed).filter_map(|p| p.bounds()) {
            lo = Vec2::new(lo.x.min(a.x), lo.y.min(a.y));
            hi = Vec2::new(hi.x.max(b.x), hi.y.max(b.y));
        }
        if lo.x > hi.x {
            return Self { lo: Vec2::default(), top: 1.0, size: 1.0 };
        }
        Self { lo, top: hi.y, size: (hi.x - lo.x).max(hi.y - lo.y).max(1e-6) }
    }

    fn uv(&self, p: Vec2) -> [f32; 2] {
        [((p.x - self.lo.x) / self.size) as f32, ((self.top - p.y) / self.size) as f32]
    }
}

/// The document's arrays and its binary buffer, filled in as data is added.
#[derive(Default)]
struct Builder {
    bin: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
    meshes: Vec<Value>,
    nodes: Vec<Value>,
    images: Vec<Value>,
    textures: Vec<Value>,
}

impl Builder {
    fn view(&mut self, bytes: &[u8], target: Option<u32>) -> usize {
        while !self.bin.len().is_multiple_of(4) {
            self.bin.push(0);
        }
        let mut v = json!({ "buffer": 0, "byteOffset": self.bin.len(), "byteLength": bytes.len() });
        if let Some(t) = target {
            v["target"] = json!(t);
        }
        self.bin.extend_from_slice(bytes);
        self.views.push(v);
        self.views.len() - 1
    }

    fn floats(&mut self, data: &[f32], count: usize, kind: &str, bounds: Option<(Vec<f32>, Vec<f32>)>) -> usize {
        let bytes: Vec<u8> = data.iter().flat_map(|f| f.to_le_bytes()).collect();
        let view = self.view(&bytes, Some(ARRAY_BUFFER));
        let mut a = json!({ "bufferView": view, "componentType": FLOAT, "count": count, "type": kind });
        if let Some((min, max)) = bounds {
            a["min"] = json!(min);
            a["max"] = json!(max);
        }
        self.accessors.push(a);
        self.accessors.len() - 1
    }

    /// Positions need their bounds, by the spec.
    fn vec3(&mut self, v: &[Vec3], bounds: bool) -> usize {
        let data: Vec<f32> = v.iter().flat_map(|p| p.to_array()).collect();
        let b = bounds.then(|| {
            let lo = v.iter().copied().fold(Vec3::splat(f32::MAX), Vec3::min);
            let hi = v.iter().copied().fold(Vec3::splat(f32::MIN), Vec3::max);
            (lo.to_array().to_vec(), hi.to_array().to_vec())
        });
        self.floats(&data, v.len(), "VEC3", b)
    }

    fn vec2(&mut self, v: &[[f32; 2]]) -> usize {
        let data: Vec<f32> = v.iter().flatten().copied().collect();
        self.floats(&data, v.len(), "VEC2", None)
    }

    fn scalar(&mut self, v: &[f32]) -> usize {
        self.floats(v, v.len(), "SCALAR", None)
    }

    fn indices(&mut self, v: &[u32]) -> usize {
        let bytes: Vec<u8> = v.iter().flat_map(|i| i.to_le_bytes()).collect();
        let view = self.view(&bytes, Some(ELEMENT_ARRAY_BUFFER));
        self.accessors.push(json!({ "bufferView": view, "componentType": UNSIGNED_INT, "count": v.len(), "type": "SCALAR" }));
        self.accessors.len() - 1
    }
}

/// A GLB container: header, the JSON chunk padded with spaces, the binary
/// chunk padded with zeros.
fn glb(doc: &Value, bin: &[u8]) -> Vec<u8> {
    let mut json = serde_json::to_vec(doc).expect("glTF JSON");
    while !json.len().is_multiple_of(4) {
        json.push(b' ');
    }
    let mut bin = bin.to_vec();
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let total = 12 + 8 + json.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use clothes3d_core::model::{Piece, Point};

    fn rect(name: &str, x: f64) -> Piece {
        let mut p = Piece::new(name);
        for (px, py) in [(x, 0.0), (x + 100.0, 0.0), (x + 100.0, 200.0), (x, 200.0)] {
            p.points.push(Point::turn(Vec2::new(px, py)));
        }
        p.closed = true;
        p
    }

    /// Two flat pieces standing in for a drape: piece 0 a quad, piece 1
    /// another, the second cut from denim.
    fn scene() -> (Pattern, DrapeFrame) {
        let mut pattern = Pattern { pieces: vec![rect("Front", 0.0), rect("Back", 200.0)], ..Default::default() };
        assert!(pattern.set_piece_fabric(1, Some("denim")));
        let flat = [[0.0, 0.0], [100.0, 0.0], [100.0, 200.0], [0.0, 200.0]];
        let mut frame = DrapeFrame::default();
        for pi in 0..2u32 {
            for [x, y] in flat {
                let x = x + 200.0 * pi as f32;
                frame.positions.push(Vec3::new(x * 1e-3, y * 1e-3, 0.0));
                frame.flat.push([x, y]);
                frame.vertex_piece.push(pi);
                frame.strain.push(0.01);
            }
            let b = pi * 4;
            frame.triangles.extend([[b, b + 1, b + 2], [b, b + 2, b + 3]]);
        }
        frame.seam_edges.push((0, 1, 2));
        (pattern, frame)
    }

    fn parse(glb: &[u8]) -> (Value, &[u8]) {
        assert_eq!(&glb[0..4], b"glTF");
        let u32_at = |i: usize| u32::from_le_bytes(glb[i..i + 4].try_into().unwrap()) as usize;
        assert_eq!(u32_at(8), glb.len());
        let json_len = u32_at(12);
        assert_eq!(&glb[16..20], b"JSON");
        let doc = serde_json::from_slice(&glb[20..20 + json_len]).unwrap();
        let bin_at = 20 + json_len;
        assert_eq!(&glb[bin_at + 4..bin_at + 8], b"BIN\0");
        (doc, &glb[bin_at + 8..bin_at + 8 + u32_at(bin_at)])
    }

    fn opts() -> ExportOptions<'static> {
        ExportOptions { default_fabric: crate::FabricPreset::CottonPoplin.def(), dress_form: true, base_dir: None }
    }

    #[test]
    fn pieces_become_objects_with_their_fabric_materials() {
        let (pattern, frame) = scene();
        let out = export_glb(&pattern, &frame, &opts()).unwrap();
        assert_eq!(out.pieces, 2);
        let (doc, bin) = parse(&out.glb);
        let names: Vec<&str> = doc["nodes"].as_array().unwrap().iter().map(|n| n["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["Front", "Back", "Garment", "Dress form"]);
        let materials = doc["materials"].as_array().unwrap();
        assert_eq!(materials[0]["name"], "Cotton poplin");
        assert_eq!(materials[1]["name"], "Denim");
        assert_eq!(materials[1]["extras"]["clothes3d"]["look"]["weave"], "twill");
        assert!(materials[1]["extensions"]["KHR_materials_sheen"].is_object());
        assert_eq!(doc["buffers"][0]["byteLength"].as_u64().unwrap() as usize, bin.len());
        // Every accessor fits in its view, and every view in the buffer.
        for a in doc["accessors"].as_array().unwrap() {
            let view = &doc["bufferViews"][a["bufferView"].as_u64().unwrap() as usize];
            let per = match a["type"].as_str().unwrap() { "VEC3" => 12, "VEC2" => 8, _ => 4 };
            assert_eq!(a["count"].as_u64().unwrap() * per, view["byteLength"].as_u64().unwrap());
            assert!(view["byteOffset"].as_u64().unwrap() + view["byteLength"].as_u64().unwrap() <= bin.len() as u64);
        }
    }

    #[test]
    fn cloth_coordinates_are_metres_along_the_grain() {
        let (mut pattern, frame) = scene();
        // Turn the front's grain to the bias: its coordinates turn with it.
        pattern.pieces[0].grain = Some(pattern.pieces[0].grain_line().at_angle(90.0));
        let out = export_glb(&pattern, &frame, &opts()).unwrap();
        let (doc, bin) = parse(&out.glb);
        let read = |accessor: &Value| -> Vec<f32> {
            let a = &doc["accessors"][accessor.as_u64().unwrap() as usize];
            let v = &doc["bufferViews"][a["bufferView"].as_u64().unwrap() as usize];
            let (o, l) = (v["byteOffset"].as_u64().unwrap() as usize, v["byteLength"].as_u64().unwrap() as usize);
            bin[o..o + l].as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect()
        };
        let attrs = |m: usize| doc["meshes"][m]["primitives"][0]["attributes"].clone();
        // Back: straight grain through (250, 100). Its corner (200, 0) is
        // 5 cm across the weft and 10 cm down the warp.
        let back = read(&attrs(1)["TEXCOORD_0"]);
        assert!((back[0] + 0.05).abs() < 1e-6 && (back[1] - 0.1).abs() < 1e-6, "{back:?}");
        // Front, grain turned a quarter: the table's x now runs along the warp.
        let front = read(&attrs(0)["TEXCOORD_0"]);
        let (u0, v0, u1, v1) = (front[0], front[1], front[2], front[3]);
        assert!((u1 - u0).abs() < 1e-6 && ((v1 - v0).abs() - 0.1).abs() < 1e-6, "{front:?}");
        // Layout: the pieces span 300 mm, the back starting 200 mm in.
        let layout = read(&attrs(1)["TEXCOORD_1"]);
        assert!((layout[0] - 2.0 / 3.0).abs() < 1e-6, "{layout:?}");
        let seam = read(&attrs(0)["_SEAM"]);
        assert_eq!(seam, [0.0, 1.0, 1.0, 0.0]);
    }

    #[test]
    fn nothing_draped_is_an_error() {
        let (pattern, _) = scene();
        assert!(export_glb(&pattern, &DrapeFrame::default(), &opts()).is_err());
    }

    #[test]
    fn prints_are_embedded_and_sized() {
        let dir = std::env::temp_dir().join(format!("c3d-gltf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // The smallest PNG signature is enough: it's embedded, not decoded.
        std::fs::write(dir.join("dots.png"), b"\x89PNG\r\n\x1a\nfake").unwrap();
        let (mut pattern, frame) = scene();
        pattern.fabrics[0].look.print =
            Some(clothes3d_core::fabric::Print { image: "dots.png".into(), width: 50.0, height: 25.0, offset: [0.0, 0.0], rotation: 0.0 });
        let out = export_glb(&pattern, &frame, &ExportOptions { base_dir: Some(&dir), ..opts() }).unwrap();
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
        let (doc, _) = parse(&out.glb);
        let tex = &doc["materials"][1]["pbrMetallicRoughness"]["baseColorTexture"];
        assert_eq!(tex["extensions"]["KHR_texture_transform"]["scale"], json!([20.0, 40.0]));
        assert_eq!(doc["images"][0]["mimeType"], "image/png");
        assert!(doc["extensionsUsed"].as_array().unwrap().contains(&json!("KHR_texture_transform")));
        // A missing image is left out, with a warning.
        pattern.fabrics[0].look.print.as_mut().unwrap().image = "gone.png".into();
        let out = export_glb(&pattern, &frame, &ExportOptions { base_dir: Some(&dir), ..opts() }).unwrap();
        assert_eq!(out.warnings.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}
