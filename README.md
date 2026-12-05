# clothes3d

A Rust pattern editor for drafting and sewing garment patterns.
Phase 1: a 2D pattern viewport for drafting pieces with points.

## Run

    cargo run --release -- [pattern.json]

Try `cargo run -- examples/bodice.json` or `examples/sewing.json`.

The repo is a Cargo workspace; the desktop app is `crates/clothes3d-app`
(package and binary `clothes3d`, built on [Rune](vendor/rune)), and plain
`cargo run` / `cargo build` target it. `cargo test --workspace` runs every
crate's tests. `assets/clothes3d.desktop` and `assets/clothes3d.svg` install
it as a desktop application.

The working session (pattern, file, fabric and drape settings) is saved to
`$XDG_DATA_HOME/clothes3d/rune-session.json` as you edit and restored on the
next launch. A file passed on the command line takes precedence.

Application settings (units, inch fractions or decimals, length labels,
snapping, seam tolerance, drafting defaults, interface size, the MCP server)
are separate from the pattern: open the inspector's **Settings** tab
(Ctrl+,). They're saved to `$XDG_CONFIG_HOME/clothes3d/settings.json`
(default `~/.config/clothes3d/settings.json`).

## Controls

Every command is in the command palette (**Ctrl+K**): fuzzy-find it, ↑/↓ to
pick, Enter to run. Commands that need a selection are greyed out. The
status bar says what clicks and keys do right now for the current tool.

| Action | Input |
|---|---|
| Pattern / sewing mode | Tab switches the toolbar between pattern tools and sewing tools |
| Panes | Each pane's corner bar switches it between the 2D pattern and the 3D drape, fits it, splits it right or down, or closes it; drag the bars between panes to resize. Each pane keeps its own camera; selection and tools are shared |
| Zoom / pan | mouse wheel zooms at the pointer; trackpad scroll pans, pinch (or Ctrl+wheel) zooms; middle-drag pans |
| Fit to pattern | F |
| Right-click menu | on an edge: Remove curvature, Insert point here, Select edge, delete its seams; anywhere: Fit, Command palette |
| Select tool | V — drag points, handles or pieces; click an edge to select it; double-click an edge to add a point, a point to toggle smooth; Ctrl+drag (or drag on empty canvas) box-selects; Shift adds |
| Nudge | arrow keys move the selection one grid step |
| Set a length | select an edge and type a length + Enter, double-click its length label, or edit it in the inspector. Choose whether edits move the end or start point. Curved edges are solved for arc length |
| Edit curve tool | E — drag an edge to bend it through the pointer; double-click to straighten; drag handles to shape (Alt breaks a smooth point) |
| Draw tool | P — click to place points (or type a length + Enter), click the first point or Enter to close, Esc to leave it open |
| Add point tool | A — click an outline or internal line to insert a point |
| Internal line tool | I — draw a line inside a piece (stitch, fold, mark, lengthen/shorten, cutout); double-click for a drill hole |
| Dart tool | T — click where it opens on the outline, then its tip; type a width |
| Notch / drill hole tools | N / D — notches on a sewn edge get their match on the other side |
| Toggle corner / smooth | C · Remove curvature: Shift+C · Clear handles: palette |
| Rotate / flip | R, Shift+R (90°), or any angle in the inspector · H, Shift+H |
| Duplicate | Ctrl+D · mirrored and linked: Ctrl+Shift+D |
| Unfold | select straight, collinear edges (Shift+click) and press U to mirror the piece across them; Shift+U keeps the halves linked |
| Free sewing | S — click start + end on one edge, then on the edge it's sewn to; the end snaps to the matching length (Alt places freely) |
| M:N sewing | M — click the edges of side A, Enter, side B, Enter: sewn in proportion |
| Walk edges | W — see below |
| Seams | V in sewing mode selects seams (Shift adds, drag a box); the inspector shows both lengths, flips or swaps sides, marks ease, deletes |
| Delete | Del / Backspace |
| Undo / redo | Ctrl+Z / Ctrl+Shift+Z, Ctrl+Y |
| Open / save | Ctrl+O / Ctrl+S, Save as Ctrl+Shift+S (JSON) |
| Drape | Space pauses / resumes; Restart drape and Toggle gravity in the palette |
| Interface size | Ctrl+Shift++ / Ctrl+Shift+- / Ctrl+0 |
| Seam allowance | Outlines are sew lines; allowance adds a cut line outside them. Select a closed piece and click **Add** under Allowance, then change its width; give a segment its own (0 for none, e.g. on a fold) in its card. Each corner's cut can be Auto, Sharp or Bevel (point card) |
| Export | Export DXF (AAMA/ASTM)… and Export draped garment for Blender (glTF)… in the palette |

## Drafting and checking

**Walk edges notch by notch** (W, sewing mode). Click the start and end of
one edge, then of the edge it's sewn to. The notches inside the two edges
pair up in order, and the inspector lists each span between them with both
lengths and the difference; the canvas marks each span. Mark a span as
intentional **ease**, or **fix A / fix B** to reshape that edge's part to the
other's length with its notches (and every other span) held in place.
Unpair a notch pair if it shouldn't meet. Enter sews one seam per span.
A seam's card has **Walk this seam** to check one already sewn.

**Linked copies** for linings, facings and the other side: in the piece
card, **Linked copy → Lining** (or **Mirrored**), or **Link to** an existing
piece of the same shape (moved, turned or flipped). Edits to the outline,
curves, notches, internal lines, drill holes and grain carry over; fabric,
3D placement and pins stay each piece's own, and so does seam allowance
while **Own seam allowance** is on. **Unlink** to let them diverge.

**Draft from the cut line**: draw the outline as the cut line, then in the
piece card choose how corners are handled (**Keep** every drawn corner
however sharp, **Auto**, or **Bevel**) and **Inset**: the outline moves in by
the allowance to become the sew line, and the cut line lands back where it
was drawn. Curves gain points where needed to follow within 0.1 mm.

**Mark guides**: select an edge with snap centers, placement lines and the
like beside it and click **From marks here** in its card. Place the guide on
another edge with **Place →** or **← Place** (which end it measures from);
marks always go on the inside, so the matching edge of a mirror-image piece
gets them mirrored. Move a guide mark on any piece, or edit it in the piece
card, and every placement follows; reshaping a piece moves its marks with
the edge.

## AI agents (MCP)

While the app runs it serves an [MCP](https://modelcontextprotocol.io) server
at `http://127.0.0.1:7333/mcp` (Streamable HTTP), so agents such as Codex,
opencode, Claude Code or t3code can edit the open pattern. Changes show up
live, each tool call is one undo step, and the status bar names the agent's
last edit. Turn it off or change the port in Settings → AI agents.
Only local connections are accepted, and requests from web pages are refused.

Codex (`~/.codex/config.toml`):

```toml
[mcp_servers.clothes3d]
url = "http://127.0.0.1:7333/mcp"
```

opencode (`opencode.json`):

```json
{ "mcp": { "clothes3d": { "type": "remote", "url": "http://127.0.0.1:7333/mcp" } } }
```

Claude Code: `claude mcp add --transport http clothes3d http://127.0.0.1:7333/mcp`.
t3code uses the MCP servers configured for the agent it runs.

Lengths use your display units (mm or inches), and every reply names them.
Agents can also spell out a unit: `"90mm"`, `"9 cm"`, `"3 1/2 in"`.

| Tool | Does |
|---|---|
| `get_pattern` | Pieces (size, perimeter, area, bounds) and seams with both edge lengths and tolerance check |
| `get_piece` | One piece's points, handles and segment lengths |
| `get_selection` | What you've selected, so "make this edge longer" works |
| `render` | PNG of the pattern or a piece, labeled with point / segment / seam indices and a scale bar |
| `add_piece`, `set_piece_points`, `remove_piece`, `duplicate_piece`, `rename_piece` | Pieces |
| `transform_piece`, `unfold_piece` | Flip / rotate / move; mirror across a fold |
| `move_point`, `insert_point`, `remove_point`, `set_point_kind` | Points |
| `set_handles`, `clear_handles`, `set_segment_handles`, `bend_segment`, `straighten_segment` | Curves |
| `set_segment_length` | Exact lengths (arc length on curves) |
| `add_seam`, `remove_seam`, `flip_seam`, `sew_many`, `set_seam_ease` | Sewing |
| `walk_edges`, `sew_walked`, `adjust_walk_span` | Check two edges notch by notch, sew them span by span, fix one span with its ends held |
| `duplicate_linked`, `link_pieces`, `unlink_piece` | Linked copies (linings, mirrored sides) |
| `inset_to_sew_line`, `set_cut_corner`, `set_seam_allowance` | Draft from the cut line; corner cuts |
| `guide_from_edge`, `place_guide`, `set_guide_marks`, `remove_guide` | Mark guides |
| `add_notch`, `remove_notch` | Notches; one on a sewn edge gets its match on the other side, and they're removed together |
| `set_grain` | Grain line angle (the drape's warp follows it) |
| `batch` | Several edits as one undo step; all or nothing |
| `undo`, `redo` | History |

Pieces can be named by index or name. Every edit replies with the updated
pieces and any seams on them that no longer match. The window has to be
open (not minimized) for tool calls to be answered.

## Model

Units are millimetres, Y up (matches DXF). Each piece is a polyline of
**turn points** (corners) and **curve points** (smoothly interpolated), which maps
directly onto DXF-AAMA/ASTM boundary layers (1 = boundary, 2 = turn points,
3 = curve points).

### DXF-AAMA/ASTM export

**Export DXF (AAMA/ASTM)…** (command palette) writes an ASCII DXF R12 file in the AAMA/ASTM D6673 layout:
one BLOCK per closed piece (inserted at the origin, so the layout is kept)
with the boundary POLYLINE and "Piece Name" / "Quantity" text on layer 1,
turn points on layer 2 and curve points on layer 3. Header text carries the
style name (the file name) and `Units: METRIC` (coordinates in mm).

Curved (Bézier) segments are densified: the sampled in-between vertices sit
on the boundary without a turn/curve marker. Open pieces are skipped and
listed in the status bar.

For a piece with seam allowance, the boundary on layer 1 is the cut line,
with its corners (turns over 10°) as turn points, and the outline goes on
layer 14 as the sew line.

Notches go on layer 4 as a short line cut in from the cut edge, and each
piece's grain line on layer 7.

#### Known shortcomings

Not yet validated in commercial pattern CAD (Gerber AccuMark, Optitex,
Lectra, Valentina, …); output has only been checked with the `ezdxf` reader.

Geometry
- Curves are sampled at a fixed 32 points per curved segment rather than to
  a tolerance, so files are larger than needed and very long curves may be
  coarse.
- Bézier handles are lost: the outline shape is kept, but re-importing would
  give sampled points, not editable curves. Readers that re-smooth unmarked
  vertices may shift curves slightly.
- A turn point with handles (smooth-looking but marked as a corner) is
  exported as a turn point.
- Outline winding direction is not normalized, and self-intersecting
  outlines are not detected.

Units and header
- `Units: METRIC` with coordinates in millimetres is assumed to be what
  readers expect; this is unverified. There is no `ENGLISH` (inch) option,
  and the app's mm/inch display setting is ignored.
- No separate AAMA vs ASTM flavor: one layout is written, without version,
  author, creation date/time or other ASTM-specific header text.
  "Sample Size" and "Grading Rule Table" are written empty.

Piece data
- Quantity is always 1; no size, category, material or fabric annotations.
- Text height is a fixed 5 mm and labels sit at the bounding-box center,
  which may fall outside concave pieces.
- Block names are reduced to ASCII letters, digits, `-` and `_` (and made
  unique); the original name is kept in the "Piece Name" text, with
  non-ASCII characters written as `\U+XXXX` escapes.

Not exported
- Seams / sewing information (AAMA has no equivalent).
- Mirror/fold lines (layer 6): fold lines go out with the other internal
  lines on layer 8.
- Open pieces (could become internal lines) and pieces with fewer than three
  points.
- Grading / multiple sizes.

DXF import is not implemented.

Seams store each edge as positions along a piece outline (segment + parameter),
so they follow the outline as points and pieces move.

## Fabrics and Blender export

Each closed piece can be cut from a fabric: select it and pick one under
**Fabric** in the inspector, or have an agent call
`set_piece_fabric`. Pieces without one drape as the default fabric chosen in
the drape settings. The built-in presets are cotton poplin, cotton jersey, rib
knit, linen, denim, cotton canvas, wool suiting, wool melton, silk charmeuse,
chiffon, velvet, lambskin leather, veg-tan leather, Cordura 1000D, strap webbing
and foam bag stabilizer. Each one sets how the cloth drapes (weight,
stretch, shear, bending, friction, thickness) and how it looks (color,
roughness, sheen, opacity, weave and thread count). The pattern file keeps
the fabrics it uses under `fabrics`, so they can be tweaked there, including
an optional `print` image repeated at a real size in mm.

**Export draped garment for Blender (glTF)…** (command palette) writes the drape as it stands to a `.glb`. Blender's
File → Import → glTF 2.0 brings in:

- one object per piece under a `Garment` empty, plus the `Dress form`;
- a material per fabric: Principled BSDF with base color, roughness,
  sheen and alpha, and a print as an image texture scaled to its real size;
- two UV maps: `UVMap` is the cloth coordinates, in metres across the
  weft and along the warp from the grain line, so any texture repeats at
  its real size and follows the grain. `UVMap.001` is the table layout
  fitted into 0–1, for baking;
- `_SEAM` (1 on sewn edges) and `_STRAIN` (stretch, 0.05 = 5%) attributes,
  usable with an Attribute node;
- the fabric's full definition as custom properties on each material
  (`clothes3d`), and piece id, fabric and grain angle on each object.

To export without the app:

    cargo run --release -p clothes3d-drape --example export_glb -- \
        pattern.json out.glb [fabric-preset] [seconds]

## Web / WebAssembly

The pattern model and sewing logic live in `crates/clothes3d-core`, which has
no UI or I/O dependencies. `crates/clothes3d-wasm` wraps it with
`wasm-bindgen` as a `PatternDoc` class for use in the browser:

    rustup target add wasm32-unknown-unknown
    wasm-pack build crates/clothes3d-wasm --target web   # → crates/clothes3d-wasm/pkg

```js
import init, { PatternDoc } from "./pkg/clothes3d_wasm.js";
await init();
const doc = PatternDoc.fromJson(await (await fetch("sewing.json")).text());
const outline = doc.flatten(0);   // Float64Array [x0, y0, x1, y1, ...] in mm, Y up
const mesh = doc.fillMesh(0);     // { vertices: Float64Array, indices: Uint32Array }
doc.insertPoint(0, 2, 0.5);       // seams stay attached
const json = doc.toJson();        // same format as the desktop app's files
const { text, skipped } = doc.toAamaDxf("style"); // DXF-AAMA/ASTM file contents
```

Use `--target bundler` for webpack/Vite or `--target nodejs` for Node. Index
arguments are validated and throw on out-of-range values.

## Layout

- `crates/clothes3d-app/` — the desktop app (`clothes3d`), on Rune
  - `main.rs` — state, entry point, headless scenes
  - `panes.rs` — 2D pattern and 3D drape panes, splits
  - `plan.rs` — the 2D pattern view and its layers
  - `tools.rs`, `edit.rs` — pattern tools, picking, dragging, history
  - `sew.rs`, `walk.rs` — sewing tools and walking edges
  - `inspector.rs` — the inspector and settings
  - `commands.rs` — command palette and shortcuts
  - `mcp.rs` — hosts the MCP server
- `crates/clothes3d-core/` — platform-independent core: model, sewing, seam
  allowance, symmetry and linked copies, notches, walking, mark guides, DXF
- `crates/clothes3d-sim/`, `crates/clothes3d-drape/` — cloth simulation and
  the 3D drape (fabrics, rendering, glTF export)
- `crates/clothes3d-mcp/` — the MCP server: tools, edits, replies, PNG rendering
- `crates/clothes3d-wasm/` — `wasm-bindgen` bindings over the core
- `assets/fonts/` — bundled fonts, each with its license

## License

Clothes3D is released under the [MIT License](LICENSE).

The bundled fonts are not covered by the MIT License. They are unmodified
official releases, distributed under the
[SIL Open Font License 1.1](https://openfontlicense.org):

| Font | Used for | Copyright | License |
|---|---|---|---|
| [Inter Tight](https://github.com/rsms/inter) | interface text | © 2022 The Inter Project Authors | [OFL](assets/fonts/inter-tight/OFL.txt) |
| [IBM Plex Mono](https://github.com/IBM/plex) | measurements | © 2017 IBM Corp., Reserved Font Name "Plex" | [OFL](assets/fonts/ibm-plex-mono/OFL.txt) |

They are compiled into the app binary; each font file also carries its
copyright and license in its own metadata.
