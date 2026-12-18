// SPDX-License-Identifier: GPL-3.0-only

//! `--quick-preview`: preview the file selected in COSMIC Files (bound to
//! Alt+Space by `--install-shortcut`).
//!
//! COSMIC Files has no API for its selection, so quick preview borrows the
//! clipboard: save it, send Ctrl+C to Files, read the copied file, put the
//! saved clipboard back. See docs/DEVELOPING.md for the protocols used.

pub mod clipboard;
pub mod shortcut;
pub mod toggle;
pub mod uri;
pub mod wayland;

use clipboard::{Offer, RestorePlan};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// app_id of the COSMIC Files main window.
pub const FILES_APP_ID: &str = "com.system76.CosmicFiles";

/// The desktop operations quick preview needs, so the decision logic runs
/// against a fake in tests.
pub trait Desktop {
    /// app_id of the toplevel with keyboard focus.
    fn focused_app_id(&mut self) -> Option<String>;
    /// Every type of the current clipboard (`None`: no clipboard).
    fn save_clipboard(&mut self) -> Option<Vec<Offer>>;
    /// Press Ctrl+C in the focused window.
    fn send_copy(&mut self) -> Result<(), String>;
    /// Wait for the clipboard to change and read it as the first type of
    /// [`uri::PREFERRED_MIMES`] it offers: (type, bytes).
    fn wait_copied(&mut self) -> Option<(String, Vec<u8>)>;
    fn restore_clipboard(&mut self, plan: RestorePlan);
}

/// The file selected in COSMIC Files, or None when Files is not focused,
/// nothing usable was copied, or the copied path does not exist.
pub fn pick_file(desktop: &mut impl Desktop) -> Option<PathBuf> {
    if desktop.focused_app_id().as_deref() != Some(FILES_APP_ID) {
        return None;
    }
    let saved = desktop.save_clipboard();
    if let Err(e) = desktop.send_copy() {
        trace(&format!("cannot send Ctrl+C: {e}"));
        return None;
    }
    // No new clipboard means Files never copied: the saved one is intact.
    let (mime, data) = desktop.wait_copied()?;
    desktop.restore_clipboard(clipboard::restore_plan(saved));
    uri::first_path(&mime, &data).filter(|p| p.exists())
}

/// The Sextant launcher program.
const SEXTANT: &str = "cosmic-ext-sextant";
/// How long Sextant gets to answer `preview` before the shortcut carries on.
const SEXTANT_TIMEOUT: Duration = Duration::from_millis(300);

/// Run `program args` and report whether it exits 0 within `timeout`. A
/// program that is missing, fails or is still running at the deadline (it is
/// killed) is false.
fn succeeds_within(program: &str, args: &[&str], timeout: Duration) -> bool {
    let Ok(mut child) = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// True when Sextant is showing, had a file selected and previewed it.
fn sextant_handled() -> bool {
    succeeds_within(SEXTANT, &["preview"], SEXTANT_TIMEOUT)
}

/// `--quick-preview`: hand over to Sextant, close an open quick preview
/// window, or find the file to preview (None: nothing to show, exit quietly).
pub fn run() -> Option<PathBuf> {
    trace("start");
    run_with(sextant_handled, close_open_window, || {
        wayland::WaylandDesktop::connect(true)
    })
}

/// The steps of [`run`] in order, each supplied by the caller.
///
/// Sextant goes first. Its layer-shell surface is not a toplevel, so Files can
/// still look focused while the user types in Sextant, and Ctrl+C would land
/// in its search field. When Sextant is hidden `preview` fails and the toggle
/// still closes an open preview window on the second press.
fn run_with<D: Desktop>(
    sextant_handled: impl FnOnce() -> bool,
    close_open: impl FnOnce() -> zbus::Result<bool>,
    connect: impl FnOnce() -> Result<D, String>,
) -> Option<PathBuf> {
    if sextant_handled() {
        trace("Sextant previewed its selection");
        return None;
    }
    match close_open() {
        Ok(true) => {
            trace("closed the open quick preview window");
            return None;
        }
        Ok(false) => {}
        // Without a session bus there is no toggle, but preview still works.
        Err(e) => trace(&format!("toggle check failed: {e}")),
    }
    let mut desktop = match connect() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("cosmic-ext-previewer: {e}");
            return None;
        }
    };
    let path = pick_file(&mut desktop);
    trace(&format!("preview {path:?}"));
    path
}

fn close_open_window() -> zbus::Result<bool> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| zbus::Error::Failure(e.to_string()))?;
    rt.block_on(async {
        let conn = zbus::Connection::session().await?;
        toggle::close_existing(&conn).await
    })
}

/// `--hold-clipboard`: read the saved clipboard from stdin and serve it.
pub fn hold_clipboard() -> Result<(), String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::io::stdin()
        .read_to_end(&mut bytes)
        .map_err(|e| format!("stdin: {e}"))?;
    let types = clipboard::decode(&bytes).ok_or("malformed clipboard data on stdin")?;
    wayland::hold_clipboard(types)
}

/// `COSMIC_EXT_PREVIEWER_TRACE=1`: timestamped quick preview steps on stderr.
pub fn trace(msg: &str) {
    crate::trace("quick_preview", msg);
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipboard::ClearReason;

    #[derive(Default)]
    struct Fake {
        focused: Option<String>,
        saved: Option<Vec<Offer>>,
        copy_fails: bool,
        copied: Option<(String, Vec<u8>)>,
        calls: Vec<String>,
        restored: Option<RestorePlan>,
    }

    impl Desktop for Fake {
        fn focused_app_id(&mut self) -> Option<String> {
            self.calls.push("focus".into());
            self.focused.clone()
        }
        fn save_clipboard(&mut self) -> Option<Vec<Offer>> {
            self.calls.push("save".into());
            self.saved.clone()
        }
        fn send_copy(&mut self) -> Result<(), String> {
            self.calls.push("copy".into());
            if self.copy_fails {
                Err("no virtual keyboard".into())
            } else {
                Ok(())
            }
        }
        fn wait_copied(&mut self) -> Option<(String, Vec<u8>)> {
            self.calls.push("wait".into());
            self.copied.clone()
        }
        fn restore_clipboard(&mut self, plan: RestorePlan) {
            self.calls.push("restore".into());
            self.restored = Some(plan);
        }
    }

    fn files_with(copied: &[u8]) -> Fake {
        Fake {
            focused: Some(FILES_APP_ID.into()),
            saved: Some(vec![("text/plain".into(), Some(b"before".to_vec()))]),
            copied: Some(("text/uri-list".into(), copied.to_vec())),
            ..Fake::default()
        }
    }

    #[test]
    fn other_apps_are_left_alone() {
        for focused in [
            None,
            Some("org.gnome.Nautilus"),
            Some("com.system76.CosmicFilesDialog"),
        ] {
            let mut d = Fake {
                focused: focused.map(String::from),
                ..Fake::default()
            };
            assert_eq!(pick_file(&mut d), None);
            assert_eq!(d.calls, ["focus"], "{focused:?}");
        }
    }

    #[test]
    fn files_selection_is_copied_read_and_clipboard_restored() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a b.stl");
        std::fs::write(&a, b"solid").unwrap();
        let b = dir.path().join("c.png");
        std::fs::write(&b, b"png").unwrap();
        let list = format!(
            "file://{}\r\nfile://{}\r\n",
            a.display().to_string().replace(' ', "%20"),
            b.display()
        );
        let mut d = files_with(list.as_bytes());
        assert_eq!(pick_file(&mut d), Some(a));
        assert_eq!(d.calls, ["focus", "save", "copy", "wait", "restore"]);
        assert_eq!(
            d.restored,
            Some(RestorePlan::Hold(vec![(
                "text/plain".into(),
                b"before".to_vec()
            )]))
        );
    }

    #[test]
    fn empty_clipboard_before_is_cleared_after() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.txt");
        std::fs::write(&a, b"x").unwrap();
        let mut d = files_with(format!("file://{}\r\n", a.display()).as_bytes());
        d.saved = None;
        assert_eq!(pick_file(&mut d), Some(a));
        assert_eq!(d.restored, Some(RestorePlan::Clear(ClearReason::WasEmpty)));
    }

    #[test]
    fn nothing_selected_still_restores_and_opens_nothing() {
        let mut d = files_with(b"");
        assert_eq!(pick_file(&mut d), None);
        assert!(d.calls.contains(&"restore".to_string()));
    }

    #[test]
    fn missing_file_opens_nothing() {
        let mut d = files_with(b"file:///nonexistent/quick_preview/x.stl\r\n");
        assert_eq!(pick_file(&mut d), None);
        assert!(d.calls.contains(&"restore".to_string()));
    }

    #[test]
    fn no_copy_seen_leaves_the_clipboard_alone() {
        let mut d = files_with(b"");
        d.copied = None;
        assert_eq!(pick_file(&mut d), None);
        assert_eq!(d.calls, ["focus", "save", "copy", "wait"]);
    }

    #[test]
    fn failed_key_injection_stops_before_waiting() {
        let mut d = files_with(b"");
        d.copy_fails = true;
        assert_eq!(pick_file(&mut d), None);
        assert_eq!(d.calls, ["focus", "save", "copy"]);
    }

    impl Desktop for &mut Fake {
        fn focused_app_id(&mut self) -> Option<String> {
            (**self).focused_app_id()
        }
        fn save_clipboard(&mut self) -> Option<Vec<Offer>> {
            (**self).save_clipboard()
        }
        fn send_copy(&mut self) -> Result<(), String> {
            (**self).send_copy()
        }
        fn wait_copied(&mut self) -> Option<(String, Vec<u8>)> {
            (**self).wait_copied()
        }
        fn restore_clipboard(&mut self, plan: RestorePlan) {
            (**self).restore_clipboard(plan)
        }
    }

    fn flow(
        sextant: bool,
        toggle: Option<bool>,
        mut d: Fake,
    ) -> (Option<PathBuf>, Vec<String>, Vec<String>) {
        let steps = std::cell::RefCell::new(Vec::<String>::new());
        let out = run_with(
            || {
                steps.borrow_mut().push("sextant".into());
                sextant
            },
            || {
                steps.borrow_mut().push("toggle".into());
                toggle.ok_or(zbus::Error::Failure("no bus".into()))
            },
            || {
                steps.borrow_mut().push("connect".into());
                Ok::<_, String>(&mut d)
            },
        );
        (out, steps.into_inner(), d.calls)
    }

    #[test]
    fn sextant_handling_it_touches_nothing_else() {
        let (out, steps, _) = flow(true, Some(false), files_with(b""));
        assert_eq!(out, None);
        assert_eq!(steps, ["sextant"]);
    }

    #[test]
    fn sextant_not_handling_it_runs_toggle_then_the_usual_calls() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.txt");
        std::fs::write(&a, b"x").unwrap();
        let d = files_with(format!("file://{}\r\n", a.display()).as_bytes());
        let (out, steps, calls) = flow(false, Some(false), d);
        assert_eq!(out, Some(a));
        assert_eq!(steps, ["sextant", "toggle", "connect"]);
        assert_eq!(calls, ["focus", "save", "copy", "wait", "restore"]);
    }

    #[test]
    fn open_preview_is_still_closed_when_sextant_is_hidden() {
        let (out, steps, _) = flow(false, Some(true), files_with(b""));
        assert_eq!(out, None);
        assert_eq!(steps, ["sextant", "toggle"]);
    }

    #[test]
    fn missing_toggle_bus_still_previews() {
        let (_, steps, calls) = flow(false, None, files_with(b""));
        assert_eq!(steps, ["sextant", "toggle", "connect"]);
        assert_eq!(calls, ["focus", "save", "copy", "wait", "restore"]);
    }

    fn script(dir: &std::path::Path, body: &str) -> String {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("fake-sextant");
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.display().to_string()
    }

    #[test]
    fn handoff_command_is_handled_only_on_exit_zero_in_time() {
        let dir = tempfile::tempdir().unwrap();
        let t = Duration::from_millis(300);
        assert!(succeeds_within(&script(dir.path(), "exit 0"), &[], t));
        assert!(!succeeds_within(&script(dir.path(), "exit 1"), &[], t));
        assert!(!succeeds_within("/nonexistent/cosmic-ext-sextant", &[], t));
        let slow = script(dir.path(), "sleep 5");
        let start = Instant::now();
        assert!(!succeeds_within(&slow, &[], Duration::from_millis(100)));
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn handoff_command_gets_its_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let s = script(dir.path(), "[ \"$1\" = preview ]");
        assert!(succeeds_within(
            &s,
            &["preview"],
            Duration::from_millis(300)
        ));
        assert!(!succeeds_within(&s, &["other"], Duration::from_millis(300)));
    }
}
