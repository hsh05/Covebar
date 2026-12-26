//! HoverConvert as a Covebar add-on: converting files from File Explorer with Ctrl + a nudge of
//! the mouse. It is a separate .NET program (https://github.com/hsh05/HoverConvert), so it is
//! downloaded the first time it is turned on and then runs in the background with `--hosted`.
//!
//! We hold its standard input open: closing it (or Covebar quitting or crashing) stops
//! HoverConvert, and short commands go to it that way.

use crate::net;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use windows::core::HSTRING;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};

type Version = (u32, u32, u32);

const LATEST: &str = "https://api.github.com/repos/hsh05/HoverConvert/releases/latest";
const DOWNLOADS: &str = "https://github.com/hsh05/HoverConvert/releases/download/";
const EXE: &str = "HoverConvert.exe";
/// The first version with `--hosted`.
const MIN_VERSION: Version = (1, 4, 0);
/// Held by a running HoverConvert, standalone or ours.
const INSTANCE: &str = "Local\\HoverConvert-7f3c2a91-single-instance";
/// Exit code of a hosted start that found another copy running.
const ALREADY_RUNNING: i32 = 3;

#[derive(Serialize, Clone, Copy, PartialEq, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    #[default]
    Off,
    Downloading,
    Starting,
    Running,
    /// The standalone app is running, so ours waits.
    External,
    Error,
}

#[derive(Serialize, Clone, PartialEq, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub status: Status,
    /// Percent, while downloading.
    pub progress: Option<u8>,
    /// The downloaded version.
    pub version: Option<String>,
    /// A newer version that can be downloaded.
    pub update: Option<String>,
    pub message: Option<String>,
}

static APP: OnceLock<AppHandle> = OnceLock::new();
/// Where the program is kept, one folder per version.
static DIR: OnceLock<PathBuf> = OnceLock::new();
static STATE: Mutex<Option<State>> = Mutex::new(None);
/// Bumped whenever the add-on is switched, so what an earlier switch started knows to stop.
static RUN: AtomicU64 = AtomicU64::new(0);
static STDIN: Mutex<Option<ChildStdin>> = Mutex::new(None);

pub fn current() -> State {
    STATE.lock().unwrap().clone().unwrap_or_default()
}

fn change(f: impl FnOnce(&mut State)) {
    let mut g = STATE.lock().unwrap();
    let old = g.clone().unwrap_or_default();
    let mut new = old.clone();
    f(&mut new);
    if new != old {
        *g = Some(new.clone());
        if let Some(app) = APP.get() {
            let _ = app.emit("hoverconvert-changed", new);
        }
    }
}

/// Change the state only if `run` is still the current one.
fn report(run: u64, f: impl FnOnce(&mut State)) {
    if is_current(run) {
        change(f);
    }
}

fn is_current(run: u64) -> bool {
    RUN.load(Ordering::SeqCst) == run
}

pub fn start(app: AppHandle, dir: PathBuf, enabled: bool) {
    let _ = APP.set(app);
    let _ = DIR.set(dir);
    if enabled {
        set_enabled(true);
    }
    std::thread::spawn(|| loop {
        std::thread::sleep(Duration::from_secs(60));
        look_for_update();
        std::thread::sleep(Duration::from_secs(12 * 3600));
    });
}

/// Turn it on (downloading it if needed) or off. Also used to try again after an error.
pub fn set_enabled(on: bool) {
    let run = RUN.fetch_add(1, Ordering::SeqCst) + 1;
    *STDIN.lock().unwrap() = None;
    if !on {
        change(|s| *s = State::default());
        return;
    }
    std::thread::spawn(move || {
        let found = installed().map(Ok).unwrap_or_else(|| download(run));
        if let Err(e) = found.and_then(|f| supervise(run, f, None)) {
            fail(run, e);
        }
    });
}

/// Download the newest version and switch to it. If that fails, carry on with the one we have.
pub fn update() {
    let run = RUN.fetch_add(1, Ordering::SeqCst) + 1;
    std::thread::spawn(move || {
        let (found, note) = match download(run) {
            Ok(f) => (Ok(f), None),
            Err(e) => (installed().ok_or_else(|| e.clone()), Some(e)),
        };
        if !is_current(run) {
            return;
        }
        *STDIN.lock().unwrap() = None; // stops the running one
        if let Err(e) = found.and_then(|f| supervise(run, f, note)) {
            fail(run, e);
        }
    });
}

fn fail(run: u64, e: String) {
    if is_current(run) {
        crate::dlog!("hoverconvert: {e}");
        *STDIN.lock().unwrap() = None;
        report(run, |s| {
            s.status = Status::Error;
            s.progress = None;
            s.message = Some(e);
        });
    }
}

/// "howto", "tools" or "licenses": things HoverConvert shows by itself.
pub fn command(what: &str) {
    if !matches!(what, "howto" | "tools" | "licenses") {
        return;
    }
    if let Some(i) = STDIN.lock().unwrap().as_mut() {
        if let Err(e) = i.write_all(format!("{what}\n").as_bytes()).and_then(|_| i.flush()) {
            crate::dlog!("hoverconvert {what}: {e}");
        }
    }
}

// ---------------------------------------------------------------- running it

/// Another copy is running.
fn instance_running() -> bool {
    unsafe {
        match OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &HSTRING::from(INSTANCE)) {
            Ok(h) => {
                let _ = CloseHandle(h);
                true
            }
            Err(_) => false,
        }
    }
}

/// Keep HoverConvert running for as long as `run` is current. `note` is shown meanwhile.
fn supervise(run: u64, (version, exe): (Version, PathBuf), note: Option<String>) -> Result<(), String> {
    report(run, |s| {
        // A note means the update failed, so it is still there to be had.
        let update = note.as_ref().and(s.update.take());
        *s = State { status: Status::Starting, version: Some(show(version)), update, message: note, progress: None }
    });

    let mut crashes: Vec<Instant> = Vec::new();
    while is_current(run) {
        // Wait for another copy to go. One we just stopped needs a moment, so don't mention it at once.
        let since = Instant::now();
        while instance_running() {
            if since.elapsed() > Duration::from_secs(3) {
                report(run, |s| s.status = Status::External);
            }
            std::thread::sleep(Duration::from_millis(500));
            if !is_current(run) {
                return Ok(());
            }
        }

        let mut child = Command::new(&exe)
            .arg("--hosted")
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| format!("HoverConvert couldn't be started: {e}"))?;
        {
            // Under the lock, so a switch in this very moment either sees the pipe or stops us here.
            let mut g = STDIN.lock().unwrap();
            let pipe = child.stdin.take();
            if !is_current(run) {
                return Ok(()); // dropping the pipe stops it
            }
            *g = pipe;
        }
        report(run, |s| s.status = Status::Running);
        let code = child.wait().map_err(|e| e.to_string())?.code();
        if !is_current(run) {
            return Ok(());
        }
        *STDIN.lock().unwrap() = None;
        if code == Some(ALREADY_RUNNING) {
            continue;
        }
        crate::dlog!("hoverconvert: exited by itself with {code:?}");
        crashes.retain(|t| t.elapsed() < Duration::from_secs(120));
        crashes.push(Instant::now());
        if crashes.len() >= 3 {
            return Err("HoverConvert keeps closing by itself. Its log folder may say why.".into());
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    Ok(())
}

// ---------------------------------------------------------------- getting it

fn parse_version(s: &str) -> Option<Version> {
    let mut p = s.trim().trim_start_matches('v').split('.').map(|n| n.parse::<u32>().ok());
    let v = (p.next()??, p.next()??, p.next()??);
    p.next().is_none().then_some(v)
}

fn show((a, b, c): Version) -> String {
    format!("{a}.{b}.{c}")
}

/// The newest downloaded version.
fn installed() -> Option<(Version, PathBuf)> {
    // To try a build of HoverConvert that isn't released yet.
    if cfg!(debug_assertions) {
        if let Some(p) = std::env::var_os("COVEBAR_HOVERCONVERT_EXE") {
            return Some((MIN_VERSION, p.into()));
        }
    }
    newest_in(DIR.get()?)
}

fn newest_in(dir: &Path) -> Option<(Version, PathBuf)> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| Some((parse_version(e.file_name().to_str()?)?, e.path().join(EXE))))
        .filter(|(v, exe)| *v >= MIN_VERSION && exe.is_file())
        .max()
}

#[derive(Debug, PartialEq)]
struct Release {
    version: Version,
    url: String,
    size: u64,
    sha256: String,
}

/// Read GitHub's description of the latest release.
fn parse_release(v: &serde_json::Value) -> Result<Release, String> {
    let bad = || "The HoverConvert release on GitHub couldn't be read.".to_string();
    let version = v["tag_name"].as_str().and_then(parse_version).ok_or_else(bad)?;
    if version < MIN_VERSION {
        return Err(format!(
            "The newest HoverConvert release is {}, but Covebar needs {} or later.",
            show(version),
            show(MIN_VERSION)
        ));
    }
    let asset = v["assets"].as_array().and_then(|a| a.iter().find(|a| a["name"] == EXE)).ok_or_else(bad)?;
    let url = asset["browser_download_url"].as_str().filter(|u| u.starts_with(DOWNLOADS)).ok_or_else(bad)?;
    let sha256 = asset["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).filter(|d| d.len() == 64).ok_or_else(bad)?;
    Ok(Release {
        version,
        url: url.into(),
        size: asset["size"].as_u64().filter(|s| *s > 0).ok_or_else(bad)?,
        sha256: sha256.to_ascii_lowercase(),
    })
}

fn latest() -> Result<Release, String> {
    let (status, v) = net::get_json(LATEST, &[("Accept", "application/vnd.github+json")])
        .map_err(|e| format!("GitHub couldn't be reached: {e}"))?;
    match status {
        200 => parse_release(&v),
        403 | 429 => Err("GitHub is limiting requests from this network. Try again in an hour.".into()),
        _ => Err(format!("GitHub answered with HTTP {status}.")),
    }
}

/// Download the latest release and check it against the checksum GitHub lists for it.
fn download(run: u64) -> Result<(Version, PathBuf), String> {
    report(run, |s| {
        s.status = Status::Downloading;
        s.progress = None;
        s.message = None;
    });
    let r = latest()?;
    let root = DIR.get().ok_or("no folder for add-ons")?;
    let dir = root.join(show(r.version));
    let exe = dir.join(EXE);
    // Unique per run, so a cancelled download that hasn't noticed yet can't get in the way.
    let part = dir.join(format!("{EXE}.{run}.part"));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    for old in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        if old.path().extension().is_some_and(|x| x == "part") {
            let _ = std::fs::remove_file(old.path()); // left by a crash
        }
    }
    crate::dlog!("hoverconvert: downloading {}", show(r.version));
    let done = fetch(run, &r, &part).and_then(|_| std::fs::rename(&part, &exe).map_err(|e| e.to_string()));
    if let Err(e) = done {
        let _ = std::fs::remove_file(&part);
        return Err(format!("The download failed: {e}"));
    }
    remove_others(root, r.version);
    Ok((r.version, exe))
}

fn fetch(run: u64, r: &Release, to: &Path) -> Result<(), String> {
    let mut file = std::fs::File::create(to).map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    let mut got = 0u64;
    let status = net::stream(&r.url, &[], 30_000, |chunk| {
        if !is_current(run) {
            return Err("cancelled".into());
        }
        got += chunk.len() as u64;
        if got > r.size {
            return Err("the file is larger than expected".into());
        }
        hash.update(chunk);
        file.write_all(chunk).map_err(|e| e.to_string())?;
        report(run, |s| s.progress = Some((got * 100 / r.size) as u8));
        Ok(())
    })?;
    if status != 200 {
        return Err(format!("HTTP {status}"));
    }
    if hex(&hash.finalize()) != r.sha256 {
        return Err("the file doesn't match its checksum".into());
    }
    file.sync_all().map_err(|e| e.to_string())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Delete older versions. One that is still finishing a conversion stays until next time.
fn remove_others(root: &Path, keep: Version) {
    for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
        if e.file_name().to_str().and_then(parse_version).is_some_and(|v| v != keep) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

fn look_for_update() {
    if matches!(current().status, Status::Running | Status::External) {
        if let Err(e) = check() {
            crate::dlog!("hoverconvert: update check: {e}");
        }
    }
}

/// Look for a version newer than the downloaded one, and offer it in the state.
pub fn check() -> Result<Option<String>, String> {
    let run = RUN.load(Ordering::SeqCst);
    let (have, _) = installed().ok_or("HoverConvert isn't downloaded yet.")?;
    let version = latest()?.version;
    let newer = (version > have).then(|| show(version));
    report(run, |s| s.update = newer.clone());
    Ok(newer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn release(tag: &str) -> serde_json::Value {
        json!({ "tag_name": tag, "assets": [
            { "name": "THIRD-PARTY-NOTICES.txt" },
            { "name": EXE, "size": 5, "digest": format!("sha256:{}", "AB".repeat(32)),
              "browser_download_url": format!("{DOWNLOADS}{tag}/{EXE}") },
        ]})
    }

    #[test]
    fn versions() {
        assert_eq!(parse_version("v1.4.0"), Some((1, 4, 0)));
        assert_eq!(parse_version("1.10.2"), Some((1, 10, 2)));
        assert_eq!(parse_version("1.4"), None);
        assert_eq!(parse_version("1.4.0.1"), None);
        assert_eq!(parse_version("v1.4.0-beta"), None);
    }

    #[test]
    fn reads_a_release() {
        let r = parse_release(&release("v1.4.1")).unwrap();
        assert_eq!((r.version, r.size), ((1, 4, 1), 5));
        assert_eq!(r.sha256, "ab".repeat(32));
    }

    #[test]
    fn refuses_a_release_it_cannot_run_or_verify() {
        assert!(parse_release(&release("v1.3.0")).unwrap_err().contains("1.4.0 or later"));
        for (field, value) in [("digest", json!(null)), ("browser_download_url", json!("https://example.com/x.exe")), ("name", json!("Other.exe"))] {
            let mut v = release("v1.4.0");
            v["assets"][1][field] = value;
            assert!(parse_release(&v).is_err(), "{field}");
        }
    }

    #[test]
    fn finds_and_cleans_up_versions() {
        let root = std::env::temp_dir().join(format!("covebar-hc-test-{}", std::process::id()));
        for v in ["1.3.0", "1.4.0", "1.10.0", "notes"] {
            std::fs::create_dir_all(root.join(v)).unwrap();
            std::fs::write(root.join(v).join(EXE), b"x").unwrap();
        }
        std::fs::create_dir_all(root.join("2.0.0")).unwrap(); // a download that never finished
        assert_eq!(newest_in(&root).map(|f| f.0), Some((1, 10, 0)));
        remove_others(&root, (1, 10, 0));
        assert!(!root.join("1.4.0").exists() && root.join("1.10.0").exists() && root.join("notes").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
