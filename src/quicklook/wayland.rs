// SPDX-License-Identifier: GPL-3.0-only

//! The real [`Desktop`]: one Wayland connection to cosmic-comp.
//!
//! - Focused app: `ext_foreign_toplevel_list_v1` for app_ids, plus
//!   `zcosmic_toplevel_info_v1` (v2+) for the activated state.
//! - Clipboard: `ext_data_control_v1`, which reads and sets the selection
//!   without keyboard focus.
//! - Ctrl+C: `zwp_virtual_keyboard_v1` with a two-key keymap.
//!
//! cosmic-comp offers all of these to every unsandboxed client.

use super::clipboard::{self, Offer, RestorePlan};
use super::{Desktop, trace, uri};
use cosmic_protocols::toplevel_info::v1::client::{
    zcosmic_toplevel_handle_v1 as cosmic_handle, zcosmic_toplevel_info_v1 as cosmic_info,
};
use std::collections::HashMap;
use std::io::Read;
use std::os::fd::{AsFd, OwnedFd};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wayland_client::backend::ObjectId;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, event_created_child};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1 as dc_device, ext_data_control_manager_v1 as dc_manager,
    ext_data_control_offer_v1 as dc_offer, ext_data_control_source_v1 as dc_source,
};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::{
    ext_foreign_toplevel_handle_v1 as ext_handle, ext_foreign_toplevel_list_v1 as ext_list,
};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1 as vk_manager, zwp_virtual_keyboard_v1 as vk,
};

/// How long cosmic-comp may take to report the toplevels' states: it sends
/// them from its next refresh, which it runs at most every 150 ms.
const FOCUS_WAIT: Duration = Duration::from_millis(400);
/// How long reading the old clipboard may take before key injection.
const SAVE_BUDGET: Duration = Duration::from_millis(300);
/// How long Files gets to answer Ctrl+C with a new clipboard.
const COPY_WAIT: Duration = Duration::from_millis(1000);
/// How long reading the copied file list may take.
const READ_BUDGET: Duration = Duration::from_millis(500);

/// Linux evdev key codes (the virtual keyboard protocol adds 8 for xkb).
const KEY_LEFTCTRL: u32 = 29;
const KEY_C: u32 = 46;
/// The Control real modifier's mask in any keymap built from "complete".
const CONTROL_MASK: u32 = 1 << 2;

/// Just the two keys quick look presses, at their usual xkb keycodes
/// (evdev + 8). Physical keys still held (Alt, Space) have no symbols in
/// it, so they add no modifiers to the Ctrl+C.
const KEYMAP: &str = r#"xkb_keymap {
    xkb_keycodes "cosmic-previewer" {
        minimum = 8;
        maximum = 255;
        <LCTL> = 37;
        <AB03> = 54;
    };
    xkb_types "cosmic-previewer" { include "complete" };
    xkb_compatibility "cosmic-previewer" { include "complete" };
    xkb_symbols "cosmic-previewer" {
        key <LCTL> { [ Control_L ] };
        key <AB03> { [ c, C ] };
        modifier_map Control { <LCTL> };
    };
};
"#;

struct Toplevel {
    ext: ext_handle::ExtForeignToplevelHandleV1,
    cosmic: Option<cosmic_handle::ZcosmicToplevelHandleV1>,
    app_id: String,
    activated: bool,
    /// The cosmic handle sent its first `state`.
    ready: bool,
}

#[derive(Default)]
struct State {
    info: Option<cosmic_info::ZcosmicToplevelInfoV1>,
    toplevels: Vec<Toplevel>,
    /// MIME types announced by each data offer.
    offers: HashMap<ObjectId, Vec<String>>,
    selection: Option<dc_offer::ExtDataControlOfferV1>,
    /// Bumped on every selection event.
    selection_changes: u64,
    /// `--hold-clipboard`: the data served, and whether someone replaced it.
    held: Option<Arc<Vec<clipboard::Held>>>,
    cancelled: bool,
}

pub struct WaylandDesktop {
    conn: Connection,
    queue: EventQueue<State>,
    state: State,
    seat: wl_seat::WlSeat,
    device: Option<dc_device::ExtDataControlDeviceV1>,
    manager: Option<dc_manager::ExtDataControlManagerV1>,
    keyboards: Option<vk_manager::ZwpVirtualKeyboardManagerV1>,
    /// `selection_changes` just before Ctrl+C went out.
    changes_before_copy: u64,
}

impl WaylandDesktop {
    /// Connect and bind what is offered; a missing protocol fails only the
    /// step that needs it. With `toplevels`, also wait until every
    /// toplevel's state is known.
    pub fn connect(toplevels: bool) -> Result<Self, String> {
        let conn = Connection::connect_to_env().map_err(|e| format!("no Wayland display: {e}"))?;
        let (globals, queue) =
            registry_queue_init::<State>(&conn).map_err(|e| format!("Wayland registry: {e}"))?;
        let qh = queue.handle();
        let seat = globals
            .bind::<wl_seat::WlSeat, _, _>(&qh, 1..=1, ())
            .map_err(|e| format!("no seat: {e}"))?;
        // Bind info before the list: each toplevel the list announces is
        // paired with its cosmic handle as it arrives.
        let state = State {
            info: toplevels
                .then(|| {
                    globals
                        .bind::<cosmic_info::ZcosmicToplevelInfoV1, _, _>(&qh, 2..=3, ())
                        .ok()
                })
                .flatten(),
            ..State::default()
        };
        if state.info.is_some() {
            let _ = globals.bind::<ext_list::ExtForeignToplevelListV1, _, _>(&qh, 1..=1, ());
        }
        let manager = globals
            .bind::<dc_manager::ExtDataControlManagerV1, _, _>(&qh, 1..=1, ())
            .ok();
        let device = manager.as_ref().map(|m| m.get_data_device(&seat, &qh, ()));
        let keyboards = globals
            .bind::<vk_manager::ZwpVirtualKeyboardManagerV1, _, _>(&qh, 1..=1, ())
            .ok();
        let mut desktop = Self {
            conn,
            queue,
            state,
            seat,
            device,
            manager,
            keyboards,
            changes_before_copy: 0,
        };
        // Toplevels and app_ids, then the cosmic states requested for them.
        desktop.roundtrip()?;
        if !toplevels {
            return Ok(desktop);
        }
        let all_ready = desktop.dispatch_until(Instant::now() + FOCUS_WAIT, |s| {
            s.toplevels.iter().all(|t| t.ready || t.cosmic.is_none())
        });
        trace(&format!(
            "toplevel states {}",
            if all_ready { "complete" } else { "incomplete" }
        ));
        Ok(desktop)
    }

    /// Every toplevel's app_id and whether it is activated.
    pub fn toplevels(&self) -> Vec<(String, bool)> {
        self.state
            .toplevels
            .iter()
            .map(|t| (t.app_id.clone(), t.activated))
            .collect()
    }

    /// MIME types of the current clipboard, without reading any data.
    pub fn clipboard_types(&self) -> Option<Vec<String>> {
        let offer = self.state.selection.as_ref()?;
        Some(
            self.state
                .offers
                .get(&offer.id())
                .cloned()
                .unwrap_or_default(),
        )
    }

    fn roundtrip(&mut self) -> Result<(), String> {
        self.queue
            .roundtrip(&mut self.state)
            .map(|_| ())
            .map_err(|e| format!("Wayland: {e}"))
    }

    /// Dispatch events until `done` holds or `deadline` passes.
    fn dispatch_until(&mut self, deadline: Instant, done: impl Fn(&State) -> bool) -> bool {
        loop {
            if self.queue.dispatch_pending(&mut self.state).is_err() {
                return false;
            }
            if done(&self.state) {
                return true;
            }
            let _ = self.conn.flush();
            let Some(guard) = self.queue.prepare_read() else {
                continue;
            };
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            let fd = guard.connection_fd();
            let mut fds = [rustix::event::PollFd::new(
                &fd,
                rustix::event::PollFlags::IN,
            )];
            let timeout = rustix::event::Timespec {
                tv_sec: left.as_secs() as _,
                tv_nsec: left.subsec_nanos() as _,
            };
            match rustix::event::poll(&mut fds, Some(&timeout)) {
                Ok(n) if n > 0 => {
                    if guard.read().is_err() {
                        return false;
                    }
                }
                Ok(_) => return false,
                Err(rustix::io::Errno::INTR) => {}
                Err(_) => return false,
            }
        }
    }

    /// Ask the selection's owner for each of `mimes` and read them all in
    /// parallel until `deadline`; `None` for a type not finished in time.
    fn receive(
        &mut self,
        offer: &dc_offer::ExtDataControlOfferV1,
        mimes: &[String],
        deadline: Instant,
    ) -> Vec<Option<Vec<u8>>> {
        let mut readers = Vec::new();
        let mut writers = Vec::new();
        for mime in mimes {
            match std::io::pipe() {
                Ok((r, w)) => {
                    offer.receive(mime.clone(), w.as_fd());
                    let _ = rustix::io::ioctl_fionbio(&r, true);
                    readers.push(Some(r));
                    writers.push(w);
                }
                Err(_) => readers.push(None),
            }
        }
        let _ = self.conn.flush();
        // Our write ends must close for the owner's EOF to reach us.
        drop(writers);
        read_all(readers, deadline, clipboard::MAX_SAVED_BYTES + 1)
    }
}

/// Read every pipe to EOF in parallel until `deadline`, keeping at most
/// `cap` bytes of each (a type over the cap is returned at cap length).
fn read_all(
    readers: Vec<Option<std::io::PipeReader>>,
    deadline: Instant,
    cap: usize,
) -> Vec<Option<Vec<u8>>> {
    let mut bufs: Vec<Vec<u8>> = vec![Vec::new(); readers.len()];
    let mut open: Vec<Option<std::io::PipeReader>> = readers;
    let mut done: Vec<bool> = open.iter().map(Option::is_none).collect();
    let mut failed: Vec<bool> = done.clone();
    loop {
        let pending: Vec<usize> = (0..open.len()).filter(|&i| !done[i]).collect();
        if pending.is_empty() {
            break;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let mut fds: Vec<rustix::event::PollFd> = pending
            .iter()
            .map(|&i| {
                rustix::event::PollFd::new(
                    open[i].as_ref().expect("pending readers are open"),
                    rustix::event::PollFlags::IN,
                )
            })
            .collect();
        let timeout = rustix::event::Timespec {
            tv_sec: left.as_secs() as _,
            tv_nsec: left.subsec_nanos() as _,
        };
        match rustix::event::poll(&mut fds, Some(&timeout)) {
            Ok(0) => break,
            Ok(_) => {}
            Err(rustix::io::Errno::INTR) => continue,
            Err(_) => break,
        }
        let ready: Vec<bool> = fds.iter().map(|f| !f.revents().is_empty()).collect();
        drop(fds);
        for (&i, ready) in pending.iter().zip(ready) {
            if !ready {
                continue;
            }
            let reader = open[i].as_mut().expect("pending readers are open");
            let mut chunk = [0u8; 64 * 1024];
            loop {
                match reader.read(&mut chunk) {
                    Ok(0) => {
                        done[i] = true;
                        break;
                    }
                    Ok(n) => {
                        bufs[i].extend_from_slice(&chunk[..n]);
                        if bufs[i].len() >= cap {
                            bufs[i].truncate(cap);
                            done[i] = true;
                            break;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => {
                        done[i] = true;
                        failed[i] = true;
                        break;
                    }
                }
            }
            if done[i] {
                open[i] = None;
            }
        }
    }
    bufs.into_iter()
        .zip(done.iter().zip(failed))
        .map(|(buf, (&done, failed))| (done && !failed).then_some(buf))
        .collect()
}

impl Desktop for WaylandDesktop {
    fn focused_app_id(&mut self) -> Option<String> {
        let focused = self
            .state
            .toplevels
            .iter()
            .find(|t| t.activated)
            .map(|t| t.app_id.clone());
        trace(&format!("focused app: {focused:?}"));
        focused
    }

    fn save_clipboard(&mut self) -> Option<Vec<Offer>> {
        let offer = self.state.selection.clone()?;
        let mimes = self
            .state
            .offers
            .get(&offer.id())
            .cloned()
            .unwrap_or_default();
        let data = self.receive(&offer, &mimes, Instant::now() + SAVE_BUDGET);
        trace(&format!(
            "saved clipboard: {} types, {} bytes, {} unread",
            mimes.len(),
            data.iter().flatten().map(Vec::len).sum::<usize>(),
            data.iter().filter(|d| d.is_none()).count()
        ));
        Some(mimes.into_iter().zip(data).collect())
    }

    fn send_copy(&mut self) -> Result<(), String> {
        if self.device.is_none() {
            return Err("the compositor offers no ext_data_control_v1".into());
        }
        let keyboards = self
            .keyboards
            .as_ref()
            .ok_or("the compositor offers no zwp_virtual_keyboard_v1")?;
        let keyboard = keyboards.create_virtual_keyboard(&self.seat, &self.queue.handle(), ());
        let keymap = keymap_fd().map_err(|e| format!("keymap: {e}"))?;
        // Size includes the trailing NUL the compositor expects.
        keyboard.keymap(1, keymap.as_fd(), KEYMAP.len() as u32 + 1);
        self.changes_before_copy = self.state.selection_changes;
        let time = now_ms();
        // Older smithay delivers virtual keys straight to the focused client
        // and only `modifiers` sets its modifier state; newer smithay feeds
        // them through the seat, where the Control_L key sets it. Doing both
        // works on either.
        keyboard.key(time, KEY_LEFTCTRL, 1);
        keyboard.modifiers(CONTROL_MASK, 0, 0, 0);
        keyboard.key(time, KEY_C, 1);
        keyboard.key(time, KEY_C, 0);
        keyboard.modifiers(0, 0, 0, 0);
        keyboard.key(time, KEY_LEFTCTRL, 0);
        keyboard.destroy();
        self.roundtrip()?;
        trace("sent Ctrl+C");
        Ok(())
    }

    fn wait_copied(&mut self) -> Option<(String, Vec<u8>)> {
        let before = self.changes_before_copy;
        let changed =
            self.dispatch_until(Instant::now() + COPY_WAIT, |s| s.selection_changes > before);
        if !changed {
            trace("no new clipboard after Ctrl+C");
            return None;
        }
        let Some(offer) = self.state.selection.clone() else {
            return Some((String::new(), Vec::new()));
        };
        let offered = self
            .state
            .offers
            .get(&offer.id())
            .cloned()
            .unwrap_or_default();
        let Some(mime) = uri::PREFERRED_MIMES
            .iter()
            .find(|m| offered.iter().any(|o| o == *m))
        else {
            trace(&format!("copied types have no file list: {offered:?}"));
            return Some((String::new(), Vec::new()));
        };
        let mime = mime.to_string();
        let data = self
            .receive(
                &offer,
                std::slice::from_ref(&mime),
                Instant::now() + READ_BUDGET,
            )
            .pop()
            .flatten()
            .unwrap_or_default();
        trace(&format!("copied {mime}: {} bytes", data.len()));
        Some((mime, data))
    }

    fn restore_clipboard(&mut self, plan: RestorePlan) {
        match plan {
            RestorePlan::Clear(reason) => {
                if let Some(device) = &self.device {
                    device.set_selection(None);
                    let _ = self.roundtrip();
                }
                trace(&format!("cleared clipboard ({reason:?})"));
            }
            RestorePlan::Hold(types) => match spawn_holder(&types) {
                Ok(()) => trace("clipboard handed to --hold-clipboard"),
                Err(e) => trace(&format!("cannot restore clipboard: {e}")),
            },
        }
    }
}

/// Start `cosmic-previewer --hold-clipboard` in its own process group (so
/// it outlives the preview) and hand it the saved types on stdin.
fn spawn_holder(types: &[clipboard::Held]) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::process::CommandExt;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut child = std::process::Command::new(exe)
        .arg("--hold-clipboard")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    stdin
        .write_all(&clipboard::encode(types))
        .map_err(|e| e.to_string())
}

/// `--hold-clipboard`: own the clipboard with `types` until another client
/// replaces it.
pub fn hold_clipboard(types: Vec<clipboard::Held>) -> Result<(), String> {
    let mut desktop = WaylandDesktop::connect(false)?;
    let manager = desktop
        .manager
        .clone()
        .ok_or("the compositor offers no ext_data_control_v1")?;
    let device = desktop.device.clone().ok_or("no data control device")?;
    let qh = desktop.queue.handle();
    let source = manager.create_data_source(&qh, ());
    for (mime, _) in &types {
        source.offer(mime.clone());
    }
    desktop.state.held = Some(Arc::new(types));
    device.set_selection(Some(&source));
    desktop.roundtrip()?;
    while !desktop.state.cancelled {
        desktop
            .queue
            .blocking_dispatch(&mut desktop.state)
            .map_err(|e| format!("Wayland: {e}"))?;
    }
    Ok(())
}

fn keymap_fd() -> std::io::Result<OwnedFd> {
    let fd = rustix::fs::memfd_create("cosmic-previewer-keymap", rustix::fs::MemfdFlags::CLOEXEC)?;
    let mut file = std::fs::File::from(fd);
    std::io::Write::write_all(&mut file, KEYMAP.as_bytes())?;
    std::io::Write::write_all(&mut file, &[0])?;
    Ok(file.into())
}

fn now_ms() -> u32 {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    (t.tv_sec as u64 * 1000 + t.tv_nsec as u64 / 1_000_000) as u32
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_seat::WlSeat,
        _: wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ext_list::ExtForeignToplevelListV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ext_list::ExtForeignToplevelListV1,
        event: ext_list::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let ext_list::Event::Toplevel { toplevel } = event {
            let cosmic = state
                .info
                .as_ref()
                .map(|info| info.get_cosmic_toplevel(&toplevel, qh, ()));
            state.toplevels.push(Toplevel {
                ext: toplevel,
                cosmic,
                app_id: String::new(),
                activated: false,
                ready: false,
            });
        }
    }

    event_created_child!(State, ext_list::ExtForeignToplevelListV1, [
        ext_list::EVT_TOPLEVEL_OPCODE => (ext_handle::ExtForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<ext_handle::ExtForeignToplevelHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        handle: &ext_handle::ExtForeignToplevelHandleV1,
        event: ext_handle::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(i) = state.toplevels.iter().position(|t| &t.ext == handle) else {
            return;
        };
        match event {
            ext_handle::Event::AppId { app_id } => state.toplevels[i].app_id = app_id,
            ext_handle::Event::Closed => {
                state.toplevels.remove(i);
            }
            _ => {}
        }
    }
}

impl Dispatch<cosmic_info::ZcosmicToplevelInfoV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &cosmic_info::ZcosmicToplevelInfoV1,
        _: cosmic_info::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }

    // Only v1 sends `toplevel`; bound at v2+ it never arrives.
    event_created_child!(State, cosmic_info::ZcosmicToplevelInfoV1, [
        cosmic_info::EVT_TOPLEVEL_OPCODE => (cosmic_handle::ZcosmicToplevelHandleV1, ()),
    ]);
}

impl Dispatch<cosmic_handle::ZcosmicToplevelHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        handle: &cosmic_handle::ZcosmicToplevelHandleV1,
        event: cosmic_handle::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(t) = state
            .toplevels
            .iter_mut()
            .find(|t| t.cosmic.as_ref() == Some(handle))
        else {
            return;
        };
        if let cosmic_handle::Event::State { state: bytes } = event {
            let activated = cosmic_handle::State::Activated as u32;
            t.activated = bytes
                .chunks_exact(4)
                .any(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]]) == activated);
            t.ready = true;
        }
    }
}

impl Dispatch<dc_manager::ExtDataControlManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &dc_manager::ExtDataControlManagerV1,
        _: dc_manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<dc_device::ExtDataControlDeviceV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &dc_device::ExtDataControlDeviceV1,
        event: dc_device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            dc_device::Event::DataOffer { id } => {
                state.offers.insert(id.id(), Vec::new());
            }
            dc_device::Event::Selection { id } => {
                if let Some(old) = state.selection.take()
                    && id.as_ref() != Some(&old)
                {
                    state.offers.remove(&old.id());
                    old.destroy();
                }
                state.selection = id;
                state.selection_changes += 1;
            }
            dc_device::Event::PrimarySelection { id: Some(offer) } => {
                state.offers.remove(&offer.id());
                offer.destroy();
            }
            _ => {}
        }
    }

    event_created_child!(State, dc_device::ExtDataControlDeviceV1, [
        dc_device::EVT_DATA_OFFER_OPCODE => (dc_offer::ExtDataControlOfferV1, ()),
    ]);
}

impl Dispatch<dc_offer::ExtDataControlOfferV1, ()> for State {
    fn event(
        state: &mut Self,
        offer: &dc_offer::ExtDataControlOfferV1,
        event: dc_offer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let dc_offer::Event::Offer { mime_type } = event
            && let Some(mimes) = state.offers.get_mut(&offer.id())
        {
            mimes.push(mime_type);
        }
    }
}

impl Dispatch<dc_source::ExtDataControlSourceV1, ()> for State {
    fn event(
        state: &mut Self,
        source: &dc_source::ExtDataControlSourceV1,
        event: dc_source::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            dc_source::Event::Send { mime_type, fd } => {
                let Some(held) = state.held.clone() else {
                    return;
                };
                // A slow reader must not stall the event loop.
                std::thread::spawn(move || {
                    if let Some((_, data)) = held.iter().find(|(m, _)| *m == mime_type) {
                        let mut out = std::fs::File::from(fd);
                        let _ = std::io::Write::write_all(&mut out, data);
                    }
                });
            }
            dc_source::Event::Cancelled => {
                source.destroy();
                state.cancelled = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<vk_manager::ZwpVirtualKeyboardManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &vk_manager::ZwpVirtualKeyboardManagerV1,
        _: vk_manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<vk::ZwpVirtualKeyboardV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &vk::ZwpVirtualKeyboardV1,
        _: vk::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
