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

/// `--quick-preview`: close an open quick preview window, or find the file to
/// preview (None: nothing to show, exit quietly).
pub fn run() -> Option<PathBuf> {
    trace("start");
    match close_open_window() {
        Ok(true) => {
            trace("closed the open quick preview window");
            return None;
        }
        Ok(false) => {}
        // Without a session bus there is no toggle, but preview still works.
        Err(e) => trace(&format!("toggle check failed: {e}")),
    }
    let mut desktop = match wayland::WaylandDesktop::connect(true) {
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
    use std::sync::OnceLock;
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    let start = *START.get_or_init(std::time::Instant::now);
    if std::env::var_os("COSMIC_EXT_PREVIEWER_TRACE").is_some() {
        let now = jiff::Zoned::now().strftime("%H:%M:%S%.3f");
        eprintln!(
            "[{now} +{:.1}ms] quick_preview: {msg}",
            start.elapsed().as_secs_f64() * 1000.0
        );
    }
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
}
