# tridi-step (vendored patch)

Vendored from crates.io `tridi-step` 3.2.0 (MIT OR Apache-2.0) and wired in via
`[patch.crates-io]` in the root `Cargo.toml`. The changes to
`src/parent.rs`:

- `StepMesh` gains `total`, the number of solids the helper listed in the
  file, so a load cut short by a deadline or cap can report "N of M solids".
- `read_frames` skips a solid frame over `MAX_FRAME_BYTES` (1.5M triangles)
  without allocating it. The helper's memory cap does not cover this process,
  and decoding a frame costs about three times its size.

The helper meshes the window's fine pass finer than the published crate:
linear deflection 0.05% of a part's size and angular deflection 0.2 rad
(`helper/occt.cpp`, `FINE`), where the crate uses 0.1% and 0.4 rad. Those
settings remain as `STANDARD`, asked for with `--standard`
(`Purpose::ViewStandard` in `src/parent.rs`), for a file whose fine pass
gives more triangles than the viewer shows.

Everything else is byte-identical to the published crate.

The crate's own tests are not part of the previewer's `cargo test`. The
frame-reader test needs no OpenCASCADE:
`DOCS_RS=1 CARGO_TARGET_DIR=<scratch> cargo test --release --lib -- an_oversized`
run in this directory (delete the `Cargo.lock` it creates).
