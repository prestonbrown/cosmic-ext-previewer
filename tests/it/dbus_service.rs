// SPDX-License-Identifier: GPL-3.0-only

//! Headless integration test for `--dbus-service` mode.
//!
//! The test brings its own session bus (a private `dbus-daemon`) and its
//! own display (a private Xvfb), so it never touches the caller's desktop
//! and a previewer already running there cannot interfere.
//!
//! Missing `dbus-daemon` or `Xvfb` fails the test: a suite that cannot run
//! must not report success.

use crate::common::Xvfb;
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

/// A one-page blank PDF of `w`x`h` points.
fn write_pdf(path: &std::path::Path, w: u32, h: u32) {
    let objects = [
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_string(),
        format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 {w} {h}]>>"),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj{body}endobj\n", i + 1).as_bytes());
    }
    let xref_at = out.len();
    out.extend_from_slice(b"xref\n0 4\n0000000000 65535 f \n");
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer<</Size 4/Root 1 0 R>>\nstartxref\n{xref_at}\n%%EOF").as_bytes(),
    );
    std::fs::write(path, out).unwrap();
}

/// Runs xdotool on `display`; its stdout.
fn xdotool(display: &str, args: &[&str]) -> String {
    let out = Command::new("xdotool")
        .args(args)
        .env("DISPLAY", display)
        .output()
        .expect("xdotool is required");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The window titled `name` on `display`, once it is mapped: its size and
/// the share of it that is pure white (a rendered blank page).
fn window_shown(display: &str, name: &str) -> Option<((u32, u32), f64)> {
    let found = xdotool(
        display,
        &["search", "--onlyvisible", "--name", &format!("^{name}$")],
    );
    let id = found.lines().next()?.to_string();
    let geometry = xdotool(display, &["getwindowgeometry", &id]);
    let (w, h) = geometry
        .lines()
        .find_map(|l| l.trim().strip_prefix("Geometry: "))?
        .split_once('x')?;
    let out = Command::new("import")
        .args(["-window", &id, "png:-"])
        .env("DISPLAY", display)
        .output()
        .expect("ImageMagick is required");
    let img = image::load_from_memory(&out.stdout).ok()?.to_rgba8();
    let white = img.pixels().filter(|p| p.0 == [255, 255, 255, 255]).count();
    let share = white as f64 / (img.width() * img.height()) as f64;
    Some(((w.parse().ok()?, h.parse().ok()?), share))
}

#[tokio::test]
async fn the_first_show_file_opens_a_window_shaped_for_the_file_and_loads_it()
-> Result<(), Box<dyn std::error::Error>> {
    let bus = required("dbus-daemon", PrivateBus::start());
    let xvfb = required("Xvfb", Xvfb::start());
    let session = connection::Builder::address(bus.address.as_str())?
        .build()
        .await?;
    let _child = Service::spawn(&xvfb.display, &bus);
    for _ in 0..50 {
        if name_has_owner(&session, BUS_NAME).await? {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("landscape.pdf");
    write_pdf(&file, 792, 612);
    let proxy = Proxy::new(&session, BUS_NAME, OBJECT_PATH, INTERFACE_NAME).await?;
    let uri = format!("file://{}", file.display());
    proxy.call_method("ShowFile", &(uri.as_str(), "")).await?;

    // The page loads off the UI thread: the window must start that load
    // and come out landscape, like the page.
    let mut last = None;
    for _ in 0..100 {
        last = window_shown(&xvfb.display, "landscape.pdf");
        if let Some(((w, h), white)) = last
            && w > h
            && white > 0.3
        {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("no landscape window showing the page: (size, white share) {last:?}");
}

/// Sends `key` to the window titled `name`, once it is on screen.
async fn press(display: &str, name: &str, key: &str) {
    for _ in 0..100 {
        let found = xdotool(
            display,
            &["search", "--onlyvisible", "--name", &format!("^{name}$")],
        );
        if let Some(id) = found.lines().next() {
            tokio::time::sleep(Duration::from_millis(500)).await;
            xdotool(display, &["windowfocus", "--sync", id]);
            xdotool(display, &["key", key]);
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("no window titled {name}");
}

async fn titled(display: &str, name: &str) -> bool {
    for _ in 0..50 {
        if window_shown(display, name).is_some() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

/// A service on a private bus and display, with `a.txt` and `b.txt` to show.
struct Folder {
    session: connection::Connection,
    child: Service,
    xvfb: Xvfb,
    _bus: PrivateBus,
    _dir: tempfile::TempDir,
    a: String,
    b: String,
}

impl Folder {
    async fn start() -> Result<Folder, Box<dyn std::error::Error>> {
        let bus = required("dbus-daemon", PrivateBus::start());
        let xvfb = required("Xvfb", Xvfb::start());
        let session = connection::Builder::address(bus.address.as_str())?
            .build()
            .await?;
        let child = Service::spawn(&xvfb.display, &bus);
        for _ in 0..50 {
            if name_has_owner(&session, BUS_NAME).await? {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let dir = tempfile::tempdir()?;
        for name in ["a.txt", "b.txt"] {
            std::fs::write(dir.path().join(name), "text\n")?;
        }
        let uri = |name: &str| format!("file://{}", dir.path().join(name).display());
        let (a, b) = (uri("a.txt"), uri("b.txt"));
        Ok(Folder {
            session,
            child,
            xvfb,
            _bus: bus,
            _dir: dir,
            a,
            b,
        })
    }

    async fn proxy(&self) -> zbus::Result<Proxy<'_>> {
        Proxy::new(&self.session, BUS_NAME, OBJECT_PATH, INTERFACE_NAME).await
    }

    async fn signals(&self) -> Result<zbus::MessageStream, Box<dyn std::error::Error>> {
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .interface(INTERFACE_NAME)?
            .build();
        Ok(zbus::MessageStream::for_match_rule(rule, &self.session, None).await?)
    }
}

async fn next_member(signals: &mut zbus::MessageStream) -> Option<String> {
    let msg = tokio::time::timeout(Duration::from_secs(3), signals.next())
        .await
        .ok()??
        .ok()?;
    msg.header().member().map(|m| m.to_string())
}

#[tokio::test]
async fn up_and_down_step_through_the_folder_for_a_plain_show_file()
-> Result<(), Box<dyn std::error::Error>> {
    let mut f = Folder::start().await?;
    let proxy = f.proxy().await?;
    proxy.call_method("ShowFile", &(f.a.as_str(), "")).await?;
    press(&f.xvfb.display, "a.txt", "Down").await;
    assert!(titled(&f.xvfb.display, "b.txt").await, "Down shows b.txt");
    press(&f.xvfb.display, "b.txt", "Up").await;
    assert!(titled(&f.xvfb.display, "a.txt").await, "Up shows a.txt");
    press(&f.xvfb.display, "a.txt", "Down").await;
    assert!(titled(&f.xvfb.display, "b.txt").await);

    // The file now on screen is the one a second ShowFile toggles closed.
    let mut signals = f.signals().await?;
    proxy.call_method("ShowFile", &(f.b.as_str(), "")).await?;
    assert_eq!(next_member(&mut signals).await.as_deref(), Some("Closed"));
    for _ in 0..50 {
        if f.child.try_wait()?.is_some() {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the service did not exit after closing");
}

#[tokio::test]
async fn a_caller_that_handles_navigation_gets_the_signals()
-> Result<(), Box<dyn std::error::Error>> {
    let f = Folder::start().await?;
    let proxy = f.proxy().await?;
    let mut signals = f.signals().await?;
    let options = std::collections::HashMap::from([(
        "handles-navigation",
        zbus::zvariant::Value::from(true),
    )]);
    proxy
        .call_method("ShowFileWithOptions", &(f.a.as_str(), "", options))
        .await?;
    press(&f.xvfb.display, "a.txt", "Down").await;
    assert_eq!(
        next_member(&mut signals).await.as_deref(),
        Some("NextRequested")
    );
    press(&f.xvfb.display, "a.txt", "Prior").await;
    assert_eq!(
        next_member(&mut signals).await.as_deref(),
        Some("PrevRequested")
    );
    assert!(
        window_shown(&f.xvfb.display, "a.txt").is_some(),
        "the caller moves"
    );
    Ok(())
}
