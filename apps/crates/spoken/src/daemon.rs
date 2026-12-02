// Copyright (C) 2026 Paul Lambert
// SPDX-License-Identifier: GPL-3.0-or-later OR LicenseRef-Commercial
//! The background player (`spoken --daemon`): owns the library index, the
//! listening state and the audio engine, and answers the control socket.
//! It keeps playing when the UI exits (Home, the clock), like MPD does for
//! Music. While it plays, MPD is paused and its output disabled; when it
//! pauses the output is enabled again and MPD stays paused. Starting music
//! in the Music app makes the spoken player pause and step aside.

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::engine::{self, Cmd, Engine, SinkFactory};
use crate::library::{self, Item};
use crate::proto::{LibraryView, Req, SleepMode, Status, StorageInfo, SLEEP_CYCLE};
use crate::state::{self, smart_rewind_ms, Settings, Store};

pub const JUMP_UNDO_MS: u64 = 60_000;
pub const BACK_TO_SHOW: Duration = Duration::from_secs(15);
const FADE: Duration = Duration::from_secs(10);
const AUTOSAVE: Duration = Duration::from_secs(30);

/// MPD hand-off. `Off` in tests and the simulator without MPD.
pub trait MpdControl: Send {
    fn acquire(&mut self);
    /// Re-enable MPD's output, MPD stays paused.
    fn release(&mut self);
    /// MPD is playing music (someone started it): spoken should step aside.
    fn music_started(&mut self) -> bool;
}

pub struct RealMpd {
    held: Option<zpod_music_core::MpdExclusive>,
}

impl RealMpd {
    pub fn new() -> Self {
        RealMpd { held: None }
    }
}

impl MpdControl for RealMpd {
    fn acquire(&mut self) {
        if self.held.is_none() {
            self.held = Some(zpod_music_core::MpdExclusive::acquire());
        }
    }
    fn release(&mut self) {
        if let Some(h) = self.held.take() {
            h.release();
        }
    }
    fn music_started(&mut self) -> bool {
        if self.held.is_none() {
            return false;
        }
        let Ok(mut c) = zpod_mpd::Client::connect_default() else { return false };
        let playing = c.status().map(|s| s.state == "play").unwrap_or(false);
        if playing {
            // give the DAC back without pausing the music that was just started
            let _ = c.simple("enableoutput 0");
            self.held = None;
        }
        playing
    }
}

pub struct NoMpd;
impl MpdControl for NoMpd {
    fn acquire(&mut self) {}
    fn release(&mut self) {}
    fn music_started(&mut self) -> bool {
        false
    }
}

pub struct Player {
    pub root: PathBuf,
    sdir: PathBuf,
    pub items: Vec<Item>,
    by_id: HashMap<String, usize>,
    pub store: Store,
    dur_cache: BTreeMap<String, u64>,
    engine: Engine,
    mpd: Box<dyn MpdControl>,
    cur: Option<usize>,
    pub playing: bool,
    pos: u64,
    speed: f32,
    sleep: SleepMode,
    sleep_deadline: Option<Instant>,
    back_to: Option<(u64, Instant)>,
    paused_at: Option<Instant>,
    last_save: Instant,
    last_mpd_check: Instant,
    version: u64,
    root_sig: u64,
    last_root_check: Instant,
    error: String,
}

fn civil_date(unix: u64) -> String {
    // days since 1970-01-01 -> y-m-d (UTC), H. Hinnant's algorithm
    let z = (unix / 86400) as i64 + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}-{:02}-{:02}", if m <= 2 { y + 1 } else { y }, m, d)
}

/// Cheap change signature of the library folders (root and creator folders).
fn root_signature(root: &Path) -> u64 {
    let mt = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0);
    let mut sig = mt(root);
    if let Ok(rd) = std::fs::read_dir(root) {
        for e in rd.flatten() {
            if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                sig = sig.wrapping_mul(31).wrapping_add(mt(&e.path()));
            }
        }
    }
    sig
}

fn statvfs(p: &Path) -> (u64, u64) {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) else { return (0, 0) };
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: valid C string and out-pointer.
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return (0, 0);
    }
    let f = s.f_frsize as u64;
    (s.f_blocks as u64 * f, s.f_bavail as u64 * f)
}

fn dir_size(p: &Path) -> (u64, usize) {
    let mut n = 0;
    let mut files = 0;
    if let Ok(rd) = std::fs::read_dir(p) {
        for e in rd.flatten() {
            let Ok(md) = e.metadata() else { continue };
            if md.is_dir() {
                let (b, f) = dir_size(&e.path());
                n += b;
                files += f;
            } else {
                n += md.len();
                files += 1;
            }
        }
    }
    (n, files)
}

impl Player {
    pub fn new(root: PathBuf, sdir: PathBuf, sinks: SinkFactory, mpd: Box<dyn MpdControl>) -> Player {
        let store = Store::open(&sdir);
        let dur_cache = std::fs::read(sdir.join("durations.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let mut p = Player {
            root,
            sdir,
            items: Vec::new(),
            by_id: HashMap::new(),
            store,
            dur_cache,
            engine: Engine::start(sinks),
            mpd,
            cur: None,
            playing: false,
            pos: 0,
            speed: 1.0,
            sleep: SleepMode::Off,
            sleep_deadline: None,
            back_to: None,
            paused_at: None,
            last_save: Instant::now(),
            last_mpd_check: Instant::now(),
            version: 1,
            root_sig: 0,
            last_root_check: Instant::now(),
            error: String::new(),
        };
        p.rescan();
        // load (paused) the book that was in the player
        let cur = p.store.s.current.clone();
        if let Some(&i) = p.by_id.get(&cur) {
            p.load(i, None, false);
        }
        p.apply_gain();
        p
    }

    pub fn rescan(&mut self) {
        let _ = std::fs::create_dir_all(&self.root);
        let cur_id = self.cur.map(|i| self.items[i].id.clone());
        let mut cache = std::mem::take(&mut self.dur_cache);
        self.items = library::scan(&self.root, &mut cache, &mut |p| engine::probe_duration(p));
        self.dur_cache = cache;
        let _ = state::atomic_write(&self.sdir.join("durations.json"), &serde_json::to_vec(&self.dur_cache).unwrap_or_default());
        self.by_id = self.items.iter().enumerate().map(|(i, it)| (it.id.clone(), i)).collect();
        self.cur = cur_id.and_then(|id| self.by_id.get(&id).copied());
        if self.cur.is_none() && (self.playing || self.engine.shared.playing.load(Ordering::Relaxed)) {
            self.engine.send(Cmd::Unload);
            self.playing = false;
            self.mpd.release();
        }
        self.root_sig = root_signature(&self.root);
        self.version += 1;
    }

    fn item(&self) -> Option<&Item> {
        self.cur.map(|i| &self.items[i])
    }

    fn apply_gain(&mut self) {
        let vol = self.store.s.settings.volume.min(100) as f32 / 100.0;
        let fade = match (self.sleep, self.sleep_deadline) {
            (SleepMode::Minutes { .. }, Some(d)) => {
                let left = d.saturating_duration_since(Instant::now());
                (left.as_secs_f32() / FADE.as_secs_f32()).min(1.0)
            }
            _ => 1.0,
        };
        self.engine.send(Cmd::Gain(vol * fade));
    }

    fn save(&mut self) {
        if let Some(it) = self.item() {
            let id = it.id.clone();
            let fin = self.store.item(&id).finished;
            self.store.set_pos(&id, self.pos, Some(self.speed), fin);
        }
        self.last_save = Instant::now();
    }

    /// Load item `i` at `pos` (None = its resume point) and maybe play.
    fn load(&mut self, i: usize, pos: Option<u64>, play: bool) {
        let it = self.items[i].clone();
        let st = self.store.item(&it.id);
        let mut start = match pos {
            Some(p) => p,
            None if st.finished || !it.resume => 0,
            None => {
                let rw = if self.store.s.settings.smart_rewind && st.last_played > 0 && play {
                    smart_rewind_ms(state::now().saturating_sub(st.last_played))
                } else {
                    0
                };
                st.pos_ms.saturating_sub(rw)
            }
        };
        if start >= it.duration_ms {
            start = 0;
        }
        self.speed = st.speed.or(it.default_speed).unwrap_or(self.store.s.settings.default_speed).clamp(0.5, 3.0);
        let files = it.files.iter().map(|f| it.path(&self.root).join(&f.rel)).collect();
        let durs = it.files.iter().map(|f| f.dur_ms).collect();
        if play {
            self.mpd.acquire();
        }
        self.engine.send(Cmd::Load { files, durs, pos_ms: start, speed: self.speed, play });
        // report the new place at once (the audio thread catches up)
        self.engine.shared.pos_ms.store(start, Ordering::Relaxed);
        self.engine.shared.ended.store(false, Ordering::Relaxed);
        self.cur = Some(i);
        self.pos = start;
        self.playing = play;
        self.back_to = None;
        self.paused_at = if play { None } else { Some(Instant::now()) };
        self.error.clear();
        self.store.set_current(&it.id);
        if play {
            // "Play again" clears finished
            self.store.set_pos(&it.id, start, Some(self.speed), false);
            self.version += 1;
        }
    }

    fn pause(&mut self) {
        if !self.playing {
            return;
        }
        self.engine.send(Cmd::Pause);
        std::thread::sleep(Duration::from_millis(20));
        self.pos = self.engine.pos();
        self.playing = false;
        self.paused_at = Some(Instant::now());
        self.mpd.release();
        self.save();
        self.version += 1;
    }

    fn resume(&mut self) {
        let Some(it) = self.item().cloned() else { return };
        if it.duration_ms > 0 && self.pos + 500 >= it.duration_ms {
            self.load(self.cur.unwrap(), Some(0), true);
            return;
        }
        let rw = match self.paused_at {
            Some(t) if self.store.s.settings.smart_rewind => smart_rewind_ms(t.elapsed().as_secs()),
            _ => 0,
        };
        self.pos = self.pos.saturating_sub(rw);
        self.mpd.acquire();
        self.engine.send(Cmd::Seek(self.pos));
        self.engine.send(Cmd::Play);
        self.playing = true;
        self.paused_at = None;
        self.error.clear();
        if self.store.item(&it.id).finished {
            self.store.set_pos(&it.id, self.pos, Some(self.speed), false);
        }
        self.version += 1;
    }

    fn seek(&mut self, to: u64) {
        let Some(it) = self.item() else { return };
        let to = to.min(it.duration_ms.saturating_sub(1000));
        if to.abs_diff(self.pos) > JUMP_UNDO_MS {
            self.back_to = Some((self.pos, Instant::now()));
        }
        self.pos = to;
        self.engine.send(Cmd::Seek(to));
        // the audio thread updates it too; until then report the target
        self.engine.shared.pos_ms.store(to, Ordering::Relaxed);
        self.save();
    }

    fn cur_pos(&self) -> u64 {
        if self.playing {
            self.engine.pos()
        } else {
            self.pos
        }
    }

    pub fn handle(&mut self, r: Req) -> Value {
        if self.playing {
            self.pos = self.engine.pos();
        }
        match r {
            Req::Status => return json!(self.status()),
            Req::Library => return json!(self.library()),
            Req::Storage => return json!(self.storage()),
            Req::Play { item_id, pos_ms } => {
                let Some(&i) = self.by_id.get(&item_id) else { return json!({"ok": false, "error": "no such item"}) };
                if !self.items[i].problem.is_empty() {
                    return json!({"ok": false, "error": self.items[i].problem});
                }
                if self.cur == Some(i) && pos_ms.is_none() && self.playing {
                    // already playing it
                } else if self.cur == Some(i) && pos_ms.is_none() && !self.store.item(&item_id).finished && self.items[i].resume {
                    self.resume();
                } else {
                    if self.playing {
                        self.pause();
                    }
                    self.load(i, pos_ms, true);
                }
            }
            Req::Toggle => {
                if self.playing {
                    self.pause();
                } else if self.cur.is_some() {
                    self.resume();
                }
            }
            Req::Pause => self.pause(),
            Req::Stop => {
                self.pause();
                self.engine.send(Cmd::Unload);
                self.cur = None;
                self.version += 1;
            }
            Req::Seek { pos_ms } => self.seek(pos_ms),
            Req::Skip { delta_ms } => {
                let to = (self.pos as i64 + delta_ms).max(0) as u64;
                // a skip is not a jump: keep the undo for real jumps
                let keep = self.back_to;
                self.seek(to);
                if delta_ms.unsigned_abs() <= 60_000 {
                    self.back_to = keep;
                }
            }
            Req::Chapter { delta } => {
                if let Some(it) = self.item() {
                    let c = it.chapter_at(self.pos);
                    let start = it.chapters.get(c).map(|c| c.start_ms).unwrap_or(0);
                    let target = if delta < 0 && self.pos > start + 3000 {
                        start
                    } else {
                        let n = (c as i64 + delta as i64).clamp(0, it.chapters.len() as i64 - 1) as usize;
                        it.chapters.get(n).map(|c| c.start_ms).unwrap_or(0)
                    };
                    self.seek(target);
                }
            }
            Req::Speed { speed } => self.set_speed(speed),
            Req::SpeedStep { delta } => self.set_speed(self.speed + delta),
            Req::Sleep { mode } => self.set_sleep(mode),
            Req::SleepCycle => {
                let i = SLEEP_CYCLE.iter().position(|m| *m == self.sleep).unwrap_or(0);
                self.set_sleep(SLEEP_CYCLE[(i + 1) % SLEEP_CYCLE.len()]);
            }
            Req::SleepExtend => {
                if let SleepMode::Minutes { min } = self.sleep {
                    self.sleep_deadline = Some(Instant::now() + Duration::from_secs(min as u64 * 60));
                    self.apply_gain();
                }
            }
            Req::BackTo => {
                if let Some((p, t)) = self.back_to {
                    if t.elapsed() < BACK_TO_SHOW {
                        let from = self.pos;
                        self.pos = p;
                        self.engine.send(Cmd::Seek(p));
                        self.engine.shared.pos_ms.store(p, Ordering::Relaxed);
                        self.back_to = Some((from, Instant::now()));
                        self.save();
                    }
                }
            }
            Req::Bookmark { note } => {
                let Some(id) = self.item().map(|i| i.id.clone()) else { return json!({"ok": false, "error": "nothing playing"}) };
                let b = self.store.add_bookmark(&id, self.cur_pos(), &note);
                self.version += 1;
                return json!({"ok": true, "bookmark": b});
            }
            Req::BookmarkDel { id } => {
                self.store.del_bookmark(&id);
                self.version += 1;
            }
            Req::Finished { item_id, finished } => {
                let st = self.store.item(&item_id);
                if self.item().is_some_and(|i| i.id == item_id) {
                    if finished {
                        self.pause();
                    }
                    let p = if finished { self.pos } else { 0 };
                    self.pos = p;
                    self.store.set_pos(&item_id, p, Some(self.speed), finished);
                } else {
                    self.store.set_pos(&item_id, if finished { st.pos_ms } else { 0 }, st.speed, finished);
                }
                self.version += 1;
            }
            Req::Remove { item_id } => return self.remove(&item_id),
            Req::EmptyTrash => {
                let t = self.root.join(".trash");
                let (b, _) = dir_size(&t);
                let r = std::fs::remove_dir_all(&t);
                self.local_change(json!({"op": "trash_emptied", "bytes": b}));
                self.version += 1;
                if let Err(e) = r {
                    if e.kind() != std::io::ErrorKind::NotFound {
                        return json!({"ok": false, "error": e.to_string()});
                    }
                }
            }
            Req::Rescan => self.rescan(),
            Req::Settings { settings } => {
                let s = Settings { volume: settings.volume.min(100), skip_back_s: settings.skip_back_s.clamp(5, 120), skip_fwd_s: settings.skip_fwd_s.clamp(5, 300), ..settings };
                self.store.set_settings(s);
                self.apply_gain();
                self.version += 1;
            }
        }
        json!({"ok": true, "status": self.status()})
    }

    fn set_speed(&mut self, s: f32) {
        let s = ((s.clamp(0.5, 3.0) * 20.0).round() / 20.0).clamp(0.5, 3.0);
        self.speed = s;
        self.engine.send(Cmd::Speed(s));
        self.save();
    }

    fn set_sleep(&mut self, m: SleepMode) {
        self.sleep = m;
        self.sleep_deadline = match m {
            SleepMode::Minutes { min } => Some(Instant::now() + Duration::from_secs(min as u64 * 60)),
            _ => None,
        };
        self.apply_gain();
    }

    fn local_change(&self, mut v: Value) {
        v["t"] = json!(state::now());
        v["device"] = json!(self.store.s.device);
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(self.sdir.join("local-changes.jsonl")) {
            let _ = writeln!(f, "{v}");
        }
    }

    /// Move the item folder to `<root>/.trash/<date>/` (not a delete).
    fn remove(&mut self, item_id: &str) -> Value {
        let Some(&i) = self.by_id.get(item_id) else { return json!({"ok": false, "error": "no such item"}) };
        if self.cur == Some(i) {
            self.pause();
            self.engine.send(Cmd::Unload);
            self.cur = None;
        }
        let it = self.items[i].clone();
        let src = it.path(&self.root);
        let day = self.root.join(".trash").join(civil_date(state::now()));
        if let Err(e) = std::fs::create_dir_all(&day) {
            return json!({"ok": false, "error": format!("trash: {e}")});
        }
        let base = it.dir.replace('/', " - ");
        let mut dst = day.join(&base);
        let mut n = 2;
        while dst.exists() {
            dst = day.join(format!("{base} ({n})"));
            n += 1;
        }
        if let Err(e) = std::fs::rename(&src, &dst) {
            return json!({"ok": false, "error": format!("move to trash: {e}")});
        }
        // drop an empty creator folder
        if let Some(parent) = src.parent() {
            if parent != self.root {
                let _ = std::fs::remove_dir(parent);
            }
        }
        // for T-Base's sync: it turns this into a copy-register `remove`
        let files_tsv_sha = std::fs::read_to_string(dst.join("item.yaml")).ok().and_then(|t| crate::meta::parse_yaml(&t).str("sha256_of_files_tsv").map(String::from)).unwrap_or_default();
        self.local_change(json!({"op": "trashed", "item_id": it.id, "library": "zpod-spoken", "sha256_of_files_tsv": files_tsv_sha, "dir": it.dir, "trash": dst.strip_prefix(&self.root).map(|p| p.to_string_lossy().to_string()).unwrap_or_default(), "bytes": it.bytes}));
        self.rescan();
        json!({"ok": true})
    }

    pub fn status(&self) -> Status {
        let mut st = Status {
            state: if self.cur.is_none() { "stopped" } else if self.playing { "playing" } else { "paused" }.into(),
            speed: self.speed,
            volume: self.store.s.settings.volume,
            sleep: self.sleep,
            version: self.version,
            error: self.error.clone(),
            ..Default::default()
        };
        if let Some(d) = self.sleep_deadline {
            st.sleep_left_s = d.saturating_duration_since(Instant::now()).as_secs();
        }
        if let Some(it) = self.item() {
            let pos = self.cur_pos();
            st.item_id = it.id.clone();
            st.title = it.title.clone();
            st.creator = it.creator.clone();
            st.pos_ms = pos;
            st.dur_ms = it.duration_ms;
            st.chapters = it.chapters.len();
            let c = it.chapter_at(pos);
            st.chapter = c;
            if let Some(ch) = it.chapters.get(c) {
                st.chapter_title = ch.title.clone();
                st.chapter_start_ms = ch.start_ms;
                st.chapter_end_ms = ch.end_ms;
            }
        }
        if let Some((p, t)) = self.back_to {
            if t.elapsed() < BACK_TO_SHOW {
                st.back_to_ms = Some(p);
            }
        }
        st
    }

    pub fn library(&self) -> LibraryView {
        LibraryView {
            root: self.root.display().to_string(),
            items: self.items.clone(),
            states: self.store.s.items.clone(),
            bookmarks: self.store.s.bookmarks.clone(),
            settings: self.store.s.settings.clone(),
            current: self.store.s.current.clone(),
            version: self.version,
        }
    }

    pub fn storage(&self) -> StorageInfo {
        let probe = if self.root.exists() { self.root.clone() } else { self.root.parent().unwrap_or(Path::new("/")).to_path_buf() };
        let (total, free) = statvfs(&probe);
        let trash = self.root.join(".trash");
        let (trash_bytes, _) = dir_size(&trash);
        let trash_items = std::fs::read_dir(&trash).map(|rd| rd.flatten().map(|d| std::fs::read_dir(d.path()).map(|r| r.count()).unwrap_or(0)).sum()).unwrap_or(0);
        StorageInfo {
            root: self.root.display().to_string(),
            total,
            free,
            spoken_bytes: self.items.iter().map(|i| i.bytes).sum(),
            items: self.items.len(),
            trash_bytes,
            trash_items,
        }
    }

    /// Timers: position, end of book, sleep, autosave, library changes.
    pub fn tick(&mut self) {
        if self.playing {
            self.pos = self.engine.pos();
            let sh = self.engine.shared.clone();
            if let Some(e) = sh.error.lock().unwrap().clone() {
                self.error = e;
            }
            if sh.ended.load(Ordering::Relaxed) {
                // the book ended
                self.playing = false;
                self.mpd.release();
                if let Some(id) = self.item().map(|i| i.id.clone()) {
                    let d = self.item().map(|i| i.duration_ms).unwrap_or(0);
                    self.pos = d;
                    self.store.set_pos(&id, d, Some(self.speed), true);
                }
                self.sleep = SleepMode::Off;
                self.sleep_deadline = None;
                self.version += 1;
            } else if !sh.playing.load(Ordering::Relaxed) {
                // the engine stopped on an error
                self.playing = false;
                self.mpd.release();
                self.save();
                self.version += 1;
            }
        }
        if self.playing {
            match self.sleep {
                SleepMode::Minutes { .. } => {
                    if let Some(d) = self.sleep_deadline {
                        if Instant::now() >= d {
                            self.pause();
                            self.sleep = SleepMode::Off;
                            self.sleep_deadline = None;
                            self.apply_gain();
                        } else if d.saturating_duration_since(Instant::now()) < FADE + Duration::from_millis(500) {
                            self.apply_gain();
                        }
                    }
                }
                SleepMode::EndOfChapter => {
                    let end = self.item().map(|it| it.chapters.get(it.chapter_at(self.pos)).map(|c| c.end_ms).unwrap_or(0)).unwrap_or(0);
                    let dur = self.item().map(|i| i.duration_ms).unwrap_or(0);
                    if end > 0 && end < dur && self.pos + 400 >= end {
                        self.pause();
                        self.pos = end;
                        self.engine.send(Cmd::Seek(end));
                        self.save();
                        self.sleep = SleepMode::Off;
                    }
                }
                SleepMode::Off => {}
            }
        }
        if self.playing && self.last_save.elapsed() >= AUTOSAVE {
            self.save();
        }
        if self.playing && self.last_mpd_check.elapsed() >= Duration::from_secs(2) {
            self.last_mpd_check = Instant::now();
            if self.mpd.music_started() {
                // Music took over: pause without touching MPD again
                self.engine.send(Cmd::Pause);
                std::thread::sleep(Duration::from_millis(20));
                self.pos = self.engine.pos();
                self.playing = false;
                self.paused_at = Some(Instant::now());
                self.save();
                self.version += 1;
            }
        }
        if self.last_root_check.elapsed() >= Duration::from_secs(10) {
            self.last_root_check = Instant::now();
            if root_signature(&self.root) != self.root_sig {
                self.rescan();
            }
        }
    }

    pub fn shutdown(&mut self) {
        self.pause();
        self.save();
        self.store.compact();
        self.mpd.release();
    }
}

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

fn serve(stream: UnixStream, p: &Arc<Mutex<Player>>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut w = match stream.try_clone() {
        Ok(w) => w,
        Err(_) => return,
    };
    let mut r = BufReader::new(stream);
    let mut line = String::new();
    while r.read_line(&mut line).map(|n| n > 0).unwrap_or(false) {
        let reply = match serde_json::from_str::<Req>(line.trim()) {
            Ok(req) => p.lock().unwrap_or_else(|e| e.into_inner()).handle(req),
            Err(e) => json!({"ok": false, "error": format!("bad request: {e}")}),
        };
        if writeln!(w, "{reply}").is_err() {
            break;
        }
        line.clear();
    }
}

/// Run the background player until SIGTERM/SIGINT.
pub fn run() -> i32 {
    let sock = crate::proto::socket_path();
    if UnixStream::connect(&sock).is_ok() {
        eprintln!("spoken: player already running ({})", sock.display());
        return 0;
    }
    let _ = std::fs::remove_file(&sock);
    if let Some(d) = sock.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let listener = match UnixListener::bind(&sock) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("spoken: cannot listen on {}: {e}", sock.display());
            return 1;
        }
    };
    use std::os::unix::fs::MetadataExt;
    let sock_ino = std::fs::metadata(&sock).map(|m| m.ino()).unwrap_or(0);
    // SAFETY: async-signal-safe handler that only stores an atomic.
    unsafe {
        libc::signal(libc::SIGTERM, on_signal as extern "C" fn(libc::c_int) as usize);
        libc::signal(libc::SIGINT, on_signal as extern "C" fn(libc::c_int) as usize);
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    let mpd: Box<dyn MpdControl> = if std::env::var("ZPOD_SPOKEN_MPD").map(|v| v == "off").unwrap_or(false) { Box::new(NoMpd) } else { Box::new(RealMpd::new()) };
    let root = crate::proto::spoken_root();
    let sdir = crate::proto::state_dir();
    eprintln!("spoken: player up: root {} state {} socket {}", root.display(), sdir.display(), sock.display());
    let p = Arc::new(Mutex::new(Player::new(root, sdir, engine::default_sinks(), mpd)));
    let p2 = p.clone();
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            let p3 = p2.clone();
            std::thread::spawn(move || serve(s, &p3));
        }
    });
    loop {
        std::thread::sleep(Duration::from_millis(200));
        if STOP.load(Ordering::SeqCst) {
            p.lock().unwrap_or_else(|e| e.into_inner()).shutdown();
            // only our own socket (a newer player may have bound the path)
            if std::fs::metadata(&sock).map(|m| m.ino()).unwrap_or(0) == sock_ino {
                let _ = std::fs::remove_file(&sock);
            }
            eprintln!("spoken: player stopped");
            return 0;
        }
        p.lock().unwrap_or_else(|e| e.into_inner()).tick();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tests::write_wav;
    use crate::engine::NullSink;
    use crate::library::tests::tmp;

    fn player(name: &str) -> (Player, PathBuf) {
        let d = tmp(name);
        let root = d.join("spoken");
        write_wav(&root.join("Author A/Book One (2001)/01.wav"), 8000, 3.0);
        write_wav(&root.join("Author A/Book One (2001)/02.wav"), 8000, 3.0);
        std::fs::write(root.join("Author A/Book One (2001)/item.yaml"), "item_id: b1\ntitle: Book One\nkind: audiobook\n").unwrap();
        write_wav(&root.join("Comic/Album (1972)/a.wav"), 8000, 2.0);
        std::fs::write(root.join("Comic/Album (1972)/item.yaml"), "item_id: al\ntitle: Album\nkind: spoken-word-album\n").unwrap();
        let p = Player::new(root, d.join("state"), Box::new(|r| Ok(Box::new(NullSink::new(r, false)) as Box<dyn engine::Sink>)), Box::new(NoMpd));
        (p, d)
    }

    fn wait_end(p: &mut Player) {
        let t0 = Instant::now();
        while p.playing {
            p.tick();
            std::thread::sleep(Duration::from_millis(5));
            assert!(t0.elapsed() < Duration::from_secs(10));
        }
    }

    #[test]
    fn resume_chapters_finish_and_trash() {
        let (mut p, d) = player("player");
        assert_eq!(p.items.len(), 2);
        let b1 = p.by_id["b1"];
        assert_eq!(p.items[b1].duration_ms, 6000);
        assert_eq!(p.items[b1].chapters.len(), 2);
        // play, pause at a known place, skip and chapter jumps
        p.handle(Req::Play { item_id: "b1".into(), pos_ms: Some(4000) });
        p.handle(Req::Pause);
        p.handle(Req::Seek { pos_ms: 4500 });
        assert_eq!(p.status().chapter, 1);
        p.handle(Req::Chapter { delta: -1 }); // > 3 s into chapter 2? no (1.5 s): previous chapter
        assert_eq!(p.status().pos_ms, 0);
        p.handle(Req::Skip { delta_ms: 2000 });
        assert_eq!(p.status().pos_ms, 2000);
        p.handle(Req::SpeedStep { delta: 0.25 });
        assert_eq!(p.status().speed, 1.25);
        // resume point survives a restart
        p.shutdown();
        drop(p);
        let p2 = Player::new(d.join("spoken"), d.join("state"), Box::new(|r| Ok(Box::new(NullSink::new(r, false)) as Box<dyn engine::Sink>)), Box::new(NoMpd));
        let st = p2.status();
        assert_eq!(st.item_id, "b1");
        assert_eq!(st.state, "paused");
        assert_eq!(st.pos_ms, 2000);
        assert_eq!(st.speed, 1.25);
        let mut p = p2;
        // play to the end: finished
        p.handle(Req::Play { item_id: "b1".into(), pos_ms: Some(5000) });
        wait_end(&mut p);
        assert!(p.store.item("b1").finished);
        // play again starts over and clears finished
        p.handle(Req::Play { item_id: "b1".into(), pos_ms: None });
        assert_eq!(p.pos, 0, "starts over");
        assert!(!p.store.item("b1").finished);
        p.handle(Req::Pause);
        // bookmark
        let v = p.handle(Req::Bookmark { note: "here".into() });
        assert_eq!(v["ok"], true);
        assert_eq!(p.store.s.bookmarks.len(), 1);
        // spoken-word albums do not resume
        p.handle(Req::Play { item_id: "al".into(), pos_ms: Some(1500) });
        p.handle(Req::Pause);
        p.handle(Req::Play { item_id: "b1".into(), pos_ms: None });
        p.handle(Req::Pause);
        p.handle(Req::Play { item_id: "al".into(), pos_ms: None });
        assert!(p.status().pos_ms < 500, "{}", p.status().pos_ms);
        p.handle(Req::Pause);
        // remove to trash
        let v = p.handle(Req::Remove { item_id: "b1".into() });
        assert_eq!(v["ok"], true, "{v}");
        assert_eq!(p.items.len(), 1);
        assert!(!d.join("spoken/Author A").exists(), "empty creator folder removed");
        let trashed: Vec<_> = std::fs::read_dir(d.join("spoken/.trash")).unwrap().flatten().collect();
        assert_eq!(trashed.len(), 1);
        assert!(trashed[0].path().join("Author A - Book One (2001)/01.wav").exists());
        assert!(std::fs::read_to_string(d.join("state/local-changes.jsonl")).unwrap().contains("\"trashed\""));
        let s = p.storage();
        assert_eq!(s.trash_items, 1);
        assert!(s.trash_bytes > 90_000);
        p.handle(Req::EmptyTrash);
        assert_eq!(p.storage().trash_bytes, 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn jump_undo_and_sleep_cycle() {
        let (mut p, d) = player("undo");
        p.handle(Req::Play { item_id: "b1".into(), pos_ms: Some(0) });
        p.handle(Req::Pause);
        p.seek(0);
        // chapter-size jumps are short here; force a long one by hand
        p.items[p.by_id["b1"]].duration_ms = 600_000;
        p.handle(Req::Seek { pos_ms: 300_000 });
        assert_eq!(p.status().back_to_ms, Some(0));
        p.handle(Req::BackTo);
        assert_eq!(p.status().pos_ms, 0);
        assert_eq!(p.status().back_to_ms, Some(300_000));
        p.handle(Req::SleepCycle);
        assert_eq!(p.status().sleep, SleepMode::Minutes { min: 10 });
        assert!(p.status().sleep_left_s >= 599);
        for _ in 0..5 {
            p.handle(Req::SleepCycle);
        }
        assert_eq!(p.status().sleep, SleepMode::EndOfChapter);
        p.handle(Req::SleepCycle);
        assert_eq!(p.status().sleep, SleepMode::Off);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn dates() {
        assert_eq!(civil_date(0), "1970-01-01");
        assert_eq!(civil_date(1_796_169_600), "2026-12-02");
    }
}
