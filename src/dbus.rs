// SPDX-License-Identifier: GPL-3.0-only

//! D-Bus service side of the previewer delegation protocol.
//!
//! In `--dbus-service` mode the binary owns `io.github.prestonbrown.CosmicPreviewer`
//! on the session bus and serves `io.github.prestonbrown.CosmicPreviewer1` at
//! `/io/github/prestonbrown/CosmicPreviewer`. `ShowFile`/`Close` method calls are
//! converted into [`Cmd`]s and stepped through the pure [`step`] state
//! machine; resulting `Closed`/`NextRequested`/`PrevRequested` signals are
//! emitted by `app::update` via the [`SignalEmitter`] delivered on connect.

use crate::app::Message;
use std::any::TypeId;
use tokio::sync::mpsc;
use zbus::object_server::SignalEmitter;
use zbus::{connection, interface};

pub const BUS_NAME: &str = "io.github.prestonbrown.CosmicPreviewer";
pub const INTERFACE_NAME: &str = "io.github.prestonbrown.CosmicPreviewer1";
pub const OBJECT_PATH: &str = "/io/github/prestonbrown/CosmicPreviewer";

/// Commands entering the session state machine: method calls from the bus
/// plus window events routed from `app::update`.
#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    ShowFile { uri: String, parent_handle: String },
    Close,
    WindowClosed,
    NavNext,
    NavPrev,
}

/// Outcomes of stepping a [`Cmd`] through the session state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Out {
    /// uri to show (fresh open or content replace)
    OpenOrReplace(String),
    /// close the preview window
    CloseWindow,
    /// emit `Closed` signal (after the window actually closed)
    EmitClosed,
    /// emit `NextRequested`
    EmitNext,
    /// emit `PrevRequested`
    EmitPrev,
    Noop,
}

/// Pure session logic. `showing` is the uri currently shown.
///
/// Toggle semantics compare uris as exact strings; callers must send
/// byte-identical uris for toggle-close to work (the files side stores what
/// it sent).
pub fn step(showing: &mut Option<String>, cmd: Cmd) -> Out {
    match cmd {
        Cmd::ShowFile { uri, .. } => {
            if showing.as_deref() == Some(uri.as_str()) {
                *showing = None;
                Out::CloseWindow
            } else {
                *showing = Some(uri.clone());
                Out::OpenOrReplace(uri)
            }
        }
        Cmd::Close => {
            if showing.take().is_some() {
                Out::CloseWindow
            } else {
                Out::Noop
            }
        }
        Cmd::WindowClosed => Out::EmitClosed,
        Cmd::NavNext => {
            if showing.is_some() {
                Out::EmitNext
            } else {
                Out::Noop
            }
        }
        Cmd::NavPrev => {
            if showing.is_some() {
                Out::EmitPrev
            } else {
                Out::Noop
            }
        }
    }
}

/// Parse a `file://` URI into a path (percent-decoding the payload).
/// Non-file schemes return None.
pub fn uri_to_path(uri: &str) -> Option<std::path::PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    // file://localhost/path and file:///path are equivalent (RFC 8089);
    // any other authority is remote and unsupported.
    let payload = rest.strip_prefix("localhost").unwrap_or(rest);
    if !payload.starts_with('/') {
        return None;
    }
    use std::os::unix::ffi::OsStringExt;
    Some(std::path::PathBuf::from(std::ffi::OsString::from_vec(
        percent_decode(payload),
    )))
}

/// Percent-decoded bytes; a path need not be UTF-8.
fn percent_decode(s: &str) -> Vec<u8> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |b: u8| (b as char).to_digit(16);
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

pub struct PreviewerInterface {
    tx: mpsc::Sender<Message>,
}

#[interface(name = "io.github.prestonbrown.CosmicPreviewer1")]
impl PreviewerInterface {
    /// Open, replace, or toggle-close. `uri` is the file:// URI of the
    /// selection; `parent_handle` is reserved for window parenting.
    async fn show_file(&self, uri: String, parent_handle: String) {
        let _ = self
            .tx
            .send(Message::DbusCmd(Cmd::ShowFile { uri, parent_handle }))
            .await;
    }

    /// Close the preview if one is showing (no-op otherwise).
    async fn close(&self) {
        let _ = self.tx.send(Message::DbusCmd(Cmd::Close)).await;
    }

    #[zbus(signal)]
    pub async fn closed(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn next_requested(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn prev_requested(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

/// Own `BUS_NAME` and serve the interface; returns the connection's emitter
/// for signal emission from `app::update`.
async fn connect(tx: mpsc::Sender<Message>) -> zbus::Result<SignalEmitter<'static>> {
    // Object server first, then name request: the builder's combined
    // serve_at+name path is less reliable (see libcosmic dbus_activation).
    let conn = connection::Builder::session()?.build().await?;
    if conn
        .object_server()
        .at(OBJECT_PATH, PreviewerInterface { tx })
        .await
        != Ok(true)
    {
        return Err(zbus::Error::NameTaken);
    }
    conn.request_name(BUS_NAME).await?;
    // OBJECT_PATH is &'static str, so the emitter borrows nothing.
    SignalEmitter::new(&conn, OBJECT_PATH)
}

/// Subscription that serves the D-Bus interface for the app's lifetime and
/// forwards method calls as `Message::DbusCmd`s (libcosmic dbus_activation
/// pattern: iced stream channel inside `Subscription::run_with`).
pub fn subscription() -> cosmic::iced::Subscription<Message> {
    use cosmic::iced::futures::SinkExt;
    cosmic::iced::Subscription::run_with(TypeId::of::<PreviewerInterface>(), |_| {
        cosmic::iced::stream::channel(
            32,
            |mut output: cosmic::iced::futures::channel::mpsc::Sender<Message>| async move {
                let (tx, mut rx) = mpsc::channel::<Message>(32);
                match connect(tx).await {
                    Ok(emitter) => {
                        if output.send(Message::DbusConnected(emitter)).await.is_ok() {
                            while let Some(msg) = rx.recv().await {
                                if output.send(msg).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    Err(e) => {
                        eprintln!("cosmic-previewer: dbus service failed to start: {e}");
                        std::process::exit(1);
                    }
                }
                // The subscription must never end before the app does.
                loop {
                    cosmic::iced::futures::pending!();
                }
            },
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn show_file_opens_when_idle() {
        let mut s = None;
        assert!(matches!(
            step(
                &mut s,
                Cmd::ShowFile {
                    uri: "file:///a.stl".into(),
                    parent_handle: String::new()
                }
            ),
            Out::OpenOrReplace(u) if u == "file:///a.stl"
        ));
        assert_eq!(s.as_deref(), Some("file:///a.stl"));
    }

    #[test]
    fn show_file_replaces_different_uri() {
        let mut s = Some("file:///a.stl".to_string());
        assert!(matches!(
            step(
                &mut s,
                Cmd::ShowFile {
                    uri: "file:///b.png".into(),
                    parent_handle: String::new()
                }
            ),
            Out::OpenOrReplace(u) if u == "file:///b.png"
        ));
        assert_eq!(s.as_deref(), Some("file:///b.png"));
    }

    #[test]
    fn show_file_same_uri_toggles_close() {
        let mut s = Some("file:///a.stl".to_string());
        assert_eq!(
            step(
                &mut s,
                Cmd::ShowFile {
                    uri: "file:///a.stl".into(),
                    parent_handle: String::new()
                }
            ),
            Out::CloseWindow
        );
        assert_eq!(s.as_deref(), None);
    }

    #[test]
    fn close_with_showing_closes_window() {
        let mut s = Some("file:///a.stl".to_string());
        assert_eq!(step(&mut s, Cmd::Close), Out::CloseWindow);
        assert_eq!(s.as_deref(), None);
    }

    #[test]
    fn close_without_showing_is_noop() {
        let mut s = None;
        assert_eq!(step(&mut s, Cmd::Close), Out::Noop);
        assert_eq!(s.as_deref(), None);
    }

    #[test]
    fn window_closed_always_emits() {
        let mut s = None;
        assert_eq!(step(&mut s, Cmd::WindowClosed), Out::EmitClosed);
        let mut s = Some("file:///a.stl".to_string());
        assert_eq!(step(&mut s, Cmd::WindowClosed), Out::EmitClosed);
    }

    #[test]
    fn nav_next_requires_showing() {
        let mut s = None;
        assert_eq!(step(&mut s, Cmd::NavNext), Out::Noop);
        let mut s = Some("file:///a.stl".to_string());
        assert_eq!(step(&mut s, Cmd::NavNext), Out::EmitNext);
    }

    #[test]
    fn nav_prev_requires_showing() {
        let mut s = None;
        assert_eq!(step(&mut s, Cmd::NavPrev), Out::Noop);
        let mut s = Some("file:///a.stl".to_string());
        assert_eq!(step(&mut s, Cmd::NavPrev), Out::EmitPrev);
    }

    /// v1 toggle compares uris as exact strings: the files side must send
    /// byte-identical uris (it stores what it sent) or the same file will
    /// open again instead of toggling closed.
    #[test]
    fn toggle_compare_is_exact_string() {
        let mut s = Some("file:///a.stl".to_string());
        assert!(matches!(
            step(
                &mut s,
                Cmd::ShowFile {
                    uri: "file:///a.stl?x=1".into(),
                    parent_handle: String::new()
                }
            ),
            Out::OpenOrReplace(u) if u == "file:///a.stl?x=1"
        ));
    }
}
