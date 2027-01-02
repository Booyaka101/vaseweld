# PROGRESS

vaseweld 2.3.0:
Download the native binary from
[the release](https://github.com/Booyaka101/vaseweld/releases/tag/v2.3.0) (Windows, Linux, macOS),
or `cargo install --git https://github.com/Booyaka101/vaseweld`. Legacy Python `1.9.1` stays
frozen on PyPI (`pip install vaseweld==1.9.1`). Demo at https://booyaka101.github.io/vaseweld/.
Announced on
[PrusaSlicer #3204](https://github.com/prusa3d/PrusaSlicer/issues/3204#issuecomment-5551899954).

## 2.3.0

- Upgraded `docs/demo/index.html`, `src/preview_template.html`, `src/preview.rs`, and `sim/demo.py`
  to the Booyaka v3 design system (Pure Paper light / Crisp Obsidian dark, Signal Terracotta accent,
  Steel normal paths, translucent 1px borders, subtle elevation).
- Added proportional section strips with clickable seam ticks, dashed horizontal Z-seam markers,
  idle schematic diagram, metric ledgers, and keyboard playback/stepping (`Space`, Left/Right,
  Shift+arrow).
- Added `booyaka:theme` persistence, same-origin `postMessage` sync, `?embed=1` chrome suppression,
  and `html.escape` on `sim/demo.py` sample cards.

## 2.2.0

- Preserved inline G-code comments on G lines under `ENCODING_MEATPACK_COMMENTS` and stopped
  `respace_g_lines()` from inserting spaces after `;`.
- Preserved Type 5 `THUMBNAIL` blocks (PNG/JPG/QOI) from source `.bgcode` files into welded
  `.bgcode` outputs across CLI and WASM via a shared `frame_block()` helper.
- Added bounded `.bgcode` decompression (`64 MiB` per block, `256 MiB` total, capped prealloc,
  `ZlibDecoder::take(size + 1)`, and `read_bytes()` checked header reads).
- Eliminated panics on oversized finite `--slicer-timeout` values and out-of-range/reversed
  provenance banners in `preview::read_banner()` and `preview::to_data()`.
- Added `--normal-plate` and `--vase-plate` to CLI `weld`, updated PrusaSlicer per-extruder
  `filament used [g]`, reported stripped BambuStudio `; model printing time:` headers when `M73`
  is absent, and kept bare `M83`/`M82` shutdown retracts in the footer when `;TYPE:Custom` is
  missing.
- Updated stale `README.md` (`tests/test_weld.py` reference, plate flags, `.bgcode` notes) and
  CLI adaptive-layer hints.

## 2.0.0

- Ported `src/vaseweld/` to pure Rust (`Cargo.toml`, `src/*.rs`, `tests/cli_integration.rs`),
  replacing Python packaging and PyInstaller with stripped LTO cross-platform binaries
  (`vaseweld.exe`, `vaseweld-linux-x86_64`, `vaseweld-macos-aarch64`) + `SHA256SUMS.txt`.
- Verified `97/97` byte-for-byte parity on `tools/baseline.py` against Python `1.9.1`, exact
  LF-normalized preview HTML parity, Klipper Docker motion-planner simulation, and 0 cloned
  functions (`difflib` >= 0.55) across 115 Rust functions.

## 1.8.0, 1.9.0, and 1.9.1

- **1.8.0**: Added `src/vaseweld/threemf.py` for native `.gcode.3mf` read/write across `weld`,
  `auto`, `check`, `layers`, and `preview`, plus OrcaSlicer and BambuStudio support in `auto`
  (`--slicer {auto,prusa,orca,bambu}`, `--plate N`, `Metadata/project_settings.config` patching,
  `Metadata/model_settings.config` preflight, `--load-settings`/`--load-filaments` JSON profiles,
  and zip-bomb guards).
- **1.9.0**: Added native Prusa Binary G-code (`.bgcode`) writing (deflate, MeatPack, CRC32),
  transition-band-only Z-ladder compatibility for adaptive layer heights outside `[cut_z - h, cut_z + h]`,
  opt-in `--scarf-length` and `--pressure-advance` transition ramps, and quantitative seam metrics
  in `sim/deposit.py`.
- **1.9.1**: Fixed three issues found auditing the OrcaSlicer/BambuStudio `.gcode.3mf` implementation
  against upstream `bbs_3mf.cpp` and CLI edge cases:
  - `repack_gcode_3mf()` now writes 32-char uppercase hex MD5 digests (`%02X`, matching
    OrcaSlicer/BambuStudio `bbs_3mf.cpp`) instead of lowercase.
  - `weld` now parses `--normal` and `--vase` before choosing a `.gcode.3mf` template so missing,
    corrupt, or unsliced `.3mf` inputs report their real read error.
  - `auto` on a bare mesh with `--slicer auto` and an unhinted slicer path now defers
    flavor-specific `--set` ownership checks until `probe_slicer` identifies the slicer flavor,
    while still checking `KEY=VALUE` syntax immediately.
  - Updated stale `Limitations` entries in `README.md` (`.bgcode` writing and transition-band
    adaptive layer heights), added regression tests including a real child-process fake OrcaSlicer
    test for standalone `vaseweld.py auto`, and regenerated `vaseweld.py`.

1.5.0 is the thirteenth review pass and `--set`, both recorded at the end of the 1.4.0
section below.

A stranger can see it work without installing anything: `vaseweld preview` writes a self-contained
HTML page of the real toolpath, `python sim/demo.py` builds three of them plus an index from a fresh
clone, and `.github/workflows/pages.yml` publishes that to GitHub Pages.

## 1.4.0: `vaseweld auto`

`vaseweld auto project.3mf --at 6.0 -o hybrid.gcode` runs both slicing passes itself and welds them,
so nobody has to slice the same plate twice by hand. It drives PrusaSlicer 2.9.x only.

Everything below was executed on this machine against a real PrusaSlicer 2.9.6, not inferred.

- **The brief's mechanism claim was wrong for 2.9.6, and the argv it specified is still right.** The
  brief said the six companion keys the GUI toggles alongside spiral vase are all needed because
  libslic3r does not apply them headless. Measured:
  - `DynamicPrintConfig::normalize_fdm` (`PrintConfig.cpp:5523-5537`) already forces `perimeters=1`,
    `top_solid_layers=0` and `fill_density=0` whenever `spiral_vase` is on. Those three overrides are
    redundant.
  - `PrintConfig::validate` (`PrintConfig.cpp:5868-5881`) hard-rejects spiral vase together with
    `support_material` or `support_material_enforce_layers>0`:
    "Error: The composite configation is not valid: Spiral vase mode is not compatible with support
    material", exit 1, no file written. Those two overrides turn a hard failure into a working slice
    for anyone whose profile has supports on.
  - `thin_walls` is the only key nothing upstream corrects. `--spiral-vase=1 --thin-walls=0`
    reproduces the full companion set byte for byte; `--spiral-vase=1` alone differs by 16 lines and
    586 bytes.
  All seven flags are still passed, for the reasons above rather than the reason the brief gave.
- **PrusaSlicer 2.9.6 has no `--version`.** It exits 1 and prints the banner on stdout. `--help` is
  the only way to read the version, which is what `probe_slicer` does.
- **PrusaSlicer exits 0 on a failed slice and writes nothing.** "All objects are outside of the
  print volume" is exit 0. The return code proves nothing, so `run_slice` checks the output file
  exists and reports the last non-progress line PrusaSlicer printed when it does not.
- **PrusaSlicer's CLI `--export-3mf` never writes `Metadata/Slic3r_PE.config`**, not even with
  `--load`. A project exported that way carries the mesh and its bed position and no print settings,
  and slices at the built-in 0.3 mm default. That is why `examples/vase.3mf` slices at 0.3 mm, and
  it is documented in both `examples/README.md` and `tests/fixtures/README.md` rather than hidden.
- **The worked example runs.** `vaseweld auto examples/vase.3mf --at 6.0 -o vase-hybrid.gcode`
  resolved PrusaSlicer off `PATH`, ran both passes, found 133 layers at 0.300 mm from Z 0.350 to
  39.950, snapped the cut down to Z=5.750 (layer 19) and wrote 21294 lines. `vaseweld check` on the
  result is OK.
- **With no PrusaSlicer it exits 2** with exactly
  `PrusaSlicer not found. Pass --slicer-path, or install it from https://www.prusa3d.com/prusaslicer/`.
  Confirmed on this machine, where the only PrusaSlicer is a portable build outside every standard
  location.
- **271 tests, 270 pass and one is skipped** unless `VASEWELD_E2E=1`. That one drives the real
  binary end to end; it passes here with `VASEWELD_SLICER` pointed at the portable build. 161 of the
  271 predate this release and still pass unchanged.
- **The published artefact was run, not just built.** `python -m build --wheel`, installed into a
  fresh venv, and `vaseweld auto examples/vase.3mf --at 6.0` run through the console entry point
  produced the same 21294-line file, which `vaseweld check` passes.
- **The shared-code extraction changed nothing.** `_add_weld_options`, `_reject_bgcode_output`,
  `_weld_files`, `_ladder` and `_ladder_report` were pulled out of `_run_weld` and `_run_layers` so
  `auto` reuses them instead of cloning them. `tools/baseline.py` records `weld`, `check` and
  `layers` over the whole fixture matrix, 97 files: 25 welded G-code files and 72 CLI transcripts.
  Before and after the extraction they are identical byte for byte. Re-recorded after the version
  bump, the 25 welded files differ by exactly one line each, the `; vaseweld 1.4.0` provenance
  comment, and all 72 transcripts still match.
- **A review pass found five bugs the suite was green through, and each now has a test that fails
  without its fix.** The two that mattered:
  - The normal pass sent no `--spiral-vase` at all, so it inherited whatever the project or the
    `--load` ini said. Reproduced against the real 2.9.6: with `spiral_vase = 1` in the ini the
    "normal" slice came out carrying `; spiral_vase = 1` and three solid sections, which welds into
    a file whose solid base is a single wall. Both Z ladders match, so nothing downstream catches
    it. With `--spiral-vase=0` the same run gives `; spiral_vase = 0` and 55 solid sections.
  - `run_slice` treated an existing output file as proof the pass worked. Two runs of
    `--keep-slices` into the same directory, with the second failing, welded the first run's slices
    and reported success. Each pass now deletes its target before launching.
  The other three: volume extruder `0` means "inherit the default" and was being counted as a
  second material; objects parked as not printable were counted as being on the plate, both of
  which refused plates PrusaSlicer would happily slice; and a future 2.10.x would have been called
  "older than the 2.9.x".
- **A second review pass found four more, including one that made the first pass's headline fix
  half a fix.** Same rule: each has a test proved to fail without it, by reverting that one change
  and watching only its own tests go red.
  - `--spiral-vase=0` turns the mode off but does not always undo it. PrusaSlicer runs
    `normalize_fdm()` over the loaded config before the command line overrides land, so the keys it
    forces stay forced. The measurement first recorded here was wrong and the third pass below
    corrects it: a `.3mf`'s embedded settings survive, it is a `--load` ini that loses them.
    Measured on 2.9.6 through `--load`, an ini holding `perimeters = 3`, `top_solid_layers = 5`,
    `fill_density = 20%` sliced its normal pass at `1`, `0`, `0%`, giving 0 `;TYPE:Perimeter` and
    0 `;TYPE:Internal infill` sections. Argument order makes no difference; passing the values back
    explicitly does, and reproduces a plain non-vase slice section for section. `auto` now reads
    the project's embedded `Metadata/Slic3r_PE.config` and any `--load` ini over it, and hands them
    back. The same run now slices its normal pass with 199 perimeter and 260 internal infill
    sections. Where the values in the file *are* the vase set, nothing can recover them and `auto`
    says so instead of pretending.
  - Dropping extruder `0` outright let a genuinely two-material plate through: one volume at `0`
    beside one at `2` read as a single material. `0` means "inherit the object's extruder", so it
    now resolves through the object-level value rather than being discarded.
  - The Z-ladder abort always said "re-run with `--keep-slices`", and the line naming the directory
    sat below the `raise`. Someone who had already passed it was told to do it again and never told
    where to look.
  - `--slicer-path` at a macOS `.app` was rejected, and the error suggested two Windows `.exe`
    names on every platform.
- **A third review pass found five more.** Same rule again: revert the one change, watch only its
  own tests go red.
  - `normalize_fdm` eats layer-change retraction too, so the three settings handed back were three
    of four. The numbers in the finding did not reproduce, and the real ones are narrower: on a
    profile that retracts at a layer change anyway the key changes nothing, 200 retractions either
    way and 0 differing lines over two models. Set `retract_before_travel = 100` so the profile
    does not already retract and the normal pass drops from 200 retractions to 2, with 909 lines
    different. Worth the fourth slot, but not for the reason reported.
  - The second pass's headline measurement was overstated, and this pass caught it. A `.3mf`
    project's embedded config is not clobbered by `normalize_fdm` at all: with `--spiral-vase=0`
    alone the same kind of project slices its normal pass at `perimeters = 7`, the value it
    carries. Only the `--load` path loses the settings. The code stands, because handing them back
    is a no-op when the file already said them, but the README, the CHANGELOG and the comment now
    say what actually happens rather than what I assumed generalised.
  - One regex read both a project's `; key = value` block and a `--load` ini. In an ini `;` starts
    a comment, so a commented-out `;fill_density = 0%` was read as a live setting and handed back
    on the command line, which is worse than not reading the file at all. Two regexes now, one per
    format.
  - `merged_config` opened the source looking for print settings even when it was an STL, decoding
    megabytes of geometry as text to find nothing. Only a `.3mf` carries settings, so only a `.3mf`
    is opened.
  - `--keep-slices` printed the directory after both passes had finished, so the run that most
    needs the path, one where a pass failed, never printed it. It is printed before the first pass
    now.
- **A fourth review pass found six.** Four were fixed here, each with a test that fails without its
  fix. One did not survive being measured. The sixth I rejected wrongly, and round five caught it.
  - `normalize_fdm` clobbers `filament_retract_layer_change` as well, and that nullable filament
    override beats `retract_layer_change` wherever it is set, so handing the printer key back did
    not always restore the retraction. Measured on 2.9.6 with an ini setting both: through the vase
    ini the normal pass came out with the filament key at 0 against 1 for a plain slice, 398 lines
    shorter, a retraction and its unretract missing at every one of 199 layer changes. Re-run with
    every key normalize is suspected of touching set to something non-default, the two footers now
    differ in nothing at all, and the restored pass matches a plain slice line for line. This pass
    handed the key back only when the config named it, on the belief that a nullable option has no
    command line spelling for "unset". It has one, and the sixth pass below corrects it.
  - `_extruders_used` only counted volumes that carry an `extruder` key, and PrusaSlicer writes one
    only for a volume someone assigned by hand. An object at extruder 2 with one volume pinned to 1
    and one left alone read as a single material, so a genuinely two-material plate cost two full
    slices before `check_compatible` refused it.
  - Reading the plate decoded the whole of `3D/3dmodel.model` to find the `<build>` tag at the end
    of it. Measured: a 208 MB model costs 458 MB of memory that way. It streams the member now and
    stops at `</build>`, same answer in the same 0.3 seconds for 6.4 MB.
  - Install directories and AppImages were sorted by name, so 2.9.6 will outrank 2.10.0 the day it
    ships. They sort by version number now.
  - Not reproduced: that a 3MF's embedded config is applied after `--load`, so the project would
    win and a vase project plus a normal ini would still slice a single wall. It does not win. An
    ini holding 3/5/20% over a project holding 7/4/35% slices at 3/5/20%, key by key, which is what
    `merged_config` already models.
  - Rejected wrongly: that two objects with two copies each are reported as "4 objects". The file I
    built to disprove it gave its four build items objectids 1, 1, 2, 2, which is not how
    PrusaSlicer writes a copy. A copy is its own `<object>` in the model, aliased to the first
    one's mesh through `<components>`, with its own id and its own build item, while the config
    still lists the object once. So the ids really are distinct and the count really was wrong.
    Fixed in the fifth pass, against a file built the way `two_objects.3mf` is.
  - Fell out of measuring the first of those: PrusaSlicer ignores the first line of a project's
    `Metadata/Slic3r_PE.config`, which in a real project is the generator comment. A hand-built
    project that puts a setting on line one loses it silently. `project_3mf` already writes the
    header, so only the throwaway file used for the measurement was wrong, and the fixture now says
    why the line is there.
- **A fifth review pass found three, all of them real.** Two are the counting bugs the fourth pass
  got wrong or missed, and the third is a warning that stayed quiet in the case that needed it.
  - Two objects with two copies each read as four objects. `two_objects.3mf` settles how PrusaSlicer
    writes a copy: alias `<object>`s with their own ids pointing at the first one's mesh through
    `<components>`, one build item each, and the config still listing the object once. So the ids
    the config names are the objects and the rest are copies. A pair of pairs now reports
    "2 objects, 4 instances" and is refused as "a plate with 2 objects", where before it claimed
    four objects that are not there.
  - A support enforcer counted as a second material. Modifiers, blockers, enforcers and negative
    volumes carry no `extruder` key, and the fourth pass had just taught `_extruders_used` to give a
    keyless volume the object's extruder. An object printed with extruder 2 and carrying one
    enforcer read as extruders 1 and 2 and was refused outright. Only `ModelPart` volumes count now.
  - `unrecoverable_vase` was gated on `spiral_vase` being on, so the one case that most needs it
    said nothing: a project saved as a vase plus a `--load` ini holding only `spiral_vase = 0`.
    Measured on 2.9.6, that pair slices its normal pass at `perimeters = 1` with 0 perimeter and 0
    infill sections, and `auto` printed no warning at all. The flag is off and the settings are
    still the vase set, which is exactly the thing worth saying, so the check now looks at the
    settings rather than the flag and the wording follows.
- **A sixth review pass found three, all of them real, and the first is a hole in the fourth
  pass's own fix.**
  - `filament_retract_layer_change` went back only when the config named it, and an ini exported
    from PrusaSlicer does not name it: a nullable filament override that is unset is simply absent.
    So the common case left normalize's `0` standing, and `0` at the filament level beats the
    restored `--retract-layer-change=1`. `nil` is the command line spelling for unset, 2.9.6 takes
    it, and the belief that it had none was wrong. Measured on `cylinder_40mm` with an ini holding
    `retract_layer_change = 1` and nothing about the filament: the normal pass differed from a
    plain slice of the same profile by 405 lines, a retraction and its unretract at all 134 layer
    changes. With `nil` handed back the two toolpaths are identical, nothing to diff. Confirmed
    again through `auto` itself: `--keep-slices` shows the normal pass now matching the plain slice
    line for line, and the footer carries `filament_retract_layer_change = nil`. The key-by-key
    matrix that settles the mechanism is worth keeping: printer 1 with filament unset retracts,
    printer 0 does not, printer 1 with filament 0 does not, printer 0 with filament 1 does. The
    filament value wins whichever way it points. A profile whose travel threshold is 0 retracts at
    every travel anyway and shows none of this, which is what made the first attempt to measure it
    come out blank.
  - `_mode_divergence` had one branch for "both on" and used the other for everything else, so two
    passes that came out the wrong way round were reported as "both passes were sliced with spiral
    vase off (spiral_vase=1 and 0)", which contradicts its own numbers. That case now says the
    normal pass came out as a vase and the spiral vase pass came out normal.
  - `-o` into a directory that does not exist ran both passes in full and then failed to write,
    which is the waste `preflight.py` exists to prevent. The destination is checked before the
    first pass now, after the `--keep-slices` directory has been created, because `-o` inside the
    directory you are keeping the slices in is a reasonable thing to ask for and refusing it would
    have been a worse bug than the one being fixed.
- **A seventh review pass found two, both real, and the second is the worst bug of the loop.**
  - `auto` never said anything about supports until both passes had already run. The spiral pass
    cannot carry them, because `validate()` refuses spiral vase with support material at all, so it
    is always sliced with `--support-material=0`. The normal pass keeps them, supports move the
    layer Zs, and the two ladders then disagree. Measured on three support configurations, default
    contact distance, `support_material_synchronize_layers = 1` and
    `support_material_contact_distance = 0`: all three diverge. So two full slices bought an abort
    whose message blamed adaptive layer height, which was not what happened. The profile is checked
    before the first pass now and says what the spiral pass loses, and if it gets as far as the
    ladder the abort names supports rather than adaptive layers.
  - Handing the vase settings back was gated on the merged config saying spiral vase is on, and
    `normalize_fdm` does not run once over the merged config. It runs as each `--load` file is read.
    Measured on 2.9.6: `--load vase.ini --load off.ini`, where the second file holds nothing but
    `spiral_vase = 0`, still slices at `perimeters = 1`, `top_solid_layers = 0`, `fill_density = 0%`
    and both retraction keys at 0, a 41325-line body difference from a plain slice of the same
    profile, while the merged config says the mode is off and the gate kept quiet. The gate is gone
    and the settings go back every time. Two measurements say that is safe rather than merely
    convenient: slicing with no config at all and slicing with the five defaults passed explicitly
    give a 0-line body diff, so the fallbacks are 2.9.6's own built-ins; and the CLI does not
    resolve `inherits`, so a key a `--load` ini never names really does resolve to the built-in
    default and not to some parent preset's value. An ini holding only
    `inherits = Original Prusa i3 MK2` slices at `retract_layer_change = 0` with an empty
    `printer_model`, the parent ignored outright. Confirmed end to end on a plain profile that sets
    `retract_layer_change = 1`: the normal pass now carries six overrides instead of one, keeps the
    profile's own `1`, and its body matches a plain slice of the same file line for line.
- **An eighth review pass found two, and one of them predates this branch.**
  - `vaseweld auto .` died with a Python traceback instead of "`.` is a directory, not a model".
    The default output name is built from the project's stem, and `Path(".").with_name(...)` raises
    `ValueError: has an empty name`. The same for `..`, an empty string and a drive root. Preflight
    already had the right message for a directory with a name, so it runs before the name is built
    now, not after.
  - `--at nan` ran both slicing passes to completion and then crashed on
    `IndexError: list index out of range`. The range check was a pair of one-sided comparisons,
    `cut_z < lowest or cut_z > highest`, and nan is False against both, so it sailed through and
    `_snap` found no layer at or below it. The hole is in `weld.py` and is as old as `weld`, but
    `auto` is what makes it cost two slicing runs. Both ends are fixed: the check is a containment
    test, which nan fails the way it should, and `--at` refuses anything that is not a finite number
    at the flag, so nothing runs at all. `--at inf` used to reach the range message after slicing
    and is now refused with the rest.
- **A ninth review pass found two, and both are the same shape as the eighth pass's.**
  - `--slicer-timeout nan` reached `subprocess.run(timeout=nan)` and died on
    `ValueError: Invalid value NaN`, with PrusaSlicer already launched. `run_slice` catches
    `TimeoutExpired` and `OSError` and neither is that. The `--at` check from the eighth pass came
    out into `_finite`, which both flags now use, so the message differs and the rule does not.
  - A `.3mf` whose `<build>` section has no items in it was reported as "1 object" and cost a
    slicing run. `_printable_items` returned `None` for a build section with nothing in it and for
    no build section at all, and only the second means "this file does not say, count the config
    instead". An empty plate is `[]`, which the `instances < 1` guard already handles: built from
    `cylinder_6mm.3mf` with its one `<item>` removed, `auto` used to print `1 object` and then hand
    PrusaSlicer a file it refused to load, and now says the plate has nothing on it set to print
    before anything runs.
- **A tenth review pass found four, all of them ways a run ends in a traceback rather than a
  message.**
  - A 3MF whose deflate stream is damaged raises `zlib.error`, not `zipfile.BadZipFile`, and
    neither `inspect_plate` nor `print_config` caught it. Reproduced by flipping 30 bytes inside
    one member of `cylinder_6mm.3mf`: the run died on
    `zlib.error: Error -3 while decompressing data`. Both now catch it, along with `EOFError` for a
    truncated one. Damage to only `Metadata/Slic3r_PE.config` gets past preflight, which reads a
    different member, so that one had to be fixed in `print_config` too. It reads as no config at
    all, which is the same answer the module already gives for any unreadable config and the same
    one PrusaSlicer reaches: the slice comes out at its built-in defaults either way.
  - `--slicer-timeout 0`, and anything below it, launched PrusaSlicer and killed it at once for
    "did not finish within 0s". `_finite` takes a `positive` flag now. `--at` keeps accepting
    negatives, because a cut below the bed gets the weldable range printed at it, which is a more
    useful answer than a usage error.
  - `TemporaryDirectory.cleanup()` can raise on Windows while anything still holds a file in the
    directory, which turns a written, welded, finished run into a traceback and hides the real
    error when a pass has already failed. `ignore_cleanup_errors=True` has been there since 3.10,
    which is this project's floor. The test holds a file open across the exit and fails without it
    on this machine, so it is a real test here rather than a POSIX no-op.
- **An eleventh review pass found two, and the first destroys the file it was given.**
  - `vaseweld auto project.3mf -o project.3mf` overwrote the project with G-code. Reproduced: a
    274030-byte `.3mf` came back as a 582789-byte G-code file, and the model was gone. Nothing
    checked, because `_reject_unwritable_output` was looking at whether the target could be written
    rather than at what was already there. `-o` onto the project is refused now, by `samefile`
    rather than `==`, since the same file has more than one spelling on Windows. `weld` is
    deliberately left alone: as a slicer post-processing script it is handed the file it is meant to
    rewrite in place, so an output that is also an input is the normal case there.
  - With `LOCALAPPDATA` unset, `os.path.join("", "Programs")` is `"Programs"`, which is truthy and
    relative, so the `if not root: continue` guard passed it through and the slicer search globbed
    the working directory. Demonstrated by running from a directory holding
    `Programs/PrusaSlicer-2.9.9/prusa-slicer-console.exe`, which the search offered up as an install.
    The join only happens when the variable is set now.
- **A twelfth review pass found two, both the eleventh pass's bug wearing a different name.**
  - `-o` onto a `--load` ini overwrote it. Reproduced: a 19-byte `print.ini` came back as 861869
    bytes of G-code, exit 0, no warning. The eleventh pass guarded the project because that is the
    input it was looking at, and the `--load` files are inputs in exactly the same way. The guard
    takes a list of taken names now instead of one path, so adding the next one is a tuple entry.
  - `-o` naming one of the two derived slice paths under `--keep-slices` replaced that kept pass
    with the weld. Reproduced: `--keep-slices kept -o kept/vase-normal.gcode` left the kept
    `vase-normal.gcode` as the 582785-byte weld, so the thing `--keep-slices` exists to hand you was
    the one file it did not keep. Both derived names are taken now. `-o` anywhere else inside the
    kept directory still works, which is a reasonable thing to ask for and has a test of its own.
  - The guard moved after the workdir is created for that reason, and the `--keep-slices` line is
    printed before it, so a refusal still tells you which directory the names it is complaining
    about live in. `samefile` will not do here, because the two slices do not exist yet, so the
    comparison is `normcase(realpath())`, which also catches the project by a different spelling.
- **A thirteenth review pass found three, and shipped the backlog's `--set`.** Same rule:
  each fix has a test proved to fail without it, by stashing the source changes and
  watching only its own tests go red.
  - `auto --at 99` ran both passes and then refused naming `vase-spiral.gcode`, an
    intermediate slice in a temporary directory the error handling deleted on the way
    out of the very `with` that raised it. The file the message blamed never existed by
    the time anyone read the message. The first pass's ladder can answer the question
    alone, because the two ladders have to agree before anything welds anyway: the cut
    is validated the moment pass 1 parses, the spiral pass never runs, and the message
    names the project. The refusal itself moved into `range_error`, which `_snap` and
    the pre-check share, so `weld`'s wording cannot drift from `auto`'s. Verified end to
    end against the real 2.9.6: `auto examples/vase.3mf --at 99` prints `pass 1/2
    normal` and nothing else, then refuses with "Valid range is Z 0.650 to 39.950
    (layers 2 to 133 of vase.3mf)". The 97-file `tools/baseline.py` matrix is unchanged
    byte for byte, because for `weld` the message is the message it always was.
  - `preview x.gcode -o x.gcode` overwrote the G-code with the HTML page, exit 0, no
    warning. Reproduced: an 80190-byte slice came back 34811 bytes of `<!doctype html>`.
    The containment test the eleventh and twelfth passes built for `weld` and `auto` is
    now `_same_file`, and `preview` refuses an output that is the input with it.
  - A source name with a space in it, `my base.gcode`, read back from the provenance
    banner as nothing at all. `_BANNER_SLAB` matched the name as `(\S+)`, which stopped
    at the first space and matched nothing, and `read_banner`'s own consistency check
    then threw away the layout it had half-read. The preview lost its colouring and its
    weld marker without a word about why. The name matches up to the trailing "
    (role)" and the pattern anchors at the end of the line now, so `my base.gcode
    (normal)` reads back whole and a name with parentheses in it lands on the last
    parenthesised word rather than the first.
- **`--set KEY=VALUE`, repeatable, on `auto`, measured against the real 2.9.6.** The
  backlog called this a small change, and it was once the refusal set was right.
  `--set layer_height=0.25` over `examples/vase.3mf` — which, having been exported from
  the command line, carries no settings and slices at the built-in 0.3 mm default — put
  `--layer-height=0.25` on both command lines, after any `--load` ini so it wins over
  it, and produced 160 layers at 0.250 mm from Z 0.350 to 40.100, welding at layer 23
  with `check` passing. Either spelling of the key is taken, `layer_height` or
  `layer-height`, because the G-code footer says one and the command line says the
  other. Nine keys are refused at the flag, before anything runs: `spiral_vase` and the
  six companions the spiral pass carries, plus the two layer-change retraction keys the
  normal pass hands back — `VASE_CLOBBERED`'s five plus the four only the spiral pass
  uses, so the two tables remain the single source of truth and a key added to either
  is one literal away from being refused rather than one memory away. A `--set` naming
  one of PrusaSlicer's action flags was measured rather than assumed: `--set output=`
  beside `--keep-slices` changed nothing, because the pass's own `--output` comes after
  the user's settings and PrusaSlicer takes the last one, its own progress lines
  naming the kept slice.
- **CI caught two the review loop could not, because the loop only ever ran on Windows.**
  The first PR run went red on all four Linux jobs and all four macOS jobs and green on all four
  Windows ones. Both failures were mine, added on this branch, and both were the test rather than
  the code: `_binary_hint` correctly names `prusa-slicer-console.exe`, `PrusaSlicer.app` or
  `prusa-slicer` depending on the platform, and two tests asserted the Windows string. The weaker of
  the two also passed for the wrong reason on Linux, matching `prusa-slicer` in an `or`, and only
  failed on macOS where the hint capitalises it. The two were near-copies of each other, so they are
  one parametrized test now that runs all three platforms through a patched `sys.platform` and
  asserts the hint each should get. It fails on two of the three cases when `_binary_hint` is
  flattened to the Windows string, which is the check neither of the old pair made.
- **Clone check.** difflib over the line lists of every new function against all 112 functions in
  the package. The first pass put `probe_slicer` against `run_slice` at 38.2%: both built the same
  six-keyword `subprocess.run` call, and the review pass had just added `stdin=DEVNULL` to each of
  them by hand, which is exactly the drift the rule is there to catch. The call moved into
  `_capture` and each caller kept its own timeout message. The highest similarity anywhere is now
  22.2%, `slicer_argv` against `run_slice`, which share only the argv they pass. Nothing else
  clears 21%. Re-run over the second pass's new functions: the highest is `unrecoverable_vase`
  against `_mode_divergence` at 26.1%. They both phrase a complaint about spiral vase and share
  nothing else, one reading the config before slicing and one reading the G-code after, so they
  stay apart. `multi_material_3mf` took an `extruders` argument rather than growing a near-copy for
  the `(0, 2)` case, and `_replace_member` learned to add a missing member rather than gaining a
  sibling that only appends. The third pass added no functions at all, only changed existing ones,
  so there was nothing new to diff. The fourth added three, `_newest_first`, `_read_build` and
  `_extruder`, against 153 functions in the package: the highest is 13.3% and the two short ones
  score 0% against everything, sharing not one line with anything else. The fifth added one,
  `_is_part`, and the sixth one, `_reject_unwritable_output`, both scoring 0% against all 434
  functions in the repository including the guard each sits next to. Their new tests peak at 46%
  against the test they are modelled on, which is two assertions and a fixture edit in common. The
  seventh added `supports_are_on`, `dropped_supports` and `_ladder_cause`, topping out at 24.0%,
  `dropped_supports` against `unrecoverable_vase`: both return a sentence or `None` after reading
  the config, and say entirely different things about entirely different keys. The truthiness rule
  they share is real duplication, so it came out into `_is_on` rather than being written twice.
  Removing the spiral vase gate left `_vase_is_on` with no callers and it is gone; ruff does not
  flag a private module function nobody calls, so that one is on the reader. The eighth added one,
  `_cut_height`, at 30.0% against `_retract_length` in `validate.py`, which is the shape of a
  try/except round a `float()` and nothing else. Its two fixes needed no new tests of their own
  either: the nan and inf cases went into the parametrize list of the range test that was already
  there, rather than a near-copy of it. The ninth turned `_cut_height` into `_finite` so `--at` and
  `--slicer-timeout` share one rule, and its empty-plate case went into an existing parametrize list
  the same way. `_finite` scores 84.2% against the `parse` closure it returns, which is the checker
  reading a nested function's lines twice, once on its own and once inside its parent. Worth saying
  out loud rather than reporting as clean: it is an artefact of the measurement, not a pair of
  functions. The tenth added one, `corrupt_member` in `conftest.py`, at 10.0% against
  `_replace_member` beside it: both open a zip and write it back, and share no lines doing it. Its
  three new tests all score under 19%. The eleventh added no functions, only two tests, the higher
  at 25.0% against the `-o` guard test beside it. The twelfth widened
  `_reject_unwritable_output` rather than adding a second guard beside it, so it added no
  functions either. Of its three new tests the two refusals sit at 31.6% against the guard
  test they are modelled on, and the third, which proves `-o` beside the kept slices still
  works, is at 54.5% against `test_keep_slices_leaves_both_passes_on_disk`. That one is close
  and it stayed: the two run the same command and then assert different things about what is
  on disk, and folding them into one parametrized test would hide which of the two broke.

## Verified working

Every claim below was executed on this machine, not inferred.

- **Phase 0 resources**: all seven URLs in the brief re-fetched and confirmed, including the exact
  quotes. PrusaSlicer #3204 is open with 88 reactions and 42 comments, last touched 2026-09-02 by
  the legacy-issue bot. OrcaSlicer #4625 is closed `not_planned` (the repo moved to
  `OrcaSlicer/OrcaSlicer`, so the API URL redirects). Cura #7893 is open with 27 comments.
  BambuStudio #9657 is open. `SpiralVase.cpp` carries the `transition_in` / `transition_out` logic
  and the FIXME about relative extruder distances. The two PrusaSlicer refusal strings were pulled
  out of the shipped `PrusaSlicer.dll` rather than paraphrased.
- **Fixtures are real slicer output.** PrusaSlicer 2.9.6, OrcaSlicer 2.4.2 and BambuStudio
  02.08.02.61 were downloaded as portable builds and driven from the command line. Nothing in
  `tests/fixtures/` was hand-written. `tests/fixtures/README.md` has the exact commands.
- **Three delivery paths, byte-identical output.** Wheel installed into a clean venv, standalone
  `vaseweld.py`, and a PyInstaller `vaseweld.exe` built and run on Windows. All three produced
  sha256 `5c03b42c1bf4ac10...` for the same weld.
- **The suite passes** with `python -m pytest`, 290 tests in about 45 seconds. That includes a
  matrix that welds all three slicers in both directions at two cut heights and runs `check` on
  every result.
- **Three slicers, both directions, two cut heights.** All twelve welds pass `vaseweld check`.
- **A real printer firmware accepts the output.** `sim/` builds Klipper for its `linux` MCU target
  in Docker and runs `klippy` in batch mode, which plans every move through the real cartesian
  kinematics and the real extruder limits. Both vaseweld welds plan cleanly in both extruder modes;
  the hand splice people use today is rejected outright with 40 moves over the extrusion limit, the
  worst at 72.5 mm^2 against a 0.64 mm^2 ceiling. `.github/workflows/simulate.yml` runs it on main
  and asserts both halves of that result, so the harness cannot silently stop being sensitive.

## The three real defects the review pass found

All three came from testing against a slicer the first implementation had not seen. Every test was
green against PrusaSlicer alone.

1. **The first move after the seam dragged a line across the print.** A vase layer assumes the
   nozzle is already on its spiral, because in the source file the previous layer ended there. After
   a weld it is wherever the other file stopped, so the first spiral move extruded across 10 mm of
   open air. The seam now travels to the position the slice above expects.
2. **BambuStudio welds came out double-retracted.** PrusaSlicer and OrcaSlicer put the layer-change
   retraction at the start of the next layer; BambuStudio puts it at the end of the previous one and
   splits it between a wiping move and an E-only tail. Adding a fixed retract at the seam left the
   nozzle 0.8 mm under-primed for the rest of the print. The seam now computes the difference
   between the retraction state the file below leaves and the state the file above assumes, and
   emits only that. This also forced `check` off a line-counting retraction model onto a running
   retracted-state model, which is the only one that works across all three slicers.
3. **The retraction correction was inserted in the wrong place.** For a BambuStudio vase-first weld
   it landed after the incoming layer's own `G1 E0.8` unretract instead of before it, so the nozzle
   over-primed by a full retraction, blobbed, and then retracted immediately before printing. Found
   by running `check` on the shipped exe's output rather than trusting the unit tests. The seam now
   distinguishes lines that belong at the boundary from lines that belong just before the first
   printing move, and there is a 12-case matrix test that welds every slicer in both directions at
   two heights and runs `check` on each result.

## Handled in the last pass

- **Binary G-code is read now, not refused.** PrusaSlicer turns it on by default for the MK4 and
  the Core One, so "turn off Supports binary G-code and re-slice" was the first thing a large share
  of the target users would have hit. The decoder is in the package rather than shelled out to the
  `bgcode` converter, which keeps the zero-dependency promise and works on a machine that has never
  heard of libbgcode. Checked three ways: the decoded fixture carries the same commands as its text
  twin line for line, a weld of the binary pair carries the same commands as the weld of the text
  pair, and the 2.3 MB vase decodes in 0.51 s. The first heatshrink loop took 5.48 s for the same
  file; inlining the bit reader and copying non-overlapping matches by slice fixed that.

- **The demo printed a cylinder.** Every fixture here is a 20 mm tube, measured at 19.6 mm wide at
  layers 6, 61, 121 and 200, so the top view was a plain disc and the front view a plain rectangle
  no matter which section came from the vase slice. The weld was right and the demo did not show it.
  `examples/vase_40mm.stl` is now a real profile with a belly, a neck and a flared lip, sliced twice
  by PrusaSlicer 2.9.6 into `examples/vase_normal_40mm.gcode` and `examples/vase_spiral_40mm.gcode`.
  `sim/demo.py` and the README lead image come from those. The test fixtures are untouched, so all
  138 tests still run against the shape that makes weld bugs obvious.

- **The preview was broken on every phone and every HiDPI screen.** No viewport meta tag, and the
  canvases had no CSS width so the device-pixel-ratio resize fed back into layout and grew them to
  1560 px. It was only ever checked at 1180x900 with dpr 1, which is the one configuration that
  hides both faults. Now verified at 360, 390, 414, 768, 1180 and 1440 across dpr 1, 2 and 3, by
  measuring that the drawn content of both canvases lands inside the viewport rather than by
  looking at a screenshot.

- The repository branch was `master` while both workflows trigger on `main` and the README links
  `raw.githubusercontent.com/.../main/vaseweld.py`. CI would never have fired. Renamed to `main`.
- CRLF input now has a test. The behaviour was already right (the newline style is detected and
  reproduced) but nothing proved it.
- `--force` could squeeze a thick layer into a thin gap in silence. Welding a 0.2 mm file to a
  0.3 mm one leaves a 0.2 mm step that the layer above expects to be 0.3 mm, so it lays 150% of the
  material the gap can take. It now says so on stderr.

## What is not done

- **No physical print.** Two simulations stand in for it. Klipper's own host process plans every
  move through the real kinematics and extruder limits, and `sim/deposit.py` models the bead each
  move lays, reproducing the slicer's own 0.450 mm nominal width and showing the weld layer at
  0.425 mm where the ramp starts. Between them they prove the file is executable and that the
  material lands where it should. Neither can prove layer adhesion or surface finish. Only a print
  can.
- **No photo of a physical print in the README.** There is no printer and no camera here. The README
  leads with a labelled render of the real welded toolpath instead, generated by
  `tools/render_preview.py` from the actual output file. The brief asked for a photo; substituting a
  render is the honest option, and it is captioned as a render. **This is the one thing to replace
  before posting anywhere**: print the hybrid, photograph it, drop it in as the lead image.
- **Nobody has printed one.** The comment on #3204 asks for exactly that, so the next real signal
  comes from a stranger, not from here.

## Shipping steps for the owner

1.5.0's ship, executed on 2026-10-05: the thirteenth-pass commit and the version bump
pushed to `main`, CI green on the head commit through the check-runs API, the wheel
built and run from a clean venv before `twine upload`, and `v1.5.0` tagged so the
release workflow attaches the exe, wheel, sdist and standalone `vaseweld.py` itself.
1.4.0 went out the same way on 2026-09-15, tag `v1.4.0` on `33b7884`.

Still open for the owner:

1. Post the reply drafted in `docs/draft-3204-reply.md` on
   [PrusaSlicer #3204](https://github.com/prusa3d/PrusaSlicer/issues/3204). It answers greenveg
   directly and asks again for someone to print one. The bot auto-closes legacy issues around
   2026-09-23, so this wants posting before then.
2. Still open from 1.3.0: print the hybrid, photograph it, replace `docs/weld-preview.png` as the
   lead image and keep the render lower down where it explains the mechanism. The r/3Dprinting and
   r/prusa3d posts come after, with a print in hand.

Done in earlier releases: the public repo with CI green across Linux/macOS/Windows on Python 3.10
to 3.13; PyPI, where `pip install vaseweld` from a clean venv produces byte-identical output to the
local wheel; the `v1.3.0` release on `26155da` with all 16 checks green; GitHub Pages at
https://booyaka101.github.io/vaseweld/, rebuilt on every push; and the 1.3.0 announcement on #3204
as [#issuecomment-5551899954](https://github.com/prusa3d/PrusaSlicer/issues/3204#issuecomment-5551899954).

## Added in 1.1.0

- **Repeatable `--at`.** Every cut alternates between the two files again, so one run can produce a
  solid base, a vase body and a solid lid. Each seam gets its own travel, retraction match and flow
  ramp. Verified through Klipper (`5_*_vaseweld_two_cuts` plans cleanly) and through the deposition
  model at both seams: 0.425 mm ramping in at layer 62, 0.239 mm ramping out at 149, 0.450 mm again
  at 150.
- **`vaseweld layers FILE`** prints the ladder and the weldable range.

## Next steps, in the order they are worth doing

- **A cut nobody has to choose.** `--at` still wants a number. `auto` has both slices and the mesh,
  so it could suggest one: the lowest Z where the cross-section stops changing much, which is where
  a vase body can start without the spiral having to chase a shape. Print it as a hint first and
  only then consider `--at auto`, because a wrong automatic cut is worse than no automatic cut.
  (`--set KEY=VALUE`, OrcaSlicer/BambuStudio `auto`, and `.gcode.3mf` packaging are done, above.)
- **Real OrcaSlicer/BambuStudio E2E test behind `VASEWELD_E2E=1`.** `test_auto.py` has a live
  PrusaSlicer E2E test; add optional `VASEWELD_ORCA_SLICER` / `VASEWELD_BAMBU_STUDIO` live E2E
  hooks for machines with those slicers installed.
- **Per-plate `slice_info.config` time prediction update.** When `weld()` recomputes print time
  from `M73` remaining times, propagate the updated duration into `Metadata/slice_info.config`'s
  `<metadata key="prediction">` alongside `used_m` and `used_g`.
- **A PrusaSlicer 3.x gate that means something.** The current one refuses on the series number
  because 3.0.0-alpha11 refactored the argument parser, which is honest but blunt. When a 3.x
  release exists, run the fixture matrix against it and either widen `VERIFIED_SERIES` or record
  exactly what broke.
- **Cura.** `parser.py` already recognises Cura's `;LAYER:` markers, but Cura writes no config block,
  so `compat.py` would fall back to the first-layer footprint alone, and there is no Cura fixture.
  Do not claim Cura support until there is one.
- **Sequential (`complete_objects`) plates**, where more than one object is legitimate because they
  print one at a time.
