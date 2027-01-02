# Changelog

## 2.3.0

- **Booyaka v3 design system across browser UI, HTML previews, and demo samples.** Migrated
  `docs/demo/index.html`, `src/preview_template.html`, `src/preview.rs`, and `sim/demo.py` to
  Pure Paper light (`#f8f8f9` / `#ffffff`) and Crisp Obsidian dark (`#0c0c0d` / `#131315`) with
  Signal Terracotta (`#d94e2a` / `#f06a43`), Steel normal toolpaths (`#0369a1` / `#60a5fa`),
  translucent 1px hairline borders, and subtle elevation.
- **Preview and workbench controls.** Added proportional section strips with clickable seam ticks,
  dashed horizontal Z-seam markers, layer metric ledgers, an idle weld schematic on the workbench,
  and keyboard shortcuts (`Space` to play/pause, Left/Right to step 1 layer, Shift+arrow for 10).
- **Theme persistence, embed sync, and escaping.** Persisted theme preference under
  `localStorage["booyaka:theme"]`, added same-origin `postMessage` theme sync and `?embed=1`
  chrome suppression on the workbench and preview template, and escaped all generated sample
  fields in `sim/demo.py` with `html.escape`.

## 2.2.0

- **`.bgcode` inline comment fidelity.** Fixed `strip_g_spaces()` so inline `;...` comments on G
  lines survive `ENCODING_MEATPACK_COMMENTS` round-trips (while `ENCODING_MEATPACK` continues to
  strip them), and stopped `respace_g_lines()` from inserting parameter spaces after `;`.
- **`.bgcode` touchscreen thumbnail preservation.** Captured Type 5 `THUMBNAIL` blocks (PNG, JPG,
  and QOI with their 6-byte params, compression metadata, and CRC32-verified payload) during
  decoding on `GcodeFile::bgcode_thumbnails` and emitted them verbatim in welded `.bgcode` outputs
  for both the native CLI and browser WASM core.
- **Bounded `.bgcode` decompression.** Enforced a 64 MiB per-block cap and 256 MiB cumulative
  decompressed budget across `parse_blocks()` and `heatshrink()`, capped `Vec::with_capacity()`
  preallocations instead of trusting header `u32` sizes, wrapped `ZlibDecoder` with
  `.take(size + 1)` to reject zip bombs, and switched header/parameter reads to a shared
  checked-offset helper (`read_bytes()`).
- **Eliminated runtime panics.** Capped `--slicer-timeout` at 86400 seconds in CLI parsing and
  replaced unchecked `Instant` addition in `slicer::capture()` with `Duration::try_from_secs_f64()`
  and `checked_add()` before spawning the child process. Validated
  `1 <= first <= last <= layers.len()` with checked arithmetic in `preview::read_banner()` and
  guarded `start < end` before slicing `roles[start..end]` in `preview::to_data()`.
- **CLI plate parity and slicer output fidelity.** Added `--normal-plate N` and `--vase-plate N`
  to `vaseweld weld` (falling back to `--plate` and repacking the matching template's plate),
  updated `Material::get()` to recalculate PrusaSlicer per-extruder `filament used [g]`, included
  BambuStudio `; model printing time:` in `finalise()`'s removed-estimate notice when `M73` is
  absent, and tightened `find_footer_start()` to track extrusion mode and delta so bare negative
  retracts in end G-code without `;TYPE:Custom` stay in the footer.
- **Docs and tests.** Updated adaptive-layer hints in `layers` and Z-divergence errors, replaced
  the stale `tests/test_weld.py` reference in `README.md`, documented `--normal-plate`,
  `--vase-plate`, and `.bgcode` thumbnail/comment handling, and added unit, CLI, and WASM E2E
  regression coverage.

## 2.1.0

- **Zero-install Rust to WebAssembly browser weld tool.** Compiles the pure-Rust core
  (`bgcode`, `compat`, `parser`, `preview`, `threemf`, `validate`, `weld`) directly to
  `wasm32-unknown-unknown` via a dependency-free `extern "C"` linear-memory ABI
  (`src/wasm.rs`). Published to GitHub Pages (`docs/demo/index.html` + `vaseweld.wasm`)
  with zero server or upload: drop two sliced `.gcode`, `.bgcode`, or `.gcode.3mf` files,
  choose plate numbers and cut height(s), toggle `--vase-first` (including a one-click
  **Ornament tip** closed-top preset), tune optional flow/scarf/PA/output-format settings
  (`.gcode`, `.bgcode`, `.gcode.3mf`), inspect validation results and dual-canvas bead-width
  previews, and download locally.
- **Shared in-memory APIs for native and WASM.** Gated `clap`, `glob`, `tempfile`, and
  filesystem/CLI/slicer modules behind `#[cfg(not(target_arch = "wasm32"))]`. Added
  `parser::parse_bytes`, `parser::parse_text`, `threemf::list_plates_from_bytes`,
  `threemf::extract_plate_gcode_from_bytes`, `threemf::repack_gcode_3mf_bytes`,
  `validate::check_gcode`, `validate::JsonReport`, and `preview::to_data`, backed by a new
  `in_memory_bytes_pipeline_matches_file_apis` integration test.
- **CI and GitHub Pages builds.** Added a `wasm` job (`clippy -D warnings` + release
  `cdylib` build) to `.github/workflows/ci.yml` and bundled `vaseweld.wasm` plus sample
  slices in `.github/workflows/pages.yml`. `sim/demo.py` now writes the classic 3-card
  static index to `docs/demo/samples.html` instead of overwriting `docs/demo/index.html`.
- **README discoverability.** Surfaced the browser UI, closed-tip ornament recipe
  (`--vase-first --at <z>`), `.3mf` `auto` mode (PrusaSlicer, OrcaSlicer, BambuStudio), and
  honest scope notes (raw `.stl`/`.step` slicing requires a slicer engine; Cura `auto` mode
  is not yet implemented) above the fold.
- **Simulation helpers.** Switched `sim/analyse.py`, `sim/deposit.py`, and
  `tools/render_preview.py` to the stdlib `_gcode` helper (#12).

## 2.0.0

- **Pure Rust rewrite.** Replaced the Python package (`src/vaseweld/`), `vaseweld.py`,
  `pyproject.toml`, and PyInstaller single-file packaging with a standalone Rust crate
  (`edition = "2021"`, MSRV `1.82`). PyPI stays frozen at `1.9.1`.
- **Cross-platform native binaries.** Release CI now builds and smoke-tests
  `vaseweld.exe` (Windows, 3.55 MB stripped LTO vs 9.26 MB PyInstaller),
  `vaseweld-linux-x86_64` (Linux), and `vaseweld-macos-aarch64` (macOS Apple Silicon),
  published with `SHA256SUMS.txt`.
- **Byte-for-byte parity.** Verified `97/97` exact matches on the `tools/baseline.py`
  fixture matrix (including `.bgcode` decoding, Klipper absolute/relative E, PrusaSlicer,
  OrcaSlicer, and BambuStudio fixtures), plus exact LF-normalized preview HTML parity and
  Klipper motion-planner CI verification.
- **Full `1.9.1` feature parity.** Preserves uppercase `%02X` MD5 digests in repacked
  `.gcode.3mf` packages, honest read errors for missing/corrupt/unsliced `.3mf` inputs,
  deferred flavor-specific `--set` ownership checks on bare meshes, native `.bgcode`
  encoding (deflate, MeatPack, CRC32), transition-band Z-ladder compatibility, and
  `--scarf-length` / `--pressure-advance` ramps.
- Updated `sim/build_cases.py`, `sim/demo.py`, `tools/baseline.py`, and GitHub Actions
  workflows to run against the compiled `vaseweld` binary. Added `tests/cli_integration.rs`.

## 1.9.1

- **Uppercase MD5 checksums in repacked `.gcode.3mf` packages.** `repack_gcode_3mf()`
  now writes 32-character uppercase hex digests to `Metadata/plate_<N>.gcode.md5`,
  matching OrcaSlicer and BambuStudio's `%02X` formatting in `bbs_3mf.cpp`.
- **Honest error reporting for bad `.gcode.3mf` inputs in `weld`.** Parse `--normal`
  and `--vase` before selecting a `.gcode.3mf` output template so missing, corrupt, or
  unsliced `.3mf` inputs report their real read error instead of complaining that no
  `.gcode.3mf` template was provided.
- **Defer flavor-specific `--set` ownership checks on bare meshes.** When `vaseweld auto`
  runs with `--slicer auto` on a bare `.stl`/`.step` and an unhinted slicer path, validate
  `KEY=VALUE` syntax immediately and check pass-owned keys once `probe_slicer` identifies
  the slicer flavor, so OrcaSlicer/BambuStudio setups are not rejected by PrusaSlicer's
  owned-key list.
- Added regression tests covering uppercase MD5 digests, missing/corrupt/unsliced `.3mf`
  errors, deferred flavor `--set` checks, and standalone `vaseweld.py auto` driving a
  real cross-platform child-process fake OrcaSlicer runner. Updated stale `Limitations`
  entries in `README.md` and regenerated `vaseweld.py`.

## 1.9.0

- **Native Prusa Binary G-code (`.bgcode`) writer with deflate, MeatPack, and CRC32.**
  `src/vaseweld/bgcode.py` now implements `meatpack_encode()` and `encode()` matching the
  Prusa Binary G-code v1 specification (`GCDE` header, version 1, CRC32 checksum type,
  File/Print/Slicer metadata blocks, chunked G-code blocks with deflate compression and
  MeatPack encoding, and exact per-block CRC32 checksums). `meatpack()` also decodes raw
  UTF-8 bytes cleanly so non-ASCII comments round-trip intact. `weld`, `auto`, and in-place
  slicer post-processing hooks now write `.bgcode` outputs atomically via
  `atomic_write_bytes()`.
- **Local transition-band-only Z-ladder compatibility.** `compat.py` adds
  `local_layer_height()`, `transition_band()`, and `check_transition_band_compatible()`.
  When `cut_zs` are provided to `check_compatible()`, global `layer_height` matching is
  relaxed so adaptive or variable layer heights outside `[cut_z - h, cut_z + h]` are
  permitted while Z-ladder alignment inside every cut's transition band is strictly
  enforced. `_seam_step_warning()` now compares against the top slice's actual local step
  at the cut.
- **Opt-in tapered scarf-joint Z/E ramp and arc-length volumetric pressure advance.**
  Added `--scarf-length MM` (`scarf_length`) and `--pressure-advance SECONDS`
  (`pressure_advance`) to `weld` and `auto` (both default to `0.0`, preserving
  byte-identical output when disabled). Across transition layers, scarf-joint tapering
  applies a C1 smoothstep Z/E ramp while maintaining strict Z monotonicity, and volumetric
  pressure-advance pre-compensates `K * (v_E_i - v_E_{i-1})` to cancel first-order nozzle
  pressure lag.
- **Quantitative seam metrics in `sim/deposit.py`.** Added `SeamMetrics`, `seam_metrics()`,
  and `--metrics` / `--nozzle-lag` CLI flags (with lazy `numpy`/`PIL` imports for pure-stdlib
  metric analysis), verifying sharply reduced entry/max flow discontinuity, gap-relative
  seam overfill, and first-order nozzle-lag tracking RMSE.
- Regenerated standalone `vaseweld.py` for v1.9.0 and added 55 new regression, round-trip,
  adaptive-layer, standalone, and quantitative physics tests.

## 1.8.0

- **`vaseweld auto` now drives OrcaSlicer and BambuStudio in addition to PrusaSlicer.**
  Add `--slicer {auto,prusa,orca,bambu}` (default `auto`), matching the `.3mf` project
  flavor first (`Metadata/Slic3r_PE.config` vs `Metadata/project_settings.config`) and
  falling back to `PATH` and standard Windows, macOS (`.app`), and Linux install
  locations. For OrcaSlicer and BambuStudio projects, `auto` patches
  `Metadata/project_settings.config` JSON inside temporary copies for the normal and
  spiral passes (`spiral_mode`, `wall_loops`, `top_shell_layers`,
  `sparse_infill_density`, `enable_support`, `detect_thin_wall`), invokes
  `--slice <plate> --export-3mf`, and supports `--load` JSON profiles
  (`--load-settings` / `--load-filaments`) for bare `.stl`/`.step` inputs.
- **Native `.gcode.3mf` package read and write with zero runtime dependencies.**
  `weld`, `check`, `layers`, `preview`, and `auto` transparently read sliced
  `.gcode.3mf` archives (`Metadata/plate_<N>.gcode`), with `--plate N` selecting a plate
  and refusing ambiguous multi-plate packages until `--plate` is given. Writing
  `-o out.gcode.3mf` repacks the template `.gcode.3mf` atomically while preserving
  thumbnails, model geometry, and project metadata, recalculates the lowercase 32-char
  hex MD5 in `Metadata/plate_<N>.gcode.md5`, and updates filament totals in
  `Metadata/slice_info.config` where present.
- **OrcaSlicer and BambuStudio preflight and archive guards.** `preflight` now inspects
  `Metadata/model_settings.config` (`<plate>`, `<object>`, `<part>`, `extruder`) when
  `Metadata/Slic3r_PE_model.config` is absent, keeping single-object, single-material,
  and multi-plate fast-fail checks before slicing. Added streaming uncompressed-size and
  compression-ratio guards against corrupt ZIPs and zip bombs.
- Regenerated standalone `vaseweld.py` with `src/vaseweld/threemf.py` bundled and added
  unit, CLI, fake-slicer, and standalone `.gcode.3mf` regression tests.

## 1.7.1

- Preserve `as <alias>` bindings for `import` and non-relative `from ... import`
  statements in `tools/build_single_file.py` and regenerate `vaseweld.py`,
  fixing `NameError: name 'escape_html' is not defined` in standalone
  `vaseweld.py preview` and `vaseweld.exe preview`.
- Add regression tests for single-file import aliases and standalone `preview`
  execution, plus `preview` smoke checks in the CI package job and Windows
  release workflow.

## 1.7.0

- Add `check FILE --json` for machine-readable validation results, preserving
  the existing exit codes and human-readable default.
- Initialize extrusion and retraction validation from the header's actual state,
  excluding startup purges from retraction imbalance. Honor the last header
  extrusion mode and detect compact, lowercase and explicitly signed temperature waits.
- Match an inherited seam retraction before the incoming layer primes, including
  with `--no-seam-retract`; this option still preserves the source retraction state.
- Reject out-of-range or nonfinite profile and library flow ratios, unknown library
  `first_role` values, and incomplete MeatPack streams. Reset MeatPack's no-spaces
  mode on its reset command. Do not interpret decimal G-code subcommands as moves.
- Parse compact G-code without treating the extrusion word as a numeric exponent.
  `G1X10E2` now means X=10 and E=2, not X=1000 with no extrusion. This also fixes
  extrusion rewriting in space-stripped toolpaths, including decoded binary G-code.
  Compact `G92E...` resets and explicitly signed positive values are recognized too.
  Regression tests compare every welded move from compact and spaced input files.

## 1.6.0

- Preserve the source feed rate after generated seam travel/retraction moves
  and when switching to a section with a different inherited speed.
- Verify binary G-code CRC32 checksums, checksum completeness, decompressed
  sizes and supported encodings before interpreting commands or metadata.
- Escape filenames and provenance in HTML previews, including embedded JSON;
  template-like text in filenames is no longer substituted a second time.
- Exclude absolute-E retracting wipes from object placement measurements.
- Run the Klipper motion simulation in CI. The runner now fails on an unexpected
  weld rejection or a missing negative-control rejection instead of always exiting 0.
- Refuse a failed PrusaSlicer pass even if it leaves a G-code file behind. The
  error includes its exit code and final diagnostic; no hybrid file is produced.
- Protect projects and `--load` configs from collisions with either generated
  `--keep-slices` filename. Existing hard-link aliases are recognized as inputs too.
- Write welded G-code and HTML previews to a temporary sibling before replacing
  the destination. Failed writes or replacements preserve the previous file,
  including when a slicer hook updates its input in place.
- Improve `check`: track Z across separate travel and extrusion lines, decode
  absolute/relative E deltas, and exclude retractions and stationary priming
  from deposited-height checks.

## 1.5.0

- **`--set KEY=VALUE`, repeatable, on `auto`.** Changing one number no longer means
  writing an ini: the setting goes to both passes, after any `--load` file so it wins
  over it, and the key is taken in either spelling, the config's (`layer_height`) or the
  command line's (`layer-height`). Measured on 2.9.6 over `examples/vase.3mf`, which
  carries no settings and slices at the built-in 0.3 mm default: `--set
  layer_height=0.25` put `--layer-height=0.25` on both command lines and produced 160
  layers at 0.250 mm, welding at layer 23 with `check` passing. The nine settings the two
  passes have to own between them — `spiral_vase` and the six companions the spiral pass
  carries, plus the two layer-change retraction keys the normal pass hands back — are
  refused at the flag before anything runs, because a `--set` there would fight one pass
  or the other: `--set perimeters=3` would put the single wall back into the base the
  weld exists to avoid. A `--set` naming one of PrusaSlicer's own action flags is inert
  rather than dangerous, measured on 2.9.6: the pass's `--output` comes after the user's
  settings and wins, so `--set output=...` changes nothing.
- **A thirteenth review pass found three bugs the suite was green through, each with a
  test that fails without its fix.**
  - `auto --at 99` ran both slicing passes and then refused with "outside the weldable
    range ... of vase-spiral.gcode": an intermediate slice in a temporary directory the
    error handling deleted on the way out, so the file the message blamed was already
    gone when it was read. The cut is now validated against the first pass's ladder the
    moment that pass parses, before the second runs, and the message names the project.
    One slicing run rather than two, and a file that exists. Verified end to end on the
    real 2.9.6.
  - `preview x.gcode -o x.gcode` replaced the G-code with the HTML page: exit 0, no
    warning, the toolpath gone. Measured: an 80190-byte slice came back as 34811 bytes
    of `<!doctype html>`. The output-is-an-input guard `weld` and `auto` already had now
    covers `preview` too.
  - A source file with a space in its name broke the preview's banner read. The name was
    matched as a run of non-space characters, which stopped at the first space, matched
    nothing, and the whole weld layout then read back as empty: the page silently lost
    its colour-by-source and its weld marker. Names are matched up to the trailing
    " (role)" now, so `my base.gcode (normal)` reads back whole.

## 1.4.0

- **`vaseweld auto` slices the project for you.** Point it at a `.3mf` or any model PrusaSlicer
  opens and it runs both passes itself, normal and spiral vase, then welds them:
  `vaseweld auto vase.3mf --at 6.0 -o hybrid.gcode`. The manual route is unchanged and still works
  with OrcaSlicer and BambuStudio output; `auto` drives PrusaSlicer 2.9.x only, because the other
  two take a different command line and keep their settings in profile JSON rather than flags.
- The spiral pass carries the whole companion override set, not just `--spiral-vase`. PrusaSlicer's
  GUI turns off perimeters, top layers, infill, supports and thin walls alongside the checkbox, from
  a dialog that never runs headless. Measured against 2.9.6, three of those are already forced by
  `normalize_fdm`, two stop `validate()` refusing the slice outright when your profile has supports
  on, and `thin_walls` is the one that quietly moves the toolpath. `--spiral-vase=1 --thin-walls=0`
  reproduces the full set byte for byte; `--spiral-vase=1` on its own does not.
- A plate `auto` cannot weld is refused from the project file, before either slice runs. Two objects,
  two copies of one object, or parts assigned to different extruders all cost a message rather than
  two slicing runs.
- Both passes are compared layer by layer before welding. If the two Z ladders differ at all, `auto`
  names the first layer that disagrees and stops, rather than producing a plausible-looking file that
  does not print. Adaptive layer height causes this, and so do supports. PrusaSlicer will not slice
  spiral vase with support material at all, so the spiral pass never has them and the normal pass
  does, which moves the Zs apart. A profile with supports on is told so before the first pass, and if
  it gets as far as the ladder the abort names supports rather than guessing at layer height.
- Versions other than 2.9.x are called out. 3.0.0-alpha11 refactored the whole command line parser
  upstream, so `auto` refuses to drive a 3.x build unless you pass `--force-slicer-version`. Older
  builds warn and carry on.
- PrusaSlicer exits 0 and writes nothing when a slice fails, so the return code alone proves nothing.
  `auto` checks the file exists and reports the last line PrusaSlicer printed when it does not. An
  `-o` that cannot be written, into a directory that is not there or onto a directory itself, is
  refused before the first pass rather than after both, and so is a project that is a directory
  rather than a file, including `.` and a drive root, which used to reach a Python traceback. An
  `-o` pointing at any of the run's own inputs is refused as well. It used to overwrite them: onto
  the project it replaced the model with the G-code sliced from it, onto a `--load` ini it replaced
  your settings the same way, and onto one of the two derived names under `--keep-slices` it left
  the weld in place of the pass you asked to keep. `-o` anywhere else inside the kept directory
  still works.
- The normal pass really is a normal pass. Passing `--spiral-vase=0` turns the mode off, but when
  spiral vase arrives through `--load` PrusaSlicer folds it into the config before it looks at the
  command line, so an ini holding `perimeters = 3`, `top_solid_layers = 5`, `fill_density = 20%`
  still sliced its normal pass at `1`, `0`, `0%` with 0 perimeter and 0 infill sections: a hollow
  single-wall base, which is the one thing the weld exists to avoid. Layer-change retraction goes
  the same way at both the printer and the filament level, worth a retraction at every layer change
  on a profile that does not already retract before travel. The filament one is the one that
  matters, because where the two disagree the filament value wins, and an ini exported from
  PrusaSlicer never mentions it: an override nobody set is simply absent. `auto` now reads the
  project's own print settings, layers any `--load` ini over them the way PrusaSlicer does, and
  hands those five values back explicitly, the filament override as `nil` where the profile never
  set it, which reproduces a plain non-vase slice line for line. It hands them back on every run,
  not only when the merged config still says spiral vase is on, because `normalize_fdm` runs as each
  `--load` file is read rather than once at the end: a vase ini followed by an ini holding nothing
  but `spiral_vase = 0` still slices at `1`, `0`, `0%`. When nothing turned the mode on, what goes
  back is what the profile already said, or the slicer's own default for a key it never named, so
  that run gets a longer command line and the same G-code. A `.3mf` project's
  embedded settings turn out not to be clobbered like this, so for a project the overrides hand back
  what the file already said. Where the project was saved after accepting PrusaSlicer's "shall I
  adjust those settings" dialog the originals are gone from the file, and `auto` says so rather
  than pretending otherwise. It says it whenever the settings it is handed are the vase set, not
  only when the flag is still on, because an ini that turns the mode off and changes nothing else
  leaves exactly the same single-wall base. As a backstop it also reads `spiral_vase` back out of
  both sliced files and refuses to weld two passes that came out in the same mode, or the wrong way
  round.
- A plate is counted the way PrusaSlicer counts it. Objects parked as not printable are not on the
  plate, and volume extruder `0` means "inherit the object's extruder" rather than a second
  material, so neither is refused any more. A volume left at `0`, or carrying no extruder key at
  all, next to one assigned to extruder 2 is still two materials and is still refused. Support
  enforcers, blockers, modifiers and negative volumes lay no plastic, so they no longer read as a
  second material on an object printed with extruder 2. Copies are counted as copies: a copy is its
  own object in the model file, aliased to the first one's mesh, so two objects with two copies each
  are reported as two objects and four instances rather than four objects. A plate with an empty
  build section has nothing on it, and is refused as such rather than counted from the objects the
  project file still lists. Reading the plate streams
  the model rather than holding it: a 200 MB mesh cost about 450 MB of memory to find one tag at the
  end of the file, and now costs about 6 MB.
- `--at nan` is refused at the flag, along with `inf`, anything else that is not a number of
  millimetres, and the same for `--slicer-timeout`, which used to reach `subprocess.run` and raise
  with PrusaSlicer already launched. A timeout of zero or less is refused too, rather than starting
  a pass in order to kill it.
- A damaged `.3mf` gets the "not a readable 3MF" message rather than a Python traceback. Damage to
  the deflate stream raises `zlib.error`, which is not `BadZipFile` and was not caught, and damage
  to just the print settings got past the plate check to crash later. The weldable-range check was a pair of one-sided comparisons and nan is false against
  both ends, so it used to get all the way to a crash, after both slicing passes in the case of
  `auto`. The range check itself is a containment test now as well, so nothing gets through it that
  cannot name a layer.
- `--slicer-path` accepts a macOS `.app` bundle, not just the binary buried inside it, and the
  error for a directory with no slicer in it names something that exists on your platform. Where
  several versions are installed side by side, the newest is tried first by version number rather
  than by name, so 2.10.0 will outrank 2.9.6 when it ships.
- `--verbose` prints the exact command line each pass runs, quoted for your shell, before the output
  of that pass. `--keep-slices DIR` keeps both intermediate slices instead of using a temp dir, which
  is what the Z-ladder abort tells you to reach for, unless you already passed it, in which case the
  abort names the directory the two passes are sitting in. Running twice into the same kept directory
  is safe: each pass deletes its target first, so a failed slice can never weld the previous run's
  output.

## 1.3.0

- **Binary G-code (`.bgcode`) can be welded, checked, previewed and listed.** It used to be refused
  with a note telling you which setting to turn off, which is the first thing a Prusa MK4 or Core
  One owner hits, because binary G-code is on by default on those profiles. The decoder is in the
  package: the block structure, heatshrink and MeatPack, about 260 lines and still no dependencies.
  Binarising moves the config block and the filament and time totals out of the G-code stream into
  metadata blocks, so those are put back where a text file would have carried them and the
  compatibility check, the totals and the time remapping all work unchanged. Verified by welding a
  binary pair and a text pair sliced from the same model with the same flags: the two welds carry
  the same commands, line for line.
- The output is still text G-code. `-o something.bgcode` is refused rather than writing a text file
  under a binary name, which is a thing a printer would be entitled to reject.

## 1.2.2

- The demo printed a cylinder. Every fixture in this repository is a plain 20 mm tube, which is the
  right shape for a test (constant radius, so a bug in the weld has nowhere to hide) and the wrong
  one for showing someone a tool called vaseweld: the top view was a disc and the front view a
  rectangle, whichever section came from the vase slice. `examples/vase_40mm.stl` is a real vase
  profile now, with a belly, a neck and a flared lip, and the demo and the README lead image are
  built from slices of it. The test fixtures are untouched.
- `tools/make_cylinder_stl.py` is now `tools/make_stl.py --shape {cylinder,vase}`, one surface of
  revolution generator instead of two. The cylinders it writes are the same solid as the committed
  ones, triangle for triangle.

## 1.2.1

- The preview was broken on phones and on any HiDPI screen. It had no viewport meta tag, so phones
  laid it out at 980 px and zoomed out, and the canvases had no CSS width, so setting
  `canvas.width` for the device pixel ratio also changed the element's layout width and blew it up
  to 1560 px. Both are fixed: the canvas is sized by CSS and the backing store follows it.
- On a narrow screen the two views and the slider now fit one screen, with the controls pinned to
  the bottom. Before this the front view drew its content below the fold.
- The slider starts at the first weld rather than the last layer, which is the thing worth looking
  at rather than a finished lid.
- Redraws are throttled to one per frame, so dragging the slider on a phone does not queue work.

## 1.2.0

- **`vaseweld preview FILE`** writes one self-contained HTML page: the whole toolpath, every bead
  drawn at the width the G-code asks for, coloured by which slice it came from. Open it in any
  browser and drag the slider past a weld to watch stacked layers become a spiral. No server, no
  dependencies, nothing to install. It is how you show someone the tool works without a printer.
- **`python sim/demo.py`** welds the committed fixtures three ways, checks each result and builds
  the previews plus an index page, from a fresh clone with nothing installed.
- `.github/workflows/pages.yml` publishes that demo to GitHub Pages.
- Previewing is a single pass over the file rather than re-deriving the extruder state per layer,
  which took a 34k-line file from about 15 seconds to 0.16.

## 1.1.0

- **`--at` can be repeated.** Every cut alternates between the two files again, so
  `--at 12.4 --at 30` gives a solid base, a vase body and a solid lid in one run. Each seam gets its
  own travel, retraction match and flow ramp: the spiral ramps up where it starts and back down
  where it ends. This is the variant the slicer issues ask for most often after the feature itself.
- **`vaseweld layers FILE`** prints the Z ladder, the layer height and the weldable range, so you
  can pick a cut without guessing and re-running. `--all` lists every layer.
- A vase section only one layer tall ramps flow up but not back down, and says so.
- `weld()` now takes `(normal, vase, cut_z, first_role=...)` where `cut_z` is a height or a list of
  them. The old `bottom`/`top` plus `bottom_role`/`top_role` form is gone; the command line is
  unchanged apart from `--at` accepting repeats.

## 1.0.0

First release.

- `vaseweld weld` splices a normal slice and a spiral vase slice at a chosen Z height. Default is
  normal below and vase above; `--vase-first` inverts it.
- `--dry-run` reports the plan without writing, so you can confirm the snap first.
- `vaseweld check` verifies Z monotonicity, extrusion coherence, retraction balance and the
  temperature timeline on any G-code file.
- Output is always relative E. Absolute-E inputs are converted by differencing consecutive values,
  with `G92 E0` at the seam.
- Flow across the transition layer is ramped from `spiral_starting_flow_ratio` to 1.0, or from 1.0
  down to `spiral_finishing_flow_ratio`, matching what the slicer does at its own vase transition.
  Fallbacks are 0.8 and 0.25, overridable with `--start-flow` and `--finish-flow`.
- The seam travels to where the slice above expects the nozzle and matches the retraction state it
  assumes, so the first move after the weld neither drags a line nor starts under-primed. Slicers
  disagree about who owns the layer-change retraction, so this correction differs per slicer.
- Refuses to weld files that disagree on `layer_height`, `first_layer_height`, `nozzle_diameter`,
  `filament_diameter`, `bed_shape`, `printer_model`, object instance count or object placement, and
  names the field. `--force` downgrades this to a warning, and then reports what the
  mismatch does to the seam, such as a thick layer landing in a thin gap.
- Refuses multi-object and multi-extruder files, quoting PrusaSlicer's own validator.
- Refuses binary `.bgcode` with the setting to change.
- Understands three G-code layouts: PrusaSlicer and OrcaSlicer with a trailing config block and
  `;LAYER_CHANGE` / `;Z:` markers, and BambuStudio with a leading config block and
  `; CHANGE_LAYER` / `; Z_HEIGHT:` markers.
- Rewrites Klipper `SET_PRINT_STATS_INFO` counters, the total-layer comments and BambuStudio's
  `HEADER_BLOCK` totals, recomputes the
  filament totals, and remaps `M73` progress and the time estimate when the inputs carry remaining
  times. Strips the time comments when they cannot be recomputed.
- Runs as a slicer post-processing script: leave out the side the slicer is producing and it takes
  the trailing temp file, rewriting it in place. Reports `SLIC3R_PP_OUTPUT_NAME` when set.
- `sim/` runs every case through Klipper's own motion planner in Docker, including the hand splice
  vaseweld replaces, which the firmware rejects. `sim/deposit.py` then models the bead each move
  lays and draws the weld layer, which is where the hand splice's dragged thread is visible.
- Ships three ways from one source: a PyPI package with a `vaseweld` console script, a standalone
  `vaseweld.py` generated by `tools/build_single_file.py`, and a PyInstaller `vaseweld.exe`.
