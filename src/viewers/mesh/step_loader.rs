// SPDX-License-Identifier: GPL-3.0-only

//! STEP (.step/.stp) through OpenCASCADE, run in the helper process that
//! `tridi-step` embeds: a part that takes minutes to heal, a C++ crash or a
//! runaway allocation stays in the helper, which is killed when the
//! deadline or triangle cap is hit. Assembly placements are applied;
//! colors are ignored (gray shading like every other mesh format).

use super::loader::{Loaded, MeshLoader};
use super::parse::{MAX_TRIANGLES, Mesh};
use crate::viewers::load::CancelToken;
use std::path::Path;
use std::time::{Duration, Instant};
use tridi_step::{Purpose, StepError};

/// Wall-clock budget for the whole file, helper start-up included.
pub const STEP_DEADLINE: Duration = Duration::from_secs(90);

/// Resident memory the helper may use, summed over this process's children.
/// OpenCASCADE on a very large assembly reaches several GB; past this the
/// helper is killed and the file gets the info card.
pub const STEP_MEMORY_CAP: u64 = 4 * 1024 * 1024 * 1024;

/// How often the helper's memory is sampled (reading /proc costs a scan).
const MEMORY_POLL: Duration = Duration::from_millis(500);

pub struct StepLoader;

impl MeshLoader for StepLoader {
    fn extensions(&self) -> &'static [&'static str] {
        &["step", "stp"]
    }
    fn mimes(&self) -> &'static [&'static str] {
        &["model/step", "application/step", "application/x-step"]
    }
    fn sniff(&self, head: &[u8]) -> bool {
        head.starts_with(b"ISO-10303-21")
    }
    fn always_async(&self) -> bool {
        true
    }
    fn z_up(&self) -> bool {
        true
    }
    fn load_cancellable(&self, path: &Path, cancel: &CancelToken) -> Result<Loaded, String> {
        load_step(
            path,
            Purpose::View,
            STEP_DEADLINE,
            MAX_TRIANGLES,
            STEP_MEMORY_CAP,
            cancel,
        )
    }
    /// Coarse tessellation only: the first pass of a view, without the fine
    /// pass that follows it.
    fn load_for_thumbnail(&self, path: &Path, cancel: &CancelToken) -> Result<Loaded, String> {
        load_step(
            path,
            Purpose::Thumbnail,
            STEP_DEADLINE,
            MAX_TRIANGLES,
            STEP_MEMORY_CAP,
            cancel,
        )
    }
}

/// Resident bytes of every direct child of `parent` (the tessellation
/// helper), read from /proc.
fn children_rss_bytes(parent: u32) -> u64 {
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return 0;
    };
    dir.flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .bytes()
                .all(|b| b.is_ascii_digit())
        })
        .filter_map(|entry| std::fs::read_to_string(entry.path().join("status")).ok())
        .filter_map(|status| parent_and_rss(&status))
        .filter(|&(ppid, _)| ppid == parent)
        .map(|(_, rss)| rss)
        .sum()
}

/// Parent pid and resident bytes from a /proc/<pid>/status text. The kernel
/// reports VmRSS in kB whatever its page size; a process with no memory
/// (a zombie, a kernel thread) has no VmRSS line and counts as 0.
fn parent_and_rss(status: &str) -> Option<(u32, u64)> {
    let field = |name: &str| {
        status
            .lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))
            .map(str::trim)
    };
    let ppid = field("PPid")?.parse().ok()?;
    let rss_kb = field("VmRSS")
        .and_then(|v| v.strip_suffix("kB"))
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(0);
    Some((ppid, rss_kb * 1024))
}

/// Tessellates for `purpose`. A view that gives more than `max_tris`
/// triangles at fine detail is tessellated again at standard detail in the
/// time left; a thumbnail is one coarse pass.
fn load_step(
    path: &Path,
    purpose: Purpose,
    deadline: Duration,
    max_tris: usize,
    memory_cap: u64,
    cancel: &CancelToken,
) -> Result<Loaded, String> {
    let start = Instant::now();
    let limits = Limits {
        start,
        deadline,
        max_tris,
        memory_cap,
    };
    let mut pass = tessellate(path, purpose, &limits, cancel);
    if purpose == Purpose::View && pass.stop.capped && !cancel.is_cancelled() && start.elapsed() < deadline {
        // Let the fine triangles go before the standard ones arrive.
        drop(std::mem::take(&mut pass.tris));
        pass = tessellate(path, Purpose::ViewStandard, &limits, cancel);
    }
    let Pass {
        result,
        tris,
        stop,
        completed,
        listed,
    } = pass;
    let cut = outcome(result, stop, !tris.is_empty())?;
    if tris.is_empty() {
        return Err("no solids in the STEP file".to_string());
    }
    let note = cut.map(|why| {
        let total = listed.max(completed);
        format!("partial: {completed} of {total} solids complete ({why})")
    });
    Ok(Loaded {
        mesh: Mesh { tris },
        note,
    })
}

/// What a whole load may spend, from `start`.
struct Limits {
    start: Instant,
    deadline: Duration,
    max_tris: usize,
    memory_cap: u64,
}

/// One run of the helper over the file.
struct Pass {
    result: Result<usize, StepError>,
    tris: Vec<[[f32; 3]; 3]>,
    stop: Stop,
    /// Solids that arrived whole.
    completed: usize,
    /// Solids the helper listed in the file.
    listed: usize,
}

fn tessellate(path: &Path, purpose: Purpose, limits: &Limits, cancel: &CancelToken) -> Pass {
    let mut tris: Vec<[[f32; 3]; 3]> = Vec::new();
    let capped = std::cell::Cell::new(false);
    let over_memory = std::cell::Cell::new(false);
    let last_sample = std::cell::Cell::new(Instant::now());
    let me = std::process::id();
    let completed = std::cell::Cell::new(0usize);
    let listed = std::cell::Cell::new(0usize);
    let result = tridi_step::load(
        path,
        [0.5; 3],
        purpose,
        &|| {
            if last_sample.get().elapsed() >= MEMORY_POLL {
                last_sample.set(Instant::now());
                if children_rss_bytes(me) > limits.memory_cap {
                    over_memory.set(true);
                }
            }
            cancel.is_cancelled()
                || limits.start.elapsed() > limits.deadline
                || capped.get()
                || over_memory.get()
        },
        |solid| {
            listed.set(solid.total);
            for t in solid.positions.chunks_exact(3) {
                if tris.len() >= limits.max_tris {
                    capped.set(true);
                    return;
                }
                tris.push([t[0], t[1], t[2]]);
            }
            completed.set(completed.get() + 1);
        },
    );
    Pass {
        result,
        tris,
        stop: Stop {
            cancelled: cancel.is_cancelled(),
            over_memory: over_memory.get(),
            capped: capped.get(),
        },
        completed: completed.get(),
        listed: listed.get(),
    }
}

/// What the progress callback had seen when the helper stopped.
#[derive(Clone, Copy, Debug, Default)]
struct Stop {
    /// The user no longer wants the file.
    cancelled: bool,
    over_memory: bool,
    /// The triangle cap was reached.
    capped: bool,
}

/// The helper's result as what the user sees: `Ok(None)` for a whole model,
/// `Ok(Some(reason))` for a partial one, `Err` for the info card.
fn outcome(
    result: Result<usize, StepError>,
    stop: Stop,
    have_tris: bool,
) -> Result<Option<String>, String> {
    match result {
        Ok(0) => Ok(None),
        Ok(failed) => Ok(Some(format!("{failed} failed to tessellate"))),
        // Nobody is waiting for the model, whatever arrived.
        Err(StepError::Cancelled) if stop.cancelled => Err("cancelled".to_string()),
        // Stopped by our own deadline or cap, or the helper went quiet:
        // show the solids that arrived.
        Err(StepError::Cancelled | StepError::Timeout { .. }) if have_tris && !stop.over_memory => {
            Ok(Some(
                if stop.capped {
                    "triangle limit"
                } else {
                    "time limit"
                }
                .to_string(),
            ))
        }
        Err(_) if stop.over_memory => Err("needs too much memory to tessellate".to_string()),
        Err(StepError::Cancelled | StepError::Timeout { .. }) => {
            Err("took too long to tessellate".to_string())
        }
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    /// Tests that run the helper take turns, so counting this process's
    /// child processes means counting only the test's own.
    fn helper_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/mesh")
            .join(name)
    }

    /// The STEP loader's own output, in the file's axes.
    fn raw(path: &Path) -> Result<Loaded, String> {
        StepLoader.load_cancellable(path, &CancelToken::default())
    }

    fn near(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-3)
    }

    #[test]
    fn a_cancelled_load_is_an_error_even_with_solids_in_hand() {
        let cancelled = Stop {
            cancelled: true,
            ..Stop::default()
        };
        for have_tris in [false, true] {
            assert_eq!(
                outcome(Err(StepError::Cancelled), cancelled, have_tris),
                Err("cancelled".to_string()),
                "have_tris {have_tris}"
            );
        }
        // Not cancelled: the solids that arrived are shown, with the reason.
        assert_eq!(
            outcome(Err(StepError::Timeout { secs: 90 }), Stop::default(), true),
            Ok(Some("time limit".to_string()))
        );
        let capped = Stop {
            capped: true,
            ..Stop::default()
        };
        assert_eq!(
            outcome(Err(StepError::Cancelled), capped, true),
            Ok(Some("triangle limit".to_string()))
        );
    }

    #[test]
    fn box_is_twelve_triangles_with_its_exact_extent() {
        let _serial = helper_lock();
        let mesh = raw(&fixture("box.step")).unwrap().mesh;
        assert_eq!(mesh.tris.len(), 12); // planar: 2 triangles per face
        let (min, max) = mesh.bounds();
        assert!(near(min, [0.0, 0.0, 0.0]), "min {min:?}");
        assert!(near(max, [10.0, 20.0, 30.0]), "max {max:?}");
    }

    #[test]
    fn a_full_load_carries_no_partial_note() {
        let _serial = helper_lock();
        let l = raw(&fixture("box.step")).unwrap();
        assert_eq!(l.mesh.tris.len(), 12);
        assert_eq!(l.note, None);
    }

    /// Distinct points on rod.step's top rim (radius 1 at z = 40): the
    /// number of sides its tessellation gives it.
    fn rim_points(mesh: &Mesh) -> usize {
        mesh.tris
            .iter()
            .flatten()
            .filter(|v| (v[2] - 40.0).abs() < 1e-3 && (v[0].hypot(v[1]) - 1.0).abs() < 1e-3)
            .map(|v| v.map(f32::to_bits))
            .collect::<std::collections::HashSet<_>>()
            .len()
    }

    #[test]
    fn round_faces_tessellate_with_twice_the_standard_sides() {
        let _serial = helper_lock();
        let l = raw(&fixture("rod.step")).unwrap();
        assert_eq!(l.note, None);
        // OpenCASCADE gives a circle 63 sides at angular deflection 0.2,
        // 32 at the standard 0.4.
        let sides = rim_points(&l.mesh);
        assert!(sides >= 60, "{sides} sides");
    }

    #[test]
    fn a_fine_pass_over_the_triangle_cap_falls_back_to_standard_detail() {
        let _serial = helper_lock();
        let rod = fixture("rod.step");
        let fine = raw(&rod).unwrap().mesh.tris.len();
        let cancel = CancelToken::default();
        let l = load_step(&rod, Purpose::View, STEP_DEADLINE, fine - 1, STEP_MEMORY_CAP, &cancel).unwrap();
        assert_eq!(l.note, None, "the whole rod, not a partial one");
        assert!(l.mesh.tris.len() < fine);
        let sides = rim_points(&l.mesh);
        assert!((28..40).contains(&sides), "{sides} sides");
    }

    #[test]
    fn a_thumbnail_is_one_coarse_pass() {
        let _serial = helper_lock();
        let rod = fixture("rod.step");
        let l = StepLoader.load_for_thumbnail(&rod, &CancelToken::default()).unwrap();
        let sides = rim_points(&l.mesh);
        // Coarse angular deflection (0.8 rad) gives a circle well under the
        // standard pass's 32 sides.
        assert!(sides < 28, "{sides} sides");
    }

    #[test]
    fn assembly_placements_are_applied() {
        let _serial = helper_lock();
        // The same box placed at the origin and at +100 x.
        let mesh = raw(&fixture("box_assembly.step")).unwrap().mesh;
        assert_eq!(mesh.tris.len(), 24);
        let (min, max) = mesh.bounds();
        assert!(near(min, [0.0, 0.0, 0.0]), "min {min:?}");
        assert!(near(max, [110.0, 20.0, 30.0]), "max {max:?}");
    }

    #[test]
    fn z_axis_points_up_on_screen() {
        let _serial = helper_lock();
        use crate::viewers::mesh::{State, ink_size, loader};
        // The 10 x 20 x 30 box made a 10 x 10 x 60 post: tall along Z, the
        // CAD up axis, and narrow from every side.
        let post = fs::read_to_string(fixture("box.step"))
            .unwrap()
            .replace("20.0", "10.0")
            .replace("30.0", "60.0");
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("post.step");
        fs::write(&p, post).unwrap();
        let (min, max) = raw(&p).unwrap().mesh.bounds();
        assert!(
            near(min, [0.0; 3]) && near(max, [10.0, 10.0, 60.0]),
            "{min:?} {max:?}"
        );
        let state = State::new(loader::load(&p).unwrap());
        let (w, h) = ink_size(&state, (400.0, 400.0)).expect("post drawn");
        assert!(
            h > 2 * w,
            "post drawn {w}x{h}: the Z axis must point up on screen"
        );
    }

    #[test]
    fn routes_through_the_shared_entry_point() {
        let _serial = helper_lock();
        use crate::viewers::mesh::loader;
        assert_eq!(loader::load(&fixture("box.step")).unwrap().tris.len(), 12);
        // An extensionless copy is found by content sniff.
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("noext");
        fs::copy(fixture("box.step"), &p).unwrap();
        assert_eq!(loader::load(&p).unwrap().tris.len(), 12);
    }

    /// Hostile-input regressions: each must return (Err, or a harmless
    /// mesh) promptly, never panic or hang.
    mod hostile {
        use super::*;
        use crate::viewers::mesh::loader;
        use std::time::Instant;

        fn write(name: &str, bytes: &[u8]) -> (tempfile::TempDir, PathBuf) {
            let dir = tempfile::tempdir().unwrap();
            let p = dir.path().join(name);
            fs::write(&p, bytes).unwrap();
            (dir, p)
        }

        #[test]
        fn truncated_files_err_quickly() {
            let _serial = helper_lock();
            let full = fs::read(fixture("box.step")).unwrap();
            let start = Instant::now();
            for cut in [0, 10, 200, full.len() / 3, full.len() / 2, full.len() - 20] {
                let (_d, p) = write("t.step", &full[..cut]);
                assert!(loader::load(&p).is_err(), "cut at {cut} loaded");
            }
            assert!(start.elapsed() < Duration::from_secs(30));
        }

        #[test]
        fn garbage_and_empty_files_err() {
            let _serial = helper_lock();
            for (name, bytes) in [
                ("a.step", &b""[..]),
                ("b.step", b"not a step file at all"),
                ("c.stp", &[0xff, 0xfe, 0x00, 0x01, 0x80, 0x90][..]),
                (
                    "d.step",
                    b"ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\nENDSEC;\nEND-ISO-10303-21;\n",
                ),
            ] {
                let (_d, p) = write(name, bytes);
                assert!(loader::load(&p).is_err(), "{name} loaded");
            }
        }

        #[test]
        fn missing_file_errs() {
            let _serial = helper_lock();
            assert!(loader::load(Path::new("/nonexistent/dir/a.step")).is_err());
        }

        #[test]
        fn absurd_coordinates_do_not_panic_or_hang() {
            let _serial = helper_lock();
            let text = fs::read_to_string(fixture("box.step")).unwrap();
            for coord in ["1.E400", "-1.E400", "1.E30", "9.9E307"] {
                let hostile = text.replacen("(10.0,0.0,0.0)", &format!("({coord},0.0,0.0)"), 1);
                assert_ne!(hostile, text, "fixture point format changed");
                let (_d, p) = write("h.step", hostile.as_bytes());
                let start = Instant::now();
                let loaded = loader::load(&p);
                assert!(start.elapsed() < Duration::from_secs(30), "{coord} hung");
                // Refused, or a model that is actually drawn: never a blank view.
                if let Ok(mesh) = loaded {
                    let state = crate::viewers::mesh::State::new(mesh);
                    let ink = crate::viewers::mesh::ink_size(&state, (200.0, 200.0));
                    assert!(
                        ink.is_some_and(|(w, h)| w.max(h) > 50),
                        "{coord}: drawn {ink:?}"
                    );
                }
            }
        }

        #[test]
        fn triangle_cap_returns_what_arrived() {
            let _serial = helper_lock();
            let l = load_step(
                &fixture("box.step"),
                Purpose::View,
                STEP_DEADLINE,
                5,
                STEP_MEMORY_CAP,
                &CancelToken::default(),
            )
            .unwrap();
            assert_eq!(l.mesh.tris.len(), 5);
            // The box is one solid and it was cut short, so it is not complete.
            assert_eq!(
                l.note.as_deref(),
                Some("partial: 0 of 1 solids complete (triangle limit)")
            );
        }

        #[test]
        fn status_gives_parent_and_resident_bytes() {
            let status = "Name:\tocc (helper) x\nState:\tS (sleeping)\nPid:\t42\nPPid:\t7\n\
                          VmPeak:\t  900 kB\nVmRSS:\t    1536 kB\nThreads:\t1\n";
            assert_eq!(parent_and_rss(status), Some((7, 1536 * 1024)));
            let zombie = "Name:\tgone\nState:\tZ (zombie)\nPPid:\t7\nThreads:\t1\n";
            assert_eq!(parent_and_rss(zombie), Some((7, 0)));
            assert_eq!(parent_and_rss("Name:\tno parent line\n"), None);
        }

        #[test]
        fn children_rss_counts_only_direct_children() {
            let _serial = helper_lock();
            let mut child = std::process::Command::new("sleep")
                .arg("5")
                .spawn()
                .unwrap();
            let seen = children_rss_bytes(std::process::id());
            let stranger = children_rss_bytes(1_999_999_999);
            child.kill().unwrap();
            child.wait().unwrap();
            assert!(seen >= 4096, "child rss {seen}");
            assert_eq!(stranger, 0);
        }

        #[test]
        fn cancelled_load_errs_and_leaves_no_helper_behind() {
            let _serial = helper_lock();
            let token = CancelToken::default();
            token.cancel();
            let start = Instant::now();
            let r = StepLoader.load_cancellable(&fixture("box.step"), &token);
            assert_eq!(r.unwrap_err(), "cancelled");
            assert!(start.elapsed() < Duration::from_secs(5));
            assert_eq!(
                children_rss_bytes(std::process::id()),
                0,
                "helper outlived the load"
            );
        }

        #[test]
        fn cancelling_mid_load_never_leaves_a_helper_running() {
            let _serial = helper_lock();
            for delay_ms in [0u64, 3, 10, 25] {
                let guard = crate::viewers::load::LoadGuard::default();
                let token = guard.token();
                let canceller = std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(delay_ms));
                    drop(guard); // navigating away drops the loading state
                });
                // Either the load beat the cancel or it was cancelled; both end cleanly.
                let _ = StepLoader.load_cancellable(&fixture("box.step"), &token);
                canceller.join().unwrap();
                assert_eq!(
                    children_rss_bytes(std::process::id()),
                    0,
                    "helper outlived a load cancelled after {delay_ms} ms"
                );
            }
        }

        #[test]
        fn expired_deadline_errs_instead_of_hanging() {
            let _serial = helper_lock();
            let start = Instant::now();
            let r = load_step(
                &fixture("box.step"),
                Purpose::View,
                Duration::ZERO,
                MAX_TRIANGLES,
                STEP_MEMORY_CAP,
                &CancelToken::default(),
            );
            assert!(r.is_err());
            assert!(start.elapsed() < Duration::from_secs(10));
        }
    }
}
