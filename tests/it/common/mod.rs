// SPDX-License-Identifier: GPL-3.0-only

//! Helpers shared by the integration tests.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// The private display's screen unless a test asks for another.
pub const SCREEN: &str = "800x600";

/// A private Xvfb display, torn down on drop.
pub struct Xvfb {
    child: Child,
    pub display: String,
}

impl Xvfb {
    /// Start Xvfb and let it claim a free display itself (`-displayfd`):
    /// parallel tests, and other programs starting Xvfb, can never land on
    /// the same display. Xvfb reports the number only once it accepts
    /// clients. `Err` carries why no display could be provisioned.
    ///
    /// `-noreset`: by default an X server resets each time its last client
    /// disconnects and drops any client still connecting, so the app's
    /// XOpenDisplay fails when it races the harness's own xdpyinfo and
    /// xdotool probes.
    pub fn start() -> Result<Xvfb, String> {
        Self::start_with_screen(SCREEN)
    }

    /// `start` with a screen of `screen` (`WIDTHxHEIGHT`).
    pub fn start_with_screen(screen: &str) -> Result<Xvfb, String> {
        use std::io::BufRead;
        let mut child = Command::new("Xvfb")
            .args([
                "-displayfd",
                "1",
                "-noreset",
                "-nolisten",
                "tcp",
                "-screen",
                "0",
                &format!("{screen}x24"),
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("cannot spawn Xvfb: {e}"))?;
        let stdout = child.stdout.take().expect("piped stdout");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = std::io::BufReader::new(stdout).read_line(&mut line);
            let _ = tx.send(line);
        });
        match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(line) if !line.trim().is_empty() => {
                let xvfb = Xvfb {
                    child,
                    display: format!(":{}", line.trim()),
                };
                xvfb.wait_until_it_answers()?;
                Ok(xvfb)
            }
            other => {
                let _ = child.kill();
                let _ = child.wait();
                Err(format!("Xvfb did not report a display ({other:?})"))
            }
        }
    }
}

impl Xvfb {
    /// Polls with `xdpyinfo` until the server answers a client (5 s cap): a
    /// client started right after `-displayfd` reports can still fail to
    /// open the display on a loaded machine.
    fn wait_until_it_answers(&self) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let ok = Command::new("xdpyinfo")
                .args(["-display", &self.display])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map_err(|e| format!("xdpyinfo is required for the GUI tests: {e}"))?
                .success();
            if ok {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(format!("Xvfb {} never answered xdpyinfo", self.display));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Xvfb {
    /// SIGTERM first, so Xvfb removes its lock file and socket; a killed
    /// server leaves both behind for the next test to trip over.
    fn drop(&mut self) {
        let _ = Command::new("kill")
            .args(["-TERM", &self.child.id().to_string()])
            .status();
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Runs `program` with `args`; a missing tool fails the test by name.
fn run(display: &str, program: &str, args: &[&str]) -> std::process::Output {
    Command::new(program)
        .args(args)
        .env("DISPLAY", display)
        .output()
        .unwrap_or_else(|e| panic!("{program} is required for the GUI tests: {e}"))
}

/// A standalone previewer on its own private Xvfb display, driven with
/// xdotool and captured with ImageMagick `import`. Needs Xvfb, xdotool and
/// ImageMagick; a missing tool fails the test, it never skips.
pub struct Gui {
    app: Child,
    window: String,
    stderr: PathBuf,
    // Dropped last: the display must outlive the app.
    xvfb: Xvfb,
}

impl Gui {
    /// Opens `file` and waits for its window (titled with the file name)
    /// to map and render.
    pub fn open(file: &Path) -> Gui {
        Self::open_with_env(file, &[])
    }

    /// `open` with extra environment variables for the previewer.
    pub fn open_with_env(file: &Path, env: &[(&str, &Path)]) -> Gui {
        Self::open_on_screen(file, SCREEN, env)
    }

    /// `open_with_env` on a screen of `screen` (`WIDTHxHEIGHT`).
    pub fn open_on_screen(file: &Path, screen: &str, env: &[(&str, &Path)]) -> Gui {
        let xvfb =
            Xvfb::start_with_screen(screen).unwrap_or_else(|e| panic!("Xvfb is required: {e}"));
        let stderr = std::env::temp_dir().join(format!(
            "cosmic-ext-previewer-gui-{}-{}.log",
            std::process::id(),
            xvfb.display.trim_start_matches(':')
        ));
        let app = Command::new(env!("CARGO_BIN_EXE_cosmic-ext-previewer"))
            .arg(file)
            .env("DISPLAY", &xvfb.display)
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("WAYLAND_SOCKET")
            .env_remove("X_PRIVILEGED_WAYLAND_SOCKET")
            .envs(env.iter().copied())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&stderr).unwrap())
            .spawn()
            .expect("spawn cosmic-ext-previewer");
        let mut gui = Gui {
            app,
            window: String::new(),
            stderr,
            xvfb,
        };
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            gui.assert_running("before its window mapped");
            let out = run(
                &gui.xvfb.display,
                "xdotool",
                &["search", "--onlyvisible", "--name", &format!("^{name}$")],
            );
            if let Some(id) = String::from_utf8_lossy(&out.stdout).lines().next() {
                gui.window = id.to_string();
                break;
            }
            assert!(Instant::now() < deadline, "no window titled {name:?}");
            std::thread::sleep(Duration::from_millis(100));
        }
        run(
            &gui.xvfb.display,
            "xdotool",
            &["windowfocus", "--sync", &gui.window],
        );
        gui.settle();
        gui
    }

    fn assert_running(&mut self, when: &str) {
        if let Ok(Some(status)) = self.app.try_wait() {
            let answers = Command::new("xdpyinfo")
                .args(["-display", &self.xvfb.display])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            let server = match self.xvfb.child.try_wait() {
                Ok(None) => "running",
                _ => "exited",
            };
            panic!(
                "previewer exited ({status}) {when} on {} (Xvfb {server}, answers xdpyinfo: {answers}):\n{}",
                self.xvfb.display,
                std::fs::read_to_string(&self.stderr).unwrap_or_default()
            );
        }
    }

    /// Sends one xdotool key name (e.g. `Down`, `plus`) and waits for the
    /// window to stop changing.
    pub fn key(&mut self, key: &str) {
        run(
            &self.xvfb.display,
            "xdotool",
            &["key", "--clearmodifiers", key],
        );
        self.settle();
    }

    /// Sends one xdotool key name without waiting for the window, for a
    /// key that closes it.
    pub fn key_no_settle(&mut self, key: &str) {
        run(
            &self.xvfb.display,
            "xdotool",
            &["key", "--clearmodifiers", key],
        );
    }

    /// Sends several keys back to back, as fast as xdotool can, without
    /// waiting for the window in between.
    pub fn keys_at_once(&mut self, keys: &[&str]) {
        let mut args = vec!["key", "--clearmodifiers", "--delay", "0"];
        args.extend_from_slice(keys);
        run(&self.xvfb.display, "xdotool", &args);
    }

    /// What the previewer has written to stderr so far.
    pub fn log(&self) -> String {
        std::fs::read_to_string(&self.stderr).unwrap_or_default()
    }

    /// Scrolls the wheel down `clicks` times with the pointer at window
    /// coordinate (`x`, `y`).
    pub fn wheel_down(&mut self, x: u32, y: u32, clicks: u32) {
        self.wheel(x, y, "5", clicks);
    }

    /// Scrolls the wheel up `clicks` times at window coordinate (`x`, `y`).
    pub fn wheel_up(&mut self, x: u32, y: u32, clicks: u32) {
        self.wheel(x, y, "4", clicks);
    }

    fn wheel(&mut self, x: u32, y: u32, button: &str, clicks: u32) {
        self.pointer_to(x, y);
        for _ in 0..clicks {
            run(&self.xvfb.display, "xdotool", &["click", button]);
        }
        self.settle();
    }

    fn pointer_to(&self, x: u32, y: u32) {
        let (x, y) = (x.to_string(), y.to_string());
        run(
            &self.xvfb.display,
            "xdotool",
            &["mousemove", "--window", &self.window, &x, &y],
        );
    }

    /// Left-button drag from window coordinate (`x`, `y`) in `steps` moves
    /// of (`dx`, `dy`) pixels each, then release.
    pub fn drag(&mut self, x: u32, y: u32, dx: i32, dy: i32, steps: u32) {
        self.pointer_to(x, y);
        run(&self.xvfb.display, "xdotool", &["mousedown", "1"]);
        let (dx, dy) = (dx.to_string(), dy.to_string());
        for _ in 0..steps {
            run(
                &self.xvfb.display,
                "xdotool",
                &["mousemove_relative", "--", &dx, &dy],
            );
            std::thread::sleep(Duration::from_millis(16));
        }
        run(&self.xvfb.display, "xdotool", &["mouseup", "1"]);
        self.settle();
    }

    /// Presses the left button at window coordinate (`x`, `y`) and moves
    /// by (`dx`, `dy`), leaving the button held.
    pub fn press_and_move(&mut self, x: u32, y: u32, dx: i32, dy: i32) {
        self.pointer_to(x, y);
        run(&self.xvfb.display, "xdotool", &["mousedown", "1"]);
        let (dx, dy) = (dx.to_string(), dy.to_string());
        run(
            &self.xvfb.display,
            "xdotool",
            &["mousemove_relative", "--", &dx, &dy],
        );
    }

    /// Releases the left button.
    pub fn release(&mut self) {
        run(&self.xvfb.display, "xdotool", &["mouseup", "1"]);
        self.settle();
    }

    /// CPU time the previewer has used so far, user plus system.
    pub fn cpu_time(&self) -> Duration {
        let stat = std::fs::read_to_string(format!("/proc/{}/stat", self.app.id()))
            .expect("read the previewer's /proc stat");
        // Fields after the parenthesised command name; utime and stime are
        // the 14th and 15th fields of the whole line.
        let rest = &stat[stat.rfind(')').expect("stat has a command name") + 2..];
        let fields: Vec<&str> = rest.split_whitespace().collect();
        let ticks: u64 = fields[11].parse::<u64>().unwrap() + fields[12].parse::<u64>().unwrap();
        let out = Command::new("getconf")
            .arg("CLK_TCK")
            .output()
            .expect("getconf must be installed");
        let per_sec: u64 = String::from_utf8_lossy(&out.stdout).trim().parse().unwrap();
        Duration::from_secs_f64(ticks as f64 / per_sec as f64)
    }

    /// The window's size as the X server has it.
    pub fn geometry(&self) -> (u32, u32) {
        let out = run(
            &self.xvfb.display,
            "xdotool",
            &["getwindowgeometry", &self.window],
        );
        let text = String::from_utf8_lossy(&out.stdout);
        let size = text
            .lines()
            .find_map(|l| l.trim().strip_prefix("Geometry: "))
            .unwrap_or_else(|| panic!("no geometry in {text:?}"));
        let (w, h) = size.split_once('x').expect("WxH");
        (w.parse().unwrap(), h.parse().unwrap())
    }

    /// The window's position on the screen, from xdotool.
    pub fn position(&self) -> (i32, i32) {
        let out = run(
            &self.xvfb.display,
            "xdotool",
            &["getwindowgeometry", &self.window],
        );
        let text = String::from_utf8_lossy(&out.stdout);
        let at = text
            .lines()
            .find_map(|l| l.trim().strip_prefix("Position: "))
            .unwrap_or_else(|| panic!("no position in {text:?}"));
        let at = at.split_whitespace().next().expect("X,Y");
        let (x, y) = at.split_once(',').expect("X,Y");
        (x.parse().unwrap(), y.parse().unwrap())
    }

    /// The window's center on the screen.
    pub fn center(&self) -> (i32, i32) {
        let (x, y) = self.position();
        let (w, h) = self.geometry();
        (x + w as i32 / 2, y + h as i32 / 2)
    }

    /// Moves the window from outside, as a user dragging it would.
    pub fn move_window(&mut self, x: i32, y: i32) {
        let (x, y) = (x.to_string(), y.to_string());
        run(
            &self.xvfb.display,
            "xdotool",
            &["windowmove", "--sync", &self.window, &x, &y],
        );
        self.settle();
    }

    /// Polls the window's size until `ready` accepts it (10 s cap) and
    /// returns it; for sizes that follow an off-thread load.
    pub fn wait_for_geometry(&self, what: &str, ready: impl Fn((u32, u32)) -> bool) -> (u32, u32) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let size = self.geometry();
            if ready(size) {
                return size;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; window is {size:?}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Resizes the window from outside, as a user dragging its edge would.
    pub fn resize_window(&mut self, width: u32, height: u32) {
        let (w, h) = (width.to_string(), height.to_string());
        run(
            &self.xvfb.display,
            "xdotool",
            &["windowsize", "--sync", &self.window, &w, &h],
        );
        self.settle();
    }

    /// Maximizes the window, or ends that, as a window manager would: sets
    /// or clears `_NET_WM_STATE`, then gives the window `size`.
    pub fn set_maximized(&mut self, on: bool, size: (u32, u32)) {
        use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, PropMode};
        use x11rb::wrapper::ConnectionExt as _;
        let (conn, _) = x11rb::connect(Some(&self.xvfb.display)).expect("the test display");
        let atom = |name: &str| {
            conn.intern_atom(false, name.as_bytes())
                .unwrap()
                .reply()
                .unwrap()
                .atom
        };
        let state = if on {
            vec![
                atom("_NET_WM_STATE_MAXIMIZED_VERT"),
                atom("_NET_WM_STATE_MAXIMIZED_HORZ"),
            ]
        } else {
            Vec::new()
        };
        let window: u32 = self.window.parse().unwrap();
        conn.change_property32(
            PropMode::REPLACE,
            window,
            atom("_NET_WM_STATE"),
            AtomEnum::ATOM,
            &state,
        )
        .unwrap();
        conn.sync().unwrap();
        self.resize_window(size.0, size.1);
    }

    /// The window's current title.
    pub fn title(&self) -> String {
        let out = run(
            &self.xvfb.display,
            "xdotool",
            &["getwindowname", &self.window],
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// Whether the previewer process is still running.
    pub fn running(&mut self) -> bool {
        matches!(self.app.try_wait(), Ok(None))
    }

    /// The window's pixels.
    pub fn capture(&mut self) -> image::RgbaImage {
        self.assert_running("while being captured");
        let out = run(
            &self.xvfb.display,
            "import",
            &["-window", &self.window, "png:-"],
        );
        assert!(
            out.status.success(),
            "import failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        image::load_from_memory(&out.stdout)
            .expect("decode window capture")
            .to_rgba8()
    }

    /// Polls captures until `ready` accepts one (10 s cap) and returns it;
    /// for content that loads off the UI thread.
    pub fn wait_for(
        &mut self,
        what: &str,
        ready: impl Fn(&image::RgbaImage) -> bool,
    ) -> image::RgbaImage {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let img = self.capture();
            if ready(&img) {
                return img;
            }
            if Instant::now() >= deadline {
                let shot = std::env::temp_dir().join(format!(
                    "cosmic-ext-previewer-gui-timeout-{}-{}.png",
                    std::process::id(),
                    self.xvfb.display.trim_start_matches(':')
                ));
                let _ = img.save(&shot);
                panic!(
                    "timed out waiting for {what}; last capture: {}",
                    shot.display()
                );
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Waits until two captures 150 ms apart are identical (5 s cap).
    pub fn settle(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut last = self.capture();
        while Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(150));
            let next = self.capture();
            if next == last {
                return;
            }
            last = next;
        }
    }
}

impl Drop for Gui {
    fn drop(&mut self) {
        let _ = self.app.kill();
        let _ = self.app.wait();
        let _ = std::fs::remove_file(&self.stderr);
    }
}

/// Fraction of the window's inner area (10% in from the sides and bottom,
/// 20% down from the top, clear of the header bar whose height and color
/// follow the desktop theme) whose pixels differ from `background`.
pub fn coverage(img: &image::RgbaImage, background: image::Rgba<u8>) -> f64 {
    let (w, h) = img.dimensions();
    let (x0, x1, y0, y1) = (w / 10, w * 9 / 10, h / 5, h * 9 / 10);
    let mut hit = 0u64;
    for y in y0..y1 {
        for x in x0..x1 {
            if *img.get_pixel(x, y) != background {
                hit += 1;
            }
        }
    }
    hit as f64 / f64::from((x1 - x0) * (y1 - y0))
}

/// Fraction of pixels that differ between two same-sized captures.
pub fn diff_fraction(a: &image::RgbaImage, b: &image::RgbaImage) -> f64 {
    assert_eq!(a.dimensions(), b.dimensions(), "captures differ in size");
    let differing = a.pixels().zip(b.pixels()).filter(|(p, q)| p != q).count();
    differing as f64 / (a.width() * a.height()) as f64
}

/// Fails when anything is drawn in the strip just above the window's bottom
/// edge, where a horizontal scrollbar sits.
pub fn assert_nothing_along_the_bottom(img: &image::RgbaImage) {
    let (w, h) = img.dimensions();
    let background = *img.get_pixel(w / 2, h - 30);
    let drawn = (h - 24..h - 10)
        .flat_map(|y| (24..w - 24).map(move |x| (x, y)))
        .filter(|&(x, y)| *img.get_pixel(x, y) != background)
        .count();
    assert_eq!(
        drawn, 0,
        "pixels drawn along the bottom of a {w}x{h} window"
    );
}
