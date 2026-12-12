// SPDX-License-Identifier: GPL-3.0-only

//! Headless integration test for `--dbus-service` mode.
//!
//! The test brings its own session bus (a private `dbus-daemon`) and its
//! own display (a private Xvfb), so it never touches the caller's desktop
//! and a previewer already running there cannot interfere.
//!
//! Missing `dbus-daemon` or `Xvfb` fails the test: a suite that cannot run
//! must not report success.

mod common;

use common::Xvfb;
use futures_util::StreamExt;
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use zbus::match_rule::MatchRule;
use zbus::message::Type;
use zbus::{Proxy, connection};

const BUS_NAME: &str = "io.github.prestonbrown.cosmic-ext-previewer";
const INTERFACE_NAME: &str = "io.github.prestonbrown.cosmic_ext_previewer1";
const OBJECT_PATH: &str = "/io/github/prestonbrown/cosmic_ext_previewer";

/// The provisioned resource; a missing one fails the test with the reason.
fn required<T>(what: &str, provisioned: Result<T, String>) -> T {
    provisioned.unwrap_or_else(|reason| panic!("{what} is required: {reason}"))
}

/// A private session bus, killed on drop.
struct PrivateBus {
    daemon: Child,
    address: String,
}

impl PrivateBus {
    fn start() -> Result<PrivateBus, String> {
        use std::io::BufRead;
        let mut daemon = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--nopidfile", "--print-address=1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("cannot spawn dbus-daemon: {e}"))?;
        let mut address = String::new();
        let read = std::io::BufReader::new(daemon.stdout.take().expect("piped stdout"))
            .read_line(&mut address);
        let address = address.trim().to_string();
        if read.is_err() || address.is_empty() {
            let _ = daemon.kill();
            let _ = daemon.wait();
            return Err("dbus-daemon printed no bus address".into());
        }
        Ok(PrivateBus { daemon, address })
    }
}

impl Drop for PrivateBus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

/// Guard that kills and reaps the service on every path (assert panics
/// included), satisfying clippy's zombie-processes lint.
struct Service(Child);

impl Service {
    fn spawn(display: &str, bus: &PrivateBus) -> Service {
        // Scrub the caller's session so the daemon can only see the private
        // bus and the private Xvfb display.
        let child = Command::new(env!("CARGO_BIN_EXE_cosmic-ext-previewer"))
            .arg("--dbus-service")
            .env("DISPLAY", display)
            .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
            .env_remove("WAYLAND_SOCKET")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("X_PRIVILEGED_WAYLAND_SOCKET")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn cosmic-ext-previewer --dbus-service");
        Service(child)
    }

    fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        self.0.try_wait()
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn name_has_owner(session: &connection::Connection, name: &str) -> zbus::Result<bool> {
    let proxy = Proxy::new(
        session,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
    )
    .await?;
    proxy
        .call_method("NameHasOwner", &(name,))
        .await?
        .body()
        .deserialize()
}

#[tokio::test]
async fn owns_name_and_toggles() -> Result<(), Box<dyn std::error::Error>> {
    let bus = required("dbus-daemon", PrivateBus::start());
    let xvfb = required("Xvfb", Xvfb::start());
    let session = connection::Builder::address(bus.address.as_str())?
        .build()
        .await?;
    assert!(
        !name_has_owner(&session, BUS_NAME).await?,
        "a fresh private bus has no owner for {BUS_NAME}"
    );

    let mut child = Service::spawn(&xvfb.display, &bus);
    let mut owned = false;
    for _ in 0..50 {
        if name_has_owner(&session, BUS_NAME).await? {
            owned = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(owned, "service must own {BUS_NAME}");

    let proxy = Proxy::new(&session, BUS_NAME, OBJECT_PATH, INTERFACE_NAME).await?;

    // Close with no preview is a no-op: the service must stay alive.
    proxy.call_method("Close", &()).await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        child.try_wait()?.is_none(),
        "service must survive headless Close with no preview"
    );

    // ShowFile opens a window on the private display; the service must not
    // crash even though the "display" is a virtual framebuffer.
    let file = tempfile::Builder::new().suffix(".stl").tempfile()?;
    let uri = format!("file://{}", file.path().display());
    proxy.call_method("ShowFile", &(uri.as_str(), "")).await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(child.try_wait()?.is_none(), "service must survive ShowFile");

    // Watch for the Closed signal before triggering the toggle-close.
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface(INTERFACE_NAME)?
        .member("Closed")?
        .build();
    let mut signals = zbus::MessageStream::for_match_rule(rule, &session, None).await?;

    // The same uri again toggles: the window closes, the Closed signal is
    // emitted, and the service exits.
    proxy.call_method("ShowFile", &(uri.as_str(), "")).await?;

    let mut exited = None;
    for _ in 0..50 {
        if let Some(status) = child.try_wait()? {
            exited = Some(status);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let status = exited.expect("service must exit after toggle-close");
    assert_eq!(status.code(), Some(0), "clean exit after Closed");

    // The Closed signal must have reached the bus before the exit.
    let closed = tokio::time::timeout(Duration::from_millis(3000), signals.next()).await;
    let member_is_closed = |msg: &zbus::Message| {
        msg.header()
            .member()
            .is_some_and(|m| m.as_str() == "Closed")
    };
    assert!(
        matches!(&closed, Ok(Some(Ok(msg))) if member_is_closed(msg)),
        "Closed signal must be emitted on toggle-close, got {closed:?}"
    );

    Ok(())
}
