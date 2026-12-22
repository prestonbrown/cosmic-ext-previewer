// SPDX-License-Identifier: GPL-3.0-only

//! D-Bus service side of the previewer delegation protocol.
//!
//! In `--dbus-service` mode the binary owns `io.github.prestonbrown.cosmic-ext-previewer`
//! on the session bus and serves `io.github.prestonbrown.cosmic_ext_previewer1` at
//! `/io/github/prestonbrown/cosmic_ext_previewer`. `ShowFile`/`Close` method calls are
//! converted into [`Cmd`]s and stepped through the pure [`step`] state
//! machine; resulting `Closed`/`NextRequested`/`PrevRequested` signals are
//! emitted by `app::update` via the [`SignalEmitter`] delivered on connect.

use crate::app::Message;
use std::any::TypeId;
use tokio::sync::mpsc;
use zbus::object_server::SignalEmitter;
use zbus::{connection, interface};

pub const BUS_NAME: &str = crate::APP_ID;
pub const INTERFACE_NAME: &str = concat!(crate::dbus_id!(), "1");
pub const OBJECT_PATH: &str = "/io/github/prestonbrown/cosmic_ext_previewer";

/// The `ShowFileWithOptions` key (a boolean) a caller sets when it answers
/// `NextRequested`/`PrevRequested` itself.
pub const HANDLES_NAVIGATION: &str = "handles-navigation";

/// Commands entering the session state machine: method calls from the bus
/// plus window events routed from `app::update`.
#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    ShowFile {
        uri: String,
        parent_handle: String,
        handles_navigation: bool,
    },
    Close,
    WindowClosed,
    /// Up/Down/PgUp/PgDn: move this many files, negative for back.
    Navigate(isize),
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
    /// show the file this many places along in the folder, then report it
    /// with [`Session::stepped`]
    Step(isize),
    Noop,
}

/// What the preview is showing, as the next `ShowFile` is compared with it.
#[derive(Debug, PartialEq, Eq)]
enum Showing {
    /// The caller's uri, matched byte for byte.
    Asked(String),
    /// A file reached with the arrow keys, matched by path: the caller never
    /// sent a uri for it.
    Stepped(std::path::PathBuf),
}

/// The state of the preview a caller opened.
#[derive(Debug, Default)]
pub struct Session {
    showing: Option<Showing>,
    handles_navigation: bool,
}

impl Session {
    /// The preview moved to `path` by itself.
    pub fn stepped(&mut self, path: &std::path::Path) {
        self.showing = Some(Showing::Stepped(path.to_path_buf()));
    }
}

/// Pure session logic.
///
/// Toggle semantics compare uris as exact strings; callers must send
/// byte-identical uris for toggle-close to work (the files side stores what
/// it sent).
pub fn step(session: &mut Session, cmd: Cmd) -> Out {
    match cmd {
        Cmd::ShowFile {
            uri,
            handles_navigation,
            ..
        } => {
            let same = match &session.showing {
                Some(Showing::Asked(shown)) => *shown == uri,
                Some(Showing::Stepped(path)) => uri_to_path(&uri).as_ref() == Some(path),
                None => false,
            };
            session.handles_navigation = handles_navigation;
            if same {
                session.showing = None;
                Out::CloseWindow
            } else {
                session.showing = Some(Showing::Asked(uri.clone()));
                Out::OpenOrReplace(uri)
            }
        }
        Cmd::Close => {
            if session.showing.take().is_some() {
                Out::CloseWindow
            } else {
                Out::Noop
            }
        }
        Cmd::WindowClosed => Out::EmitClosed,
        Cmd::Navigate(offset) => match &session.showing {
            None => Out::Noop,
            Some(_) if !session.handles_navigation => Out::Step(offset),
            Some(_) if offset < 0 => Out::EmitPrev,
            Some(_) => Out::EmitNext,
        },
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

#[interface(name = "io.github.prestonbrown.cosmic_ext_previewer1")]
impl PreviewerInterface {
    /// Open, replace, or toggle-close. `uri` is the file:// URI of the
    /// selection; `parent_handle` is reserved for window parenting. The
    /// arrow keys step through the file's folder.
    async fn show_file(&self, uri: String, parent_handle: String) {
        self.show(uri, parent_handle, false).await;
    }

    /// `ShowFile` with options. Unknown keys are ignored.
    async fn show_file_with_options(
        &self,
        uri: String,
        parent_handle: String,
        options: std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
    ) {
        let handles_navigation = options
            .get(HANDLES_NAVIGATION)
            .and_then(|v| v.downcast_ref::<bool>().ok())
            .unwrap_or(false);
        self.show(uri, parent_handle, handles_navigation).await;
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

impl PreviewerInterface {
    async fn show(&self, uri: String, parent_handle: String, handles_navigation: bool) {
        let cmd = Cmd::ShowFile {
            uri,
            parent_handle,
            handles_navigation,
        };
        let _ = self.tx.send(Message::DbusCmd(cmd)).await;
    }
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
                        eprintln!("cosmic-ext-previewer: dbus service failed to start: {e}");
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

    fn show(uri: &str) -> Cmd {
        Cmd::ShowFile {
            uri: uri.into(),
            parent_handle: String::new(),
            handles_navigation: false,
        }
    }

    fn show_navigating(uri: &str) -> Cmd {
        Cmd::ShowFile {
            uri: uri.into(),
            parent_handle: String::new(),
            handles_navigation: true,
        }
    }

    fn opened(uri: &str) -> Out {
        Out::OpenOrReplace(uri.into())
    }

    #[test]
    fn show_file_opens_replaces_and_toggles_closed() {
        let mut s = Session::default();
        assert_eq!(step(&mut s, show("file:///a.stl")), opened("file:///a.stl"));
        assert_eq!(step(&mut s, show("file:///b.png")), opened("file:///b.png"));
        assert_eq!(step(&mut s, show("file:///b.png")), Out::CloseWindow);
        assert_eq!(step(&mut s, show("file:///b.png")), opened("file:///b.png"));
    }

    #[test]
    fn close_closes_only_a_preview_that_is_showing() {
        let mut s = Session::default();
        assert_eq!(step(&mut s, Cmd::Close), Out::Noop);
        step(&mut s, show("file:///a.stl"));
        assert_eq!(step(&mut s, Cmd::Close), Out::CloseWindow);
        assert_eq!(step(&mut s, Cmd::Close), Out::Noop);
    }

    #[test]
    fn window_closed_always_emits() {
        let mut s = Session::default();
        assert_eq!(step(&mut s, Cmd::WindowClosed), Out::EmitClosed);
        step(&mut s, show("file:///a.stl"));
        assert_eq!(step(&mut s, Cmd::WindowClosed), Out::EmitClosed);
    }

    #[test]
    fn navigating_needs_a_preview() {
        let mut s = Session::default();
        assert_eq!(step(&mut s, Cmd::Navigate(1)), Out::Noop);
        assert_eq!(step(&mut s, Cmd::Navigate(-1)), Out::Noop);
    }

    #[test]
    fn a_plain_show_file_steps_through_the_folder() {
        let mut s = Session::default();
        step(&mut s, show("file:///a.stl"));
        assert_eq!(step(&mut s, Cmd::Navigate(1)), Out::Step(1));
        assert_eq!(step(&mut s, Cmd::Navigate(-5)), Out::Step(-5));
    }

    #[test]
    fn a_caller_that_handles_navigation_gets_signals() {
        let mut s = Session::default();
        step(&mut s, show_navigating("file:///a.stl"));
        assert_eq!(step(&mut s, Cmd::Navigate(5)), Out::EmitNext);
        assert_eq!(step(&mut s, Cmd::Navigate(-1)), Out::EmitPrev);
        // Each call says for itself.
        step(&mut s, show("file:///b.stl"));
        assert_eq!(step(&mut s, Cmd::Navigate(1)), Out::Step(1));
    }

    #[test]
    fn the_file_stepped_to_is_the_one_that_toggles_closed() {
        let mut s = Session::default();
        step(&mut s, show("file:///dir/a.stl"));
        s.stepped(std::path::Path::new("/dir/b c.stl"));
        assert_eq!(
            step(&mut s, show("file:///dir/a.stl")),
            opened("file:///dir/a.stl")
        );
        s.stepped(std::path::Path::new("/dir/b c.stl"));
        assert_eq!(
            step(&mut s, show("file:///dir/b%20c.stl")),
            Out::CloseWindow
        );
    }

    /// The toggle compares uris as exact strings: the files side must send
    /// byte-identical uris (it stores what it sent) or the same file will
    /// open again instead of toggling closed.
    #[test]
    fn toggle_compare_is_exact_string() {
        let mut s = Session::default();
        step(&mut s, show("file:///a.stl"));
        assert_eq!(
            step(&mut s, show("file://localhost/a.stl")),
            opened("file://localhost/a.stl")
        );
    }
}
