// SPDX-License-Identifier: GPL-3.0-only

//! Standalone mode on an X11 display: the preview window must map and the
//! process must stay up.
//!
//! Runs on a private Xvfb display with the caller's Wayland session
//! scrubbed, so nothing appears on a real desktop. Needs `Xvfb` and
//! `xwininfo` (x11-utils); without them the test fails, it never skips.

mod common;

use common::Xvfb;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct App(Child);

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Names of every window on `display`, as `xwininfo -root -tree` lists them.
fn window_tree(display: &str) -> String {
    let out = Command::new("xwininfo")
        .args(["-display", display, "-root", "-tree"])
        .output()
        .unwrap_or_else(|e| panic!("xwininfo (x11-utils) is required for this test: {e}"));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn standalone_window_maps_on_x11() {
    let xvfb = Xvfb::start().unwrap_or_else(|e| panic!("Xvfb is required for this test: {e}"));

    let dir = tempfile::tempdir().unwrap();
    let name = format!("standalone-x11-{}.txt", std::process::id());
    let file = dir.path().join(&name);
    std::fs::write(&file, "hello from the standalone X11 test\n").unwrap();

    let stderr = dir.path().join("stderr.log");
    let mut app = App(Command::new(env!("CARGO_BIN_EXE_cosmic-ext-previewer"))
        .arg(&file)
        .env("DISPLAY", &xvfb.display)
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .env_remove("X_PRIVILEGED_WAYLAND_SOCKET")
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&stderr).unwrap())
        .spawn()
        .expect("spawn cosmic-ext-previewer"));

    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Ok(Some(status)) = app.0.try_wait() {
            panic!(
                "previewer exited ({status}) before its window mapped:\n{}",
                std::fs::read_to_string(&stderr).unwrap_or_default()
            );
        }
        if window_tree(&xvfb.display).contains(&format!("\"{name}\"")) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "no window titled {name:?} within 15 s:\n{}",
            std::fs::read_to_string(&stderr).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(100));
    }

    // Mapped and still running a moment later (no deferred surface panic).
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        app.0.try_wait().unwrap().is_none(),
        "previewer died after mapping:\n{}",
        std::fs::read_to_string(&stderr).unwrap_or_default()
    );
}
