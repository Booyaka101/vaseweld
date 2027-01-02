<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/banner-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset=".github/assets/banner-light.svg">
    <img alt="vaseweld: Weld normal and spiral vase G-code slices at any Z height. Zero runtime deps, three slicers supported." src=".github/assets/banner-light.svg" width="100%">
  </picture>
</p>

<p align="center">
  <a href="https://booyaka101.github.io/vaseweld/"><picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/btn-1-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset=".github/assets/btn-1-light.svg">
    <img alt="Open Live Demo" src=".github/assets/btn-1-light.svg" height="34">
  </picture></a>&nbsp;&nbsp;
  <a href="https://github.com/Booyaka101/vaseweld/releases/tag/v2.3.0"><picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/btn-2-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset=".github/assets/btn-2-light.svg">
    <img alt="Release v2.3.0" src=".github/assets/btn-2-light.svg" height="34">
  </picture></a>&nbsp;&nbsp;
  <a href="https://github.com/Booyaka101/vaseweld/releases/latest"><picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/btn-3-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset=".github/assets/btn-3-light.svg">
    <img alt="Download Binary" src=".github/assets/btn-3-light.svg" height="34">
  </picture></a>
</p>

<p align="center">
  <a href="https://github.com/Booyaka101/vaseweld/releases/latest"><img src="https://img.shields.io/github/v/release/Booyaka101/vaseweld?style=flat-square&amp;label=release&amp;labelColor=181816&amp;color=c24d2c" alt="Latest release"></a>
  <a href="https://github.com/Booyaka101/vaseweld/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Booyaka101/vaseweld/ci.yml?branch=main&amp;style=flat-square&amp;label=ci&amp;labelColor=181816&amp;color=1f6f4a" alt="CI status"></a>
  <a href="https://github.com/Booyaka101/vaseweld/actions/workflows/simulate.yml"><img src="https://img.shields.io/github/actions/workflow/status/Booyaka101/vaseweld/simulate.yml?branch=main&amp;style=flat-square&amp;label=klipper-sim&amp;labelColor=181816&amp;color=1f6f4a" alt="Klipper simulation status"></a>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/rust-1.82%2B-5c5a54?style=flat-square&amp;labelColor=181816" alt="Rust 1.82+"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/Booyaka101/vaseweld?style=flat-square&amp;label=license&amp;labelColor=181816&amp;color=5c5a54" alt="MIT license"></a>
</p>

<p align="center">
  <a href="#quick-start">Quick Start</a>&nbsp;&middot;&nbsp;
  <a href="#pipeline">Pipeline</a>&nbsp;&middot;&nbsp;
  <a href="#proof-it-prints">Proof It Prints</a>&nbsp;&middot;&nbsp;
  <a href="#commands-and-options">Commands</a>&nbsp;&middot;&nbsp;
  <a href="#reference">Reference</a>
</p>

Spiral vase mode is all-or-nothing in every slicer. vaseweld welds two G-code files sliced from
the same plate at a Z height you pick, so the vase can start above a solid base, or stop below a
solid lid.

<table>
  <tr>
    <td align="center" width="50%">
      <img src="docs/weld-preview.png" alt="A vase drawn from the welded G-code: blue solid base, orange spiral body, blue solid neck" width="100%">
      <br><sub>Front view of <code>examples/vase_40mm.stl</code> welded at Z=6.2 and Z=30.2.</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/preview-weld.png" alt="The preview at the weld layer: ghosted infill below, the orange spiral starting" width="100%">
      <br><sub>Layer 31 from above: ghosted normal infill below, orange spiral loop on top.</sub>
    </td>
  </tr>
</table>

*Drawn bead by bead from the welded output below, not a photo and not a mock-up. Blue is the normal
slice, orange is the spiral vase section, and the two seams are at Z=6.2 and Z=30.2. The model is
`examples/vase_40mm.stl`. **[Open the browser weld tool](https://booyaka101.github.io/vaseweld/)**
to drop your own slices or scrub the sample welds locally.*

### Run in your browser (zero install, local WASM)

**[booyaka101.github.io/vaseweld](https://booyaka101.github.io/vaseweld/)** runs the same Rust
engine compiled to WebAssembly 100% locally in your browser (no server, no uploads). Drop two sliced
files (`.gcode`, `.bgcode`, or `.gcode.3mf`), pick one or more cut heights, optionally toggle
**Vase first** (`--vase-first`), inspect the checks and layer preview, and download the welded
file. It also includes a one-click sample vase so you can try it without slicing anything first.

Slicing a raw `.stl`/`.step` still requires a slicer engine (use `vaseweld auto` below or slice
twice in your slicer). Cura `auto` mode is not yet implemented; Cura users can still use the manual
two-slice route via CLI or the browser UI.

### Closed-tip ornament recipe (`--vase-first`)

For a spiral vase body with a solid closed top (such as a pointed ornament tip), put the vase slice
below the cut and the normal slice above it:

```sh
vaseweld weld --normal ornament_normal.gcode --vase ornament_vase.gcode --vase-first --at 30.2 -o ornament.gcode
# Or one-command auto mode for PrusaSlicer / OrcaSlicer / BambuStudio .3mf projects:
vaseweld auto ornament.3mf --vase-first --at 30.2 -o ornament.gcode
```

In the browser tool, select the **Ornament tip** preset (turns on **Vase first** automatically).

### One-command `.3mf` `auto` mode (PrusaSlicer, OrcaSlicer, BambuStudio)

Have PrusaSlicer 2.9.x, OrcaSlicer, or BambuStudio installed? One command slices your `.3mf`
project twice (Spiral Vase off, then on) and welds the result:

```sh
vaseweld auto examples/vase.3mf --at 6.0 -o vase-hybrid.gcode
vaseweld auto vase_orca.3mf --at 6.0 -o vase-hybrid.gcode.3mf
```

(See [Quick Start](#quick-start) below for full native binary installs, `auto` output examples,
and manual two-slice usage. Cura `auto` mode is not yet implemented.)

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/demo-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset=".github/assets/demo-light.svg">
    <img alt="vaseweld terminal replay: two-cut weld at Z=6.2 and Z=30.2 followed by vaseweld check" src=".github/assets/demo-light.svg" width="100%">
  </picture>
</p>

**The output always uses relative extrusion (`M83`).** If your slice uses absolute E (`M82`),
vaseweld converts it. This is not optional: the flow ramp across the transition layer scales
extrusion, and a scaled number is only meaningful as a delta. OrcaSlicer's own `SpiralVase.cpp`
carries the same note, that "Tapering of the transition layer only works reliably with relative
extruder distances". Any post-processing script you run after vaseweld has to expect relative E.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/divider-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/divider-light.svg">
  <img alt="" src=".github/assets/divider-light.svg" width="100%">
</picture>

## Quick Start

Download a standalone native binary (no Python or runtime required) from the
[releases page](https://github.com/Booyaka101/vaseweld/releases):

- Windows: `vaseweld.exe`
- Linux (x86_64): `vaseweld-linux-x86_64`
- macOS (Apple Silicon): `vaseweld-macos-aarch64`

Or build from source with Cargo (Rust 1.82+):

```sh
cargo install --git https://github.com/Booyaka101/vaseweld
vaseweld weld --help
```

Legacy Python `1.9.1` remains frozen on [PyPI](https://pypi.org/project/vaseweld/)
(`pip install vaseweld==1.9.1`), while `2.0.0+` ships exclusively as native Rust binaries.

Want a single zip with `vaseweld.exe`, sample `.3mf`/`.stl` test prints, and a slicer
post-processing quick-start while supporting development? Grab the
[VaseWeld Maker Pack on Gumroad](https://boschwave8.gumroad.com/l/vaseweld-maker-pack).

### One-command `auto` mode (PrusaSlicer, OrcaSlicer, BambuStudio)

With PrusaSlicer 2.9.x, OrcaSlicer, or BambuStudio on the machine, one command slices your project
twice (Spiral Vase off, then on) and welds the two:

```text
$ vaseweld auto examples/vase.3mf --at 6.0 -o vase-hybrid.gcode
slicer: D:\tmp\slicers\PrusaSlicer-2.9.6\prusa-slicer-console.exe (2.9.6)
vase.3mf: 1 object
pass 1/2 normal
pass 2/2 spiral vase
note: removed the printing time estimate, which cannot be recomputed from these two files
vase.3mf: 133 layers, Z 0.350 to 39.950
layer height: 0.300 mm
weldable range: Z 0.650 to 39.950 (layers 2 to 133)
requested Z=6.000 is between layers, snapping down
cut snapped to Z=5.750 (layer 19)
normal: layers 1-18 (Z 0.350-5.450)
vase: layers 19-133 (Z 5.750-39.950)
E mode: absolute -> relative (converted)
transition ramp: 0.80 -> 1.00 over layer 19
wrote vase-hybrid.gcode (21294 lines)
```

For an OrcaSlicer or BambuStudio `.3mf` project, `auto` detects the project flavor, patches
`Metadata/project_settings.config` for both passes, invokes `--slice <plate> --export-3mf`, and
repacks a ready-to-print `.gcode.3mf` with preserved thumbnails, AMS metadata, and a recalculated
`Metadata/plate_<N>.gcode.md5` checksum:

```text
$ vaseweld auto vase_orca.3mf --at 6.0 -o vase-hybrid.gcode.3mf
$ vaseweld check vase-hybrid.gcode.3mf
```

### Manual two-slice `weld` mode (any slicer)

Slice the same plate twice yourself: once with Spiral Vase off, once with it on. Do not move,
rescale or reorient the object in between. Save both files (plain `.gcode`, `.bgcode`, or sliced
`.gcode.3mf`), then:

```text
$ vaseweld weld --normal base.gcode --vase body.gcode --at 6.2 -o hybrid.gcode
note: removed the printing time estimate, which cannot be recomputed from these two files
cut snapped to Z=6.200 (layer 31)
normal: layers 1-30 (Z 0.200-6.000)
vase: layers 31-200 (Z 6.200-40.000)
E mode: absolute -> relative (converted)
transition ramp: 0.80 -> 1.00 over layer 31
wrote hybrid.gcode (31343 lines)

$ vaseweld check hybrid.gcode
OK: Z monotonic, E coherent (relative), retractions balanced, 1 temperature timeline
```

Repeat `--at` for a solid base, vase body, and solid lid, or pass `--vase-first` to invert the
order. That run is reproducible from `examples/vase_normal_40mm.gcode` and
`examples/vase_spiral_40mm.gcode`, two PrusaSlicer 2.9.6 slices of `examples/vase_40mm.stl` at
0.2 mm layers.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/divider-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/divider-light.svg">
  <img alt="" src=".github/assets/divider-light.svg" width="100%">
</picture>

## Pipeline

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/pipeline-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset=".github/assets/pipeline-light.svg">
    <img alt="vaseweld 5-stage pipeline: Slice/Load, Parse and Verify, Weld Seam, Recompute Totals, Emit and Check" src=".github/assets/pipeline-light.svg" width="100%">
  </picture>
</p>

Slicers put spiral vase behind a single checkbox that applies to the whole print. People have been
asking for a height range for six years:

- PrusaSlicer [#3204](https://github.com/prusa3d/PrusaSlicer/issues/3204), open since November 2019,
  88 reactions, 42 comments. Latest activity is the bot warning it may be auto-closed as a legacy issue.
- PrusaSlicer [#9340](https://github.com/prusa3d/PrusaSlicer/issues/9340), height range modifiers are
  disabled in vase mode.
- Cura [#7893](https://github.com/Ultimaker/Cura/issues/7893), open since 2020, 27 comments.
- OrcaSlicer [#4625](https://github.com/OrcaSlicer/OrcaSlicer/issues/4625), closed as not planned.
- BambuStudio [#9657](https://github.com/bambulab/BambuStudio/issues/9657), open, someone pointing out
  Simplify3D has done this for years.

The workaround people use is to slice twice and paste the files together in a text editor. That gets
the layer boundary wrong, leaves the extruder in the wrong mode, strands a second start-up sequence
in the middle of the file, and skips the flow transition the slicer would have done. vaseweld does
the same job correctly:

```diff
# Hand splice vs vaseweld at the first move after the cut (from sim/ proof table)
- mode:       hand splice (M82 absolute E, or naive M83 paste)
- travel:     12.522 mm across open vase interior
- filament:   33.03150 mm (M82, 7794% flow, Klipper rejects 40 moves)
- filament:   0.01694 mm (M83, 4% flow, 0.059 mm scar across part)
+ mode:       vaseweld (forced M83 relative E + G92 E0 at seam)
+ travel:     0.500 mm aligned to spiral entry
+ filament:   0.01359 mm (80.2% flow, --start-flow 0.8 ramp start)
+ across:     nothing (clean single-loop weld layer)
```

<details>
<summary><strong>What vaseweld actually does at each stage</strong></summary>

- Splits both files into header, layers keyed by Z, and footer, using the `;LAYER_CHANGE` and `;Z:`
  markers that PrusaSlicer, OrcaSlicer and BambuStudio all emit, and falling back to bare Z moves.
- Enforces Z-ladder compatibility inside each weld transition band `[cut_z - h, cut_z + h]`,
  permitting adaptive or variable layer heights outside the transition band while refusing
  mismatches in `first_layer_height`, `nozzle_diameter`, `filament_diameter`, `bed_shape`,
  `printer_model`, object instance count, or placement. A mismatch names the field.
- Emits relative E throughout, converting absolute-E segments by differencing consecutive values,
  and resets with `G92 E0` at the seam.
- Ramps the flow across the transition layer the way the slicer would, from
  `spiral_starting_flow_ratio` up to 1.0 across the first vase layer, or from 1.0 down to
  `spiral_finishing_flow_ratio` across the last one. Fallbacks are 0.8 and 0.25 when the key is
  absent, as it is in PrusaSlicer. Opt-in `--scarf-length MM` adds a tapered C1 smoothstep
  scarf-joint Z/E ramp across the seam, and `--pressure-advance SECONDS` adds arc-length
  volumetric pressure-advance compensation across transition layers (both disabled by default).
- Travels to where the vase slice expects the nozzle, and matches the retraction state that slice
  assumes. A vase layer takes for granted that the nozzle is already on its spiral, because in the
  source file the previous layer ended there. Without the travel the first spiral move drags a line
  across the print. The retraction part matters because slicers disagree about who owns the
  layer-change retraction: PrusaSlicer and OrcaSlicer put it at the start of the next layer,
  BambuStudio at the end of the previous one, so welding them naively leaves the nozzle either
  double-retracted or double-primed.
- Rewrites Klipper's `SET_PRINT_STATS_INFO TOTAL_LAYER` and `CURRENT_LAYER`, the
  `total layers count` comments, and BambuStudio's `HEADER_BLOCK` totals.
- Recomputes the filament totals exactly, and remaps `M73` progress and the printing time estimate
  using the two files' own remaining-time values. When there is no `M73` data to remap from, it
  strips the time comments rather than leave them wrong.
- Reads and writes binary G-code (`.bgcode`) natively with zero external dependencies, using
  Prusa Binary G-code v1 framing (`GCDE` header, File/Print/Slicer metadata blocks, deflate
  compression, MeatPack G-code compression, and per-block CRC32 checksums). Decoding restores the
  config block and filament/time totals into the text stream so downstream checks work unchanged;
  encoding preserves inline G-code comments under MeatPack-with-comments, carries source Type 5
  thumbnail blocks through to welded `.bgcode` outputs, enforces bounded decompression limits, and
  repacks into spec-compliant blocks for `-o out.bgcode` or in-place slicer hooks.
- Passes `G2`/`G3` arc moves through with their geometry untouched. Their E values are still
  converted, because leaving them absolute in a relative file would break the print.
- Reads and writes sliced OrcaSlicer / BambuStudio `.gcode.3mf` packages directly in `weld`, `auto`,
  `check`, `layers`, and `preview`, preserving thumbnails, geometry, and project metadata while
  updating `Metadata/plate_<N>.gcode`, recalculating `Metadata/plate_<N>.gcode.md5`, and updating
  `Metadata/slice_info.config` filament totals where present.
- Writes a `; vaseweld` provenance block into the header naming both inputs and the cut.

</details>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/divider-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/divider-light.svg">
  <img alt="" src=".github/assets/divider-light.svg" width="100%">
</picture>

## Proof It Prints

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/metrics-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset=".github/assets/metrics-light.svg">
    <img alt="Measured telemetry from Klipper batch simulation: seam flow, wall width, and travel hop comparison" src=".github/assets/metrics-light.svg" width="100%">
  </picture>
</p>

The unit tests prove the output is well formed. `sim/` proves a printer would accept it, by feeding
every case to **Klipper's own host process in batch mode**, which plans each move through the real
cartesian kinematics and the real extruder limits with no printer attached.

```text
PASS  1_absolute_source_normal           print time 368.737s
PASS  1_absolute_source_vase             print time 305.882s
FAIL  2_absolute_naive_text_editor       klippy exit 255, 40 rejected moves
        Move exceeds maximum extrusion (10.116mm^2 vs 0.640mm^2)
PASS  2_relative_naive_text_editor       print time 304.025s
PASS  3_absolute_vaseweld                print time 299.385s
PASS  3_relative_vaseweld                print time 299.512s
PASS  4_absolute_vaseweld_vase_first     print time 371.931s
```

`2_naive_text_editor` is the workaround people use today: paste the two files together at a layer
boundary. With absolute E, which is PrusaSlicer's default, the printer refuses it, because every E
value after the paste is read as an absolute position. With relative E it plans fine but still prints
a 12.5 mm scar, because the nozzle is left where the other file stopped and the spiral starts
somewhere else:

| first move after the cut | travel | filament | flow vs normal |
| --- | --- | --- | --- |
| hand splice, absolute E | 12.522 mm | 33.03150 mm | 7794% |
| hand splice, relative E | 12.522 mm | 0.01694 mm | 4% |
| vaseweld, either | 0.500 mm | 0.01359 mm | 80.2% |

That 80.2% is the transition ramp starting from `--start-flow 0.8`.

<table>
  <tr>
    <td align="center" width="50%">
      <img src="docs/weld-layer.png" alt="The weld layer seen from above: the hand splice drags a thread across the part, vaseweld's is a clean loop" width="100%">
      <br><sub>Weld layer from above: red thread (hand splice) vs clean loop (vaseweld).</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/seam-section.png" alt="Section through the wall at the weld" width="100%">
      <br><sub>Cross-section through the wall at the weld seam.</sub>
    </td>
  </tr>
</table>

Bead widths at the weld layer, against a 0.450 mm nominal:

| | hand splice | vaseweld |
| --- | --- | --- |
| the wall | 0.450 mm, no ramp | 0.425 mm, the ramp starting at 80% |
| across the part | 0.059 mm thread | nothing |

`sim/analyse.py` measures the first printing move after the cut against each file's median flow, and
`tests/cli_integration.rs` carries the Rust regression suite across native CLI, `.bgcode`,
`.gcode.3mf`, and in-memory WASM-shared pipelines.

```sh
docker build -t klipper-batch sim/ && python sim/build_cases.py
docker run --rm -v "$PWD/sim:/work" klipper-batch bash /work/run.sh
```

See [sim/README.md](sim/README.md) for details, or rebuild the browser demo locally with
`python sim/demo.py` (writes `docs/demo/index.html` linking all three previews).

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/divider-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/divider-light.svg">
  <img alt="" src=".github/assets/divider-light.svg" width="100%">
</picture>

## Commands and Options

Core workflow: `auto`, `weld`, `layers`, `preview`, and `check`.

- `vaseweld preview hybrid.gcode` writes one self-contained HTML file where every bead is drawn at
  the width the G-code asks for, coloured by which slice it came from.
- `vaseweld layers body.gcode` prints the Z ladder and the weldable range.
- `vaseweld check FILE` checks any G-code file (exit codes: 0 OK, 1 problems found, 2 unreadable).
  Pass `--json` for CI scripts.

<details>
<summary><strong>Usage examples: multi-cut, --vase-first, OrcaSlicer, --load, --set, and layers</strong></summary>

Use `--slicer {auto,prusa,orca,bambu}` to force a specific backend, and `--plate N` on multi-plate
`.3mf` or `.gcode.3mf` packages. For bare `.stl` or `.step` inputs with OrcaSlicer or BambuStudio,
pass repeatable `--load` JSON profile paths (machine, process, and filament JSONs are forwarded to
`--load-settings` and `--load-filaments`).

The first line in `vaseweld auto` output is wherever PrusaSlicer lives on the machine that ran it;
that one was a portable build on `PATH`. vaseweld also looks in the usual install directories, and
takes `--slicer-path` when it is somewhere else.

A project saved from PrusaSlicer carries its own print settings, so nothing else is needed.
`examples/vase.3mf` was exported from the command line, so it holds the mesh and its place on the
bed and nothing more, which is why it sliced at PrusaSlicer's built-in 0.3 mm default rather than
anything you would choose. For a project like that, or for a bare `.stl` or `.step`, point `--load`
at an exported PrusaSlicer config and repeat it to layer several:

```sh
vaseweld auto vase.stl --load print.ini --load printer.ini --at 6.0 -o hybrid.gcode
```

To change one number without writing an ini, pass `--set KEY=VALUE`. It goes to both passes, after
any `--load` file so it wins over it, and it takes either spelling of the key, the config's or the
command line's:

```sh
vaseweld auto vase.stl --load print.ini --set layer_height=0.25 --at 6.0 -o hybrid.gcode
```

The settings the two passes have to own between them are refused: `spiral_vase` and its companion
set, and the retraction keys the normal pass hands back. `--set perimeters=3` would put the single
wall back into the base, which is the one thing the weld exists to avoid, so it costs a message
rather than a bad print.

`--at` is a height in millimetres, not a layer number. It snaps down to the nearest real layer and
tells you which one:

```text
$ vaseweld weld --normal base.gcode --vase body.gcode --at 6.3 -o hybrid.gcode
requested Z=6.300 is between layers, snapping down
cut snapped to Z=6.200 (layer 31)
...
```

Repeat `--at` to alternate again. Two cuts give a solid base, a vase body, and a solid lid:

```text
$ vaseweld weld --normal base.gcode --vase body.gcode --at 6.2 --at 30.2 -o hybrid.gcode
cuts snapped to Z=6.200 (layer 31), Z=30.200 (layer 151)
normal: layers 1-30 (Z 0.200-6.000)
vase: layers 31-150 (Z 6.200-30.000)
normal: layers 151-200 (Z 30.200-40.000)
E mode: absolute -> relative (converted)
transition ramp: 0.80 -> 1.00 over layer 31
transition ramp: 1.00 -> 0.25 over layer 150
wrote hybrid.gcode (45013 lines)
```

Every seam gets its own travel, retraction match and flow ramp, so the spiral ramps up where it
starts and back down where it ends.

If you would rather not guess at the cut height, ask:

```text
$ vaseweld layers body.gcode
vase_spiral_40mm.gcode: 200 layers, Z 0.200 to 40.000
layer height: 0.200 mm
weldable range: Z 0.400 to 40.000 (layers 2 to 200)
```

`--vase-first` inverts the order, for a vase body with a solid lid on top:

```text
$ vaseweld weld --normal base.gcode --vase body.gcode --at 30.2 --vase-first -o hybrid.gcode
cut snapped to Z=30.200 (layer 151)
vase: layers 1-150 (Z 0.200-30.000)
normal: layers 151-200 (Z 30.200-40.000)
E mode: absolute -> relative (converted)
transition ramp: 1.00 -> 0.25 over layer 150
wrote hybrid.gcode (35289 lines)
```

OrcaSlicer files already use relative E, so nothing is converted, and the flow ratios come from the
file's own config block:

```text
$ vaseweld weld --normal orca_base.gcode --vase orca_body.gcode --at 12.4 -o hybrid.gcode
cut snapped to Z=12.400 (layer 62)
normal: layers 1-61 (Z 0.200-12.200)
vase: layers 62-200 (Z 12.400-40.000)
E mode: relative (unchanged)
transition ramp: 0.00 -> 1.00 over layer 62
wrote hybrid.gcode (25647 lines)
```

`0.00` there is OrcaSlicer's shipped default for `spiral_starting_flow_ratio`, which is what Orca
itself would ramp from. If that under-extrudes at the seam, pass `--start-flow 0.8`.

```text
$ vaseweld preview hybrid.gcode
wrote hybrid.html (418 KB), open it in any browser
```

Note: in `weld` and `auto`, the printing-time note goes to stderr; everything else goes to stdout.

</details>

<details>
<summary><strong>Full CLI flags for weld and auto</strong></summary>

`vaseweld weld` takes:

```text
--normal PATH          the non-vase slice (.gcode, .bgcode, or .gcode.3mf)
--vase PATH            the spiral vase slice (.gcode, .bgcode, or .gcode.3mf)
--normal-plate N       1-based plate number for --normal (overrides --plate)
--vase-plate N         1-based plate number for --vase (overrides --plate)
--at Z                 cut height in mm, snapped down to a real layer; repeat to alternate again
-o, --output PATH      file to write (.gcode, .bgcode, or .gcode.3mf when an input is a .gcode.3mf)
--plate N              1-based plate number to read and repack in a multi-plate .gcode.3mf
--vase-first           start with the vase part below the first cut
--start-flow RATIO     override spiral_starting_flow_ratio (0 to 1)
--finish-flow RATIO    override spiral_finishing_flow_ratio (0 to 1)
--no-seam-retract      do not retract before the seam travel
--dry-run              report the plan and write nothing
--force                weld despite a profile mismatch, and say what was ignored
                       and what that does to the seam
```

`vaseweld auto` takes a project instead of two slices, plus everything above except `--normal`
and `--vase`, plus:

```text
--slicer NAME          slicer backend: auto (default), prusa, orca, or bambu
--load CONFIG          a slicer config to slice with (.ini for PrusaSlicer, .json for
                       OrcaSlicer/BambuStudio); repeat to layer several
--set KEY=VALUE        one slicer setting, passed to both passes so changing a number needs
                       no config file; repeat it to set several. Refused for the settings
                       the two passes own between them
--slicer-path PATH     the slicer binary or .app bundle, if not on PATH or a standard install
--force-slicer-version run against a slicer version auto is not verified on
--slicer-timeout SECS  give up on a pass after this long
--keep-slices DIR      keep the two intermediate slices instead of using a temp dir
--verbose              print each slicer command line and everything it prints
```

`-o` defaults to `PROJECT-vaseweld.gcode` beside the project for PrusaSlicer, or
`PROJECT-vaseweld.gcode.3mf` for OrcaSlicer and BambuStudio. `--dry-run` still slices twice,
since the plan depends on what came out; it just does not write the welded file.

</details>

<details>
<summary><strong>Running from the slicer (post-processing scripts) and auto-mode edge cases</strong></summary>

You can let the slicer call vaseweld on the file it just wrote. Put this in
**Print settings > Output options > Post-processing scripts** on the profile that has Spiral Vase
turned on:

```text
"C:\Program Files\vaseweld\vaseweld.exe" weld --normal "C:\prints\base.gcode" --at 12.4
```

The slicer appends the absolute path of a temporary G-code file as the last argument. vaseweld takes
that file as whichever side you left out, here the vase side, and rewrites it in place. It also
reads `SLIC3R_PP_OUTPUT_NAME`, the name the slicer will save under, and prints it so you can see
where the file is going.

Two things to watch. Use absolute paths and quote them, because the field is not a shell. Binary
G-code (`.bgcode`) works directly as both input and output: if **Supports binary G-code** is turned
on, vaseweld reads the `.bgcode` stream, preserves Type 5 touchscreen thumbnails and inline
G-code comments, and rewrites a valid deflate + MeatPack + CRC32 `.bgcode` file in place.

**PrusaSlicer `auto` pass notes:**

- The spiral pass is not just `--spiral-vase`. PrusaSlicer's GUI turns off perimeters, top layers,
  infill, supports and thin walls alongside it, from a dialog that never runs headless, so `auto`
  passes the whole set on the command line. Slicing by hand with only the checkbox gives a slightly
  different toolpath.
- The normal pass has the opposite problem, and `--spiral-vase=0` does not always undo it. When
  spiral vase arrives through `--load`, PrusaSlicer folds it into the config before it reads the
  command line, so an ini holding `perimeters = 3` slices the normal pass at `perimeters = 1` with
  the mode already switched back off: a hollow single-wall base, which is the one thing the weld
  exists to avoid. It loses layer-change retraction the same way, at both the printer and the
  filament level. A `.3mf` project's own settings are not touched like this, only a `--load` ini's.
  So `auto` reads whichever applies and hands the five affected settings back explicitly, which is a
  no-op for a project and the fix for an ini. With them back, the normal pass comes out line for line
  the same as slicing that profile with the checkbox never ticked.
- The one case that cannot be rescued is a project saved *after* accepting PrusaSlicer's "shall I
  adjust those settings" dialog. Those values are gone from the file, and nothing can recover what
  they were. `auto` says so and slices what the project now reads.
- Supports and `auto` do not mix. PrusaSlicer will not slice spiral vase with support material at
  all, so the spiral pass never has them while the normal pass does, and supports move the layer Zs
  that the two passes have to agree on. `auto` tells you before it starts slicing and refuses the
  weld if the ladders come out different. Turn supports off for a plate you want to weld.

</details>

<details>
<summary><strong>vaseweld check: sanity checks, JSON output, and safety notes</strong></summary>

`vaseweld check FILE` works on any G-code file, welded or not. It runs four checks:

| check | what it catches |
| --- | --- |
| Z monotonic | an extruding move below a height already printed, the classic bad splice |
| E coherent | an absolute E value stranded in a relative file, or a mid-print `M82`/`M83` switch |
| retractions balanced | more filament pulled back at once than one retraction's worth, which means an unretract went missing |
| temperature timeline | a blocking `M109`/`M190` in the middle of the print, which is the start-up sequence of a second file |

Exit codes are 0 for OK, 1 for problems found, 2 for a file it could not read.

For scripts and CI, `vaseweld check FILE --json` prints one JSON object instead of the text report.
It includes `ok`, `path`, `relative_e`, `temperature_timelines`, `retract_length`, `peak_retracted`,
and `problems`. Each problem has a 1-based `line`, a `check` identifier, and a `message`. Exit codes
are unchanged; unreadable files still produce a diagnostic on stderr and no JSON report.

The Z check follows the current height even when a travel line changes Z and a later extrusion line
omits it. Retractions, Z hops and stationary priming do not raise the highest deposited height.

Extrusion and retraction checks also carry the header's position, extrusion mode, and final
retraction into the print body. Compact commands such as `G1X10E2`, `G92E0`, and `M109S215` are
recognized without needing spaces. Flow ratios from the vase profile or library API must be finite
values between 0 and 1, just like the CLI overrides.

Binary G-code is checked against its stored CRC32 checksums when present, and invalid block sizes or
encodings are refused before welding. A checksum detects accidental corruption, not whether G-code
is trustworthy or suitable for a printer.

These are sanity checks, not a printer-safety certification. Slice both inputs for your own printer,
filament and plate, or use `auto` with your own project and `--load` profile. Welding does not make
someone else's G-code portable to your printer. Inspect the hybrid in a G-code viewer before
printing; an HTML preview does not validate firmware commands, bed clearance or physical seam
strength.

```text
$ vaseweld check broken.gcode
FAIL: 1 problem in broken.gcode
  line 12695: blocking temperature wait (M109 S215) in the middle of the print; this is the start-up sequence of a second file
```

</details>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/divider-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/divider-light.svg">
  <img alt="" src=".github/assets/divider-light.svg" width="100%">
</picture>

## Reference

<details>
<summary><strong>Limitations</strong></summary>

These are out of scope for 1.0, not bugs:

- Single object, single material. This is the same constraint PrusaSlicer's own validator enforces,
  and vaseweld quotes it back at you: "The Spiral Vase option can only be used when printing single
  material objects."
- For PrusaSlicer, `vaseweld auto` is verified on 2.9.x (PrusaSlicer 3.x refactored its CLI and
  requires `--force-slicer-version`). OrcaSlicer and BambuStudio are driven via patched
  `Metadata/project_settings.config` JSON and `--slice <plate> --export-3mf`, with repacked
  `.gcode.3mf` packages carrying uppercase `%02X` MD5 checksums.
- The printing time estimate can only be recomputed when the files carry `M73` remaining times,
  which PrusaSlicer emits only with "Supports remaining times" enabled. Otherwise the estimate is
  stripped.
- Inside each weld's transition band `[cut_z - h, cut_z + h]`, the normal and spiral slices must
  agree on layer Z. Adaptive or variable layer heights outside that band are permitted.

</details>

<details>
<summary><strong>Development and tests</strong></summary>

```sh
git clone https://github.com/Booyaka101/vaseweld
cd vaseweld
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```

The integration suite runs against real slicer output committed under `tests/fixtures/`, produced
by driving PrusaSlicer 2.9.6, OrcaSlicer 2.4.2 and BambuStudio 02.08.02.61 from the command line
over the models in `examples/`. See [tests/fixtures/README.md](tests/fixtures/README.md) for the
exact commands.

The Klipper motion-planner scripts (`sim/build_cases.py`, `sim/demo.py`) and regression harness
(`tools/baseline.py`) remain in Python and invoke the compiled `vaseweld` binary directly.

</details>

## License

MIT. See [LICENSE](LICENSE).
