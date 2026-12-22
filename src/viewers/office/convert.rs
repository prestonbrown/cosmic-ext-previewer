// SPDX-License-Identifier: GPL-3.0-only

//! Faithful previews through LibreOffice, when it is installed: the file is
//! converted to PDF by a headless LibreOffice with its own profile, in its
//! own process group, killed as a group on cancel or timeout. Results are
//! cached by path, modification time and size.

use crate::viewers::load::CancelToken;
use std::ffi::OsString;
use std::fs::{self, File};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// Names the LibreOffice launcher to use, overriding the `PATH` search; an
/// empty value means LibreOffice is not installed. Meant for tests.
pub const SOFFICE_ENV: &str = "COSMIC_EXT_PREVIEWER_SOFFICE";
/// Longest a conversion may run.
pub const TIME_LIMIT: Duration = Duration::from_secs(30);
/// Converted PDFs kept in the cache, in bytes; the oldest go first.
pub const CACHE_CAP_BYTES: u64 = 256 << 20;
/// Largest PDF a conversion may produce.
const MAX_PDF_BYTES: u64 = 200 << 20;
/// LibreOffice profiles kept, one per conversion running at once.
const PROFILE_SLOTS: usize = 4;
/// Exit status LibreOffice uses to ask its launcher for a restart, which it
/// does once after creating a fresh profile.
const RESTART_STATUS: i32 = 81;
/// Unfinished work directories older than this belong to a crashed run.
const STALE_WORK: Duration = Duration::from_secs(600);
const POLL: Duration = Duration::from_millis(20);

/// Profile settings written before a profile's first use: no macros, no
/// active content, no link updates or untrusted remote links on load.
const PROFILE_SETTINGS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<oor:items xmlns:oor="http://openoffice.org/2001/registry" xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
<item oor:path="/org.openoffice.Office.Common/Security/Scripting"><prop oor:name="DisableMacrosExecution" oor:op="fuse"><value>true</value></prop></item>
<item oor:path="/org.openoffice.Office.Common/Security/Scripting"><prop oor:name="MacroSecurityLevel" oor:op="fuse"><value>3</value></prop></item>
<item oor:path="/org.openoffice.Office.Common/Security/Scripting"><prop oor:name="BlockUntrustedRefererLinks" oor:op="fuse"><value>true</value></prop></item>
<item oor:path="/org.openoffice.Office.Common/Security/Scripting"><prop oor:name="DisableActiveContent" oor:op="fuse"><value>true</value></prop></item>
<item oor:path="/org.openoffice.Office.Writer/Content/Update"><prop oor:name="Link" oor:op="fuse"><value>0</value></prop></item>
<item oor:path="/org.openoffice.Office.Calc/Content/Update"><prop oor:name="Link" oor:op="fuse"><value>1</value></prop></item>
</oor:items>
"#;

/// The LibreOffice launcher: `$COSMIC_EXT_PREVIEWER_SOFFICE`, else `soffice` or
/// `libreoffice` on `PATH`.
pub fn find_soffice() -> Option<PathBuf> {
    if let Some(v) = std::env::var_os(SOFFICE_ENV) {
        let p = PathBuf::from(v);
        return (!p.as_os_str().is_empty() && p.is_file()).then_some(p);
    }
    let path = std::env::var_os("PATH")?;
    for name in ["soffice", "libreoffice"] {
        for dir in std::env::split_paths(&path) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// The program to run for `soffice`: the `soffice.bin` beside the launcher
/// script when there is one, so the process this app starts is the one that
/// does the work and dies with it; otherwise the launcher.
fn worker_for(soffice: &Path) -> PathBuf {
    let real = fs::canonicalize(soffice).unwrap_or_else(|_| soffice.to_path_buf());
    match real.parent().map(|d| d.join("soffice.bin")) {
        Some(bin) if bin.is_file() => bin,
        _ => real,
    }
}

/// `~/.cache/cosmic-ext-previewer/office` (or under `$XDG_CACHE_HOME`).
pub fn default_cache_dir() -> Option<PathBuf> {
    Some(crate::cache_dir()?.join("office"))
}

/// Kills a running conversion's process group from any thread. The view
/// that started a conversion holds a [`KillOnDrop`], so dropping the view
/// (navigation, closing the window) kills LibreOffice at once instead of at
/// the converting thread's next poll.
#[derive(Clone, Debug, Default)]
pub struct Killer(Arc<Mutex<KillState>>);

#[derive(Debug, Default)]
struct KillState {
    pgid: Option<i32>,
    killed: bool,
}

fn kill_group(pgid: i32) {
    if pgid > 1 {
        // SAFETY: kill(2) with a negative pid signals the process group the
        // conversion created for itself and nothing else.
        unsafe {
            libc::kill(-pgid, libc::SIGKILL);
        }
    }
}

impl Killer {
    pub fn kill(&self) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.killed = true;
        if let Some(pgid) = state.pgid.take() {
            kill_group(pgid);
        }
    }

    /// Records the running group; false when the kill already came.
    fn register(&self, pgid: i32) -> bool {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if state.killed {
            return false;
        }
        state.pgid = Some(pgid);
        true
    }

    fn clear(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).pgid = None;
    }

    fn killed(&self) -> bool {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).killed
    }

    /// The process group of the LibreOffice running now, if any.
    pub fn running_group(&self) -> Option<i32> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).pgid
    }
}

#[derive(Debug, Default)]
pub struct KillOnDrop(pub Killer);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        self.0.kill();
    }
}

/// Conversions between claiming a profile and having cleaned up after themselves.
static RUNNING: AtomicUsize = AtomicUsize::new(0);

struct Running;

impl Running {
    fn start() -> Self {
        RUNNING.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Waits until no conversion is running, for `limit` at most. Called after
/// the conversions were killed and before the process ends, so a profile
/// LibreOffice was killed in the middle of writing is deleted.
pub fn wait_idle(limit: Duration) {
    let start = Instant::now();
    while RUNNING.load(Ordering::SeqCst) > 0 && start.elapsed() < limit {
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// FNV-1a 64 of the parts, for cache file names.
fn fnv(parts: &[&[u8]]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for &b in *part {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// `path` as a `file://` URL, every byte outside the unreserved set escaped.
fn file_url(path: &Path) -> String {
    let mut out = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// One profile slot, held under an exclusive lock for one conversion.
struct ProfileSlot {
    dir: PathBuf,
    _lock: File,
}

#[derive(Clone, Debug)]
pub struct Converter {
    pub soffice: PathBuf,
    pub cache: PathBuf,
    pub limit: Duration,
}

impl Converter {
    /// A converter for this system, or `None` without LibreOffice.
    pub fn detect() -> Option<Self> {
        Some(Self {
            soffice: find_soffice()?,
            cache: default_cache_dir()?,
            limit: TIME_LIMIT,
        })
    }

    /// Where the PDF for `path` as it is now lives in the cache.
    pub fn cached_pdf(&self, path: &Path) -> Result<PathBuf, String> {
        let canonical = fs::canonicalize(path).map_err(|e| e.to_string())?;
        let meta = fs::metadata(&canonical).map_err(|e| e.to_string())?;
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        let key = fnv(&[
            canonical.as_os_str().as_bytes(),
            &mtime.to_le_bytes(),
            &meta.len().to_le_bytes(),
        ]);
        Ok(self.cache.join(format!("{key:016x}.pdf")))
    }

    /// The PDF of `path`, from the cache or a fresh conversion. Gives up
    /// when `cancel` is set, `killer` fires or the time limit passes, and
    /// leaves no LibreOffice process behind in any case.
    pub fn convert(
        &self,
        path: &Path,
        cancel: &CancelToken,
        killer: &Killer,
    ) -> Result<PathBuf, String> {
        let deadline = Instant::now() + self.limit;
        let out = self.cached_pdf(path)?;
        if out.is_file() {
            if let Ok(f) = File::options().append(true).open(&out) {
                let _ = f.set_modified(SystemTime::now());
            }
            return Ok(out);
        }
        fs::create_dir_all(&self.cache).map_err(|e| e.to_string())?;
        let _running = Running::start();
        let slot = self.claim_profile(cancel, killer, deadline)?;
        let work = self.cache.join(format!(
            "work-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        fs::create_dir_all(&work).map_err(|e| e.to_string())?;
        let result = self.run(path, &slot, &work, cancel, killer, deadline);
        let result = result.and_then(|()| {
            let pdf = produced_pdf(&work).ok_or("it produced no PDF")?;
            let len = fs::metadata(&pdf).map_err(|e| e.to_string())?.len();
            if len > MAX_PDF_BYTES {
                return Err("the converted document is too large".to_string());
            }
            fs::rename(&pdf, &out).map_err(|e| e.to_string())?;
            Ok(out)
        });
        let _ = fs::remove_dir_all(&work);
        if result.is_err() && (cancel.is_canceled() || killer.killed()) {
            // A profile LibreOffice was killed in the middle of writing is
            // not trusted again.
            let _ = fs::remove_dir_all(&slot.dir);
        }
        evict(&self.cache, CACHE_CAP_BYTES);
        result
    }

    fn claim_profile(
        &self,
        cancel: &CancelToken,
        killer: &Killer,
        deadline: Instant,
    ) -> Result<ProfileSlot, String> {
        let dir = self.cache.join("profiles");
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        loop {
            for i in 0..PROFILE_SLOTS {
                let lock = File::options()
                    .create(true)
                    .truncate(false)
                    .write(true)
                    .open(dir.join(format!("slot{i}.lock")))
                    .map_err(|e| e.to_string())?;
                // SAFETY: flock on a descriptor this function owns.
                let got = unsafe {
                    libc::flock(
                        std::os::fd::AsRawFd::as_raw_fd(&lock),
                        libc::LOCK_EX | libc::LOCK_NB,
                    )
                } == 0;
                if got {
                    let slot = ProfileSlot {
                        dir: dir.join(format!("slot{i}")),
                        _lock: lock,
                    };
                    seed_profile(&slot.dir)?;
                    return Ok(slot);
                }
            }
            stop_reason(cancel, killer, deadline)?;
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Runs LibreOffice until it exits, restarting it once when it asks to
    /// after creating the profile.
    fn run(
        &self,
        path: &Path,
        slot: &ProfileSlot,
        work: &Path,
        cancel: &CancelToken,
        killer: &Killer,
        deadline: Instant,
    ) -> Result<(), String> {
        let worker = worker_for(&self.soffice);
        for _ in 0..3 {
            let mut profile_arg = OsString::from("-env:UserInstallation=");
            profile_arg.push(file_url(&slot.dir));
            let mut cmd = Command::new(&worker);
            cmd.arg(profile_arg)
                .args([
                    "--headless",
                    "--invisible",
                    "--norestore",
                    "--nologo",
                    "--nodefault",
                    "--nolockcheck",
                    "--convert-to",
                    "pdf",
                    "--outdir",
                ])
                .arg(work)
                .arg(path)
                .env_remove("DISPLAY")
                .env_remove("WAYLAND_DISPLAY")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .process_group(0);
            let parent = std::process::id() as libc::pid_t;
            // SAFETY: only async-signal-safe calls between fork and exec.
            unsafe {
                cmd.pre_exec(move || {
                    libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                    if libc::getppid() != parent {
                        libc::_exit(1);
                    }
                    Ok(())
                });
            }
            let mut child = cmd
                .spawn()
                .map_err(|e| format!("cannot start LibreOffice: {e}"))?;
            let pgid = child.id() as i32;
            if !killer.register(pgid) {
                kill_group(pgid);
            }
            let status = loop {
                if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                    break status;
                }
                if let Err(reason) = stop_reason(cancel, killer, deadline) {
                    kill_group(pgid);
                    let _ = child.wait();
                    killer.clear();
                    return Err(reason);
                }
                std::thread::sleep(POLL);
            };
            // Anything it left running in its group goes with it.
            kill_group(pgid);
            killer.clear();
            stop_reason(cancel, killer, deadline)?;
            if status.code() != Some(RESTART_STATUS) {
                return Ok(());
            }
        }
        Err("it kept asking to restart".to_string())
    }
}

fn stop_reason(cancel: &CancelToken, killer: &Killer, deadline: Instant) -> Result<(), String> {
    if cancel.is_canceled() || killer.killed() {
        Err("canceled".to_string())
    } else if Instant::now() >= deadline {
        Err(format!("it took longer than {} s", TIME_LIMIT.as_secs()))
    } else {
        Ok(())
    }
}

/// Writes the hardened settings into a profile that has none yet.
fn seed_profile(dir: &Path) -> Result<(), String> {
    let user = dir.join("user");
    let settings = user.join("registrymodifications.xcu");
    if settings.is_file() {
        return Ok(());
    }
    fs::create_dir_all(&user).map_err(|e| e.to_string())?;
    fs::write(settings, PROFILE_SETTINGS).map_err(|e| e.to_string())
}

fn produced_pdf(work: &Path) -> Option<PathBuf> {
    fs::read_dir(work)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "pdf") && p.is_file())
}

/// Deletes the oldest cached PDFs until the rest fit in `cap` bytes, and
/// work directories a crashed run left behind.
pub fn evict(cache: &Path, cap: u64) {
    let Ok(entries) = fs::read_dir(cache) else {
        return;
    };
    let now = SystemTime::now();
    let mut pdfs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let name = entry.file_name();
        if name.as_bytes().starts_with(b"work-") && meta.is_dir() {
            if now.duration_since(mtime).unwrap_or_default() > STALE_WORK {
                let _ = fs::remove_dir_all(&path);
            }
        } else if path.extension().is_some_and(|e| e == "pdf") && meta.is_file() {
            pdfs.push((mtime, meta.len(), path));
        }
    }
    let mut total: u64 = pdfs.iter().map(|(_, len, _)| len).sum();
    pdfs.sort();
    for (_, len, path) in pdfs {
        if total <= cap {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            total -= len;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::viewers::office::package::testing::{write, zip_of};
    use std::os::unix::fs::PermissionsExt;

    /// Processes whose group is `pgid`, or whose command line names `marker`.
    fn survivors(pgid: i32, marker: &str) -> Vec<String> {
        let mut out = Vec::new();
        for entry in fs::read_dir("/proc").unwrap().flatten() {
            let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() else {
                continue;
            };
            let stat = fs::read_to_string(entry.path().join("stat")).unwrap_or_default();
            // Fields after the parenthesised command: state ppid pgrp ...
            let after = stat.rsplit_once(')').map_or("", |(_, rest)| rest);
            let fields: Vec<&str> = after.split_whitespace().collect();
            let zombie = fields.first() == Some(&"Z");
            let pgrp = fields.get(2).and_then(|f| f.parse::<i32>().ok());
            let cmdline = fs::read(entry.path().join("cmdline")).unwrap_or_default();
            let named = !marker.is_empty()
                && String::from_utf8_lossy(&cmdline).contains(marker);
            if !zombie && (pgrp == Some(pgid) || named) {
                out.push(format!("{pid}: {}", String::from_utf8_lossy(&cmdline).replace('\0', " ")));
            }
        }
        out
    }

    /// Waits up to two seconds for every survivor to go.
    fn assert_all_gone(pgid: i32, marker: &str) {
        let start = Instant::now();
        loop {
            let left = survivors(pgid, marker);
            if left.is_empty() {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(2), "still running: {left:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// A stand-in launcher: `body` runs with `$out` set to the PDF it
    /// should write and `$dir` to its own directory.
    fn fake_soffice(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("soffice");
        let script = format!(
            "#!/bin/sh\ndir='{}'\nprev=''\nfor a; do [ \"$prev\" = --outdir ] && outdir=$a; prev=$a; last=$a; done\nname=$(basename \"$last\")\nout=\"$outdir/${{name%.*}}.pdf\"\necho run >> \"$dir/runs\"\n{body}\n",
            dir.display()
        );
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    const WRITES_PDF: &str = "printf '%%PDF-1.4 fake' > \"$out\"";
    /// Leaves a child of its own running, then waits forever.
    const HANGS: &str = "sleep 300 &\nsleep 300";

    fn converter(dir: &Path, soffice: PathBuf, limit: Duration) -> Converter {
        Converter {
            soffice,
            cache: dir.join("cache"),
            limit,
        }
    }

    fn runs(dir: &Path) -> usize {
        fs::read_to_string(dir.join("runs")).map_or(0, |s| s.lines().count())
    }

    #[test]
    fn a_conversion_is_cached_by_path_time_and_size() {
        let tools = tempfile::tempdir().unwrap();
        let c = converter(tools.path(), fake_soffice(tools.path(), WRITES_PDF), TIME_LIMIT);
        let (_d, doc) = write("a.docx", b"first");
        let none = CancelToken::default();
        let pdf = c.convert(&doc, &none, &Killer::default()).unwrap();
        assert_eq!(fs::read(&pdf).unwrap(), b"%PDF-1.4 fake");
        assert_eq!(pdf.parent(), Some(c.cache.as_path()));
        assert_eq!(c.convert(&doc, &none, &Killer::default()).unwrap(), pdf);
        assert_eq!(runs(tools.path()), 1, "the second request is a cache hit");
        fs::write(&doc, b"changed, longer").unwrap();
        let again = c.convert(&doc, &none, &Killer::default()).unwrap();
        assert_ne!(again, pdf);
        assert_eq!(runs(tools.path()), 2);
        let leftovers: Vec<_> = fs::read_dir(&c.cache)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("work-"))
            .collect();
        assert!(leftovers.is_empty(), "work directories are removed");
    }

    #[test]
    fn a_restart_request_after_creating_the_profile_is_honored() {
        let tools = tempfile::tempdir().unwrap();
        let body = format!("[ -f \"$dir/started\" ] || {{ touch \"$dir/started\"; exit {RESTART_STATUS}; }}\n{WRITES_PDF}");
        let c = converter(tools.path(), fake_soffice(tools.path(), &body), TIME_LIMIT);
        let (_d, doc) = write("a.odt", b"x");
        assert!(c.convert(&doc, &CancelToken::default(), &Killer::default()).is_ok());
        assert_eq!(runs(tools.path()), 2);
    }

    #[test]
    fn no_output_is_an_error() {
        let tools = tempfile::tempdir().unwrap();
        let c = converter(tools.path(), fake_soffice(tools.path(), "exit 0"), TIME_LIMIT);
        let (_d, doc) = write("a.rtf", b"x");
        let err = c.convert(&doc, &CancelToken::default(), &Killer::default()).unwrap_err();
        assert_eq!(err, "it produced no PDF");
    }

    /// Starts a conversion of a hanging launcher on a thread and returns it
    /// with the process group once it is running.
    fn start_hanging(
        c: Converter,
        cancel: CancelToken,
        killer: Killer,
    ) -> (std::thread::JoinHandle<Result<PathBuf, String>>, i32, tempfile::TempDir) {
        let (d, doc) = write("slow.docx", b"x");
        let k = killer.clone();
        let job = std::thread::spawn(move || c.convert(&doc, &cancel, &k));
        let start = Instant::now();
        let pgid = loop {
            if let Some(g) = killer.running_group() {
                break g;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "never started");
            std::thread::sleep(Duration::from_millis(5));
        };
        // Wait for the launcher to start its own child.
        while survivors(pgid, "").len() < 2 {
            assert!(start.elapsed() < Duration::from_secs(5), "{:?}", survivors(pgid, ""));
            std::thread::sleep(Duration::from_millis(5));
        }
        (job, pgid, d)
    }

    #[test]
    fn canceling_kills_the_whole_group() {
        let tools = tempfile::tempdir().unwrap();
        let c = converter(tools.path(), fake_soffice(tools.path(), HANGS), TIME_LIMIT);
        let cancel = CancelToken::default();
        let (job, pgid, _d) = start_hanging(c, cancel.clone(), Killer::default());
        let at = Instant::now();
        cancel.cancel();
        assert_eq!(job.join().unwrap().unwrap_err(), "canceled");
        assert!(at.elapsed() < Duration::from_secs(1));
        assert_all_gone(pgid, "");
    }

    #[test]
    fn dropping_the_view_kills_the_group_at_once() {
        // No converting thread: only the drop can kill this group.
        let mut child = Command::new("sh")
            .args(["-c", "sleep 300 & sleep 300"])
            .process_group(0)
            .spawn()
            .unwrap();
        let pgid = child.id() as i32;
        let view = KillOnDrop::default();
        assert!(view.0.register(pgid));
        std::thread::sleep(Duration::from_millis(100));
        assert!(survivors(pgid, "").len() >= 2);
        drop(view);
        // The drop alone must end it: nothing here waits out the sleeps.
        let start = Instant::now();
        while child.try_wait().unwrap().is_none() {
            assert!(start.elapsed() < Duration::from_secs(2), "the group outlived the view");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_all_gone(pgid, "");
    }

    #[test]
    fn a_kill_before_the_start_stops_the_conversion() {
        let tools = tempfile::tempdir().unwrap();
        let c = converter(tools.path(), fake_soffice(tools.path(), HANGS), TIME_LIMIT);
        let killer = Killer::default();
        killer.kill();
        let (_d, doc) = write("a.docx", b"x");
        let start = Instant::now();
        assert!(c.convert(&doc, &CancelToken::default(), &killer).is_err());
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn a_conversion_past_the_limit_is_killed() {
        let tools = tempfile::tempdir().unwrap();
        let c = converter(tools.path(), fake_soffice(tools.path(), HANGS), Duration::from_secs(2));
        let (job, pgid, _d) = start_hanging(c, CancelToken::default(), Killer::default());
        let err = job.join().unwrap().unwrap_err();
        assert!(err.contains("longer than"), "{err}");
        assert_all_gone(pgid, "");
    }

    #[test]
    fn eviction_drops_the_oldest_pdfs_first() {
        let dir = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        for (name, age) in [("old.pdf", 300), ("mid.pdf", 200), ("new.pdf", 100)] {
            let p = dir.path().join(name);
            fs::write(&p, vec![0u8; 1000]).unwrap();
            File::options()
                .append(true)
                .open(&p)
                .unwrap()
                .set_modified(now - Duration::from_secs(age))
                .unwrap();
        }
        fs::write(dir.path().join("keep.txt"), vec![0u8; 5000]).unwrap();
        evict(dir.path(), 2000);
        let mut left: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["keep.txt", "mid.pdf", "new.pdf"]);
    }

    #[test]
    fn profile_urls_escape_what_a_url_cannot_hold() {
        assert_eq!(
            file_url(Path::new("/home/a b/c%d/é")),
            "file:///home/a%20b/c%25d/%C3%A9"
        );
    }

    /// A one-paragraph DOCX that LibreOffice opens.
    fn real_docx(text: &str) -> Vec<u8> {
        let ct = r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
        let rels = r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
        let doc = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:body></w:document>"#
        );
        zip_of(&[
            ("[Content_Types].xml", ct.as_bytes()),
            ("_rels/.rels", rels.as_bytes()),
            ("word/document.xml", doc.as_bytes()),
        ])
    }

    /// The installed LibreOffice, or `None` after saying the test is
    /// skipped. LibreOffice is an optional runtime dependency.
    fn installed() -> Option<PathBuf> {
        let found = find_soffice();
        if found.is_none() {
            println!("skipped: soffice not installed");
        }
        found
    }

    #[cfg(feature = "pdf")]
    #[test]
    fn libreoffice_converts_a_docx_to_a_cached_pdf() {
        let Some(soffice) = installed() else { return };
        let dir = tempfile::tempdir().unwrap();
        let c = converter(dir.path(), soffice, TIME_LIMIT);
        let (_d, doc) = write("real.docx", &real_docx("Hello from a test"));
        let pdf = c.convert(&doc, &CancelToken::default(), &Killer::default()).unwrap();
        assert_eq!(crate::viewers::pdf::page_count(&pdf).unwrap(), 1);
        let start = Instant::now();
        assert_eq!(c.convert(&doc, &CancelToken::default(), &Killer::default()).unwrap(), pdf);
        assert!(start.elapsed() < Duration::from_millis(500), "a cache hit starts nothing");
        assert_all_gone(-1, &dir.path().to_string_lossy());
    }

    #[test]
    fn canceling_libreoffice_leaves_nothing_running() {
        let Some(soffice) = installed() else { return };
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().to_string_lossy().into_owned();
        for delay_ms in [0u64, 300, 900] {
            let c = converter(dir.path(), soffice.clone(), TIME_LIMIT);
            let (_d, doc) = write("real.docx", &real_docx(&format!("cancel after {delay_ms}")));
            let cancel = CancelToken::default();
            let killer = Killer::default();
            let (c2, k2) = (cancel.clone(), killer.clone());
            let job = std::thread::spawn(move || c.convert(&doc, &c2, &k2));
            let start = Instant::now();
            while killer.running_group().is_none() && start.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(2));
            }
            std::thread::sleep(Duration::from_millis(delay_ms));
            let pgid = killer.running_group();
            cancel.cancel();
            let result = job.join().unwrap();
            assert!(result.is_err() || delay_ms > 0, "cancel at 0 ms must stop it: {result:?}");
            assert_all_gone(pgid.unwrap_or(-1), &marker);
        }
    }
}
