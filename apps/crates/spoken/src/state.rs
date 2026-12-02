// Copyright (C) 2026 Paul Lambert
// SPDX-License-Identifier: GPL-3.0-or-later OR LicenseRef-Commercial
//! Listening state on `/data` (survives A/B updates): per-book resume
//! position, speed and finished flag (keyed by `item_id`), bookmarks and
//! settings.
//!
//! `state.json` is a compacted snapshot (written to a temp file, fsynced and
//! renamed); `state.log.jsonl` gets one appended line per change since the
//! snapshot. On open the log is replayed onto the snapshot (a torn last line
//! is ignored) and compacted. Records follow the D5 resume format (`t`,
//! `device`, `item_id`, `pos_ms`, `speed`, `finished`) so T-Base can merge
//! them later.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ItemState {
    pub pos_ms: u64,
    pub speed: Option<f32>,
    pub finished: bool,
    /// Unix seconds.
    pub last_played: u64,
    pub updated: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Bookmark {
    pub id: String,
    pub item_id: String,
    pub pos_ms: u64,
    pub note: String,
    pub created: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub skip_back_s: u32,
    pub skip_fwd_s: u32,
    /// Go back a little when resuming after a pause.
    pub smart_rewind: bool,
    /// Spoken player gain, 0-100 (software; the DAC mixer is never touched).
    pub volume: u32,
    pub default_speed: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { skip_back_s: 15, skip_fwd_s: 30, smart_rewind: true, volume: 80, default_speed: 1.0 }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    pub schema: u32,
    pub device: String,
    pub items: BTreeMap<String, ItemState>,
    pub bookmarks: Vec<Bookmark>,
    pub settings: Settings,
    /// The item last loaded in the player.
    pub current: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Rec {
    Pos { t: u64, device: String, item_id: String, pos_ms: u64, speed: Option<f32>, finished: bool, last_played: u64 },
    BookmarkAdd { t: u64, bookmark: Bookmark },
    BookmarkDel { t: u64, id: String },
    Settings { t: u64, settings: Settings },
    Current { t: u64, item_id: String },
    Forget { t: u64, item_id: String },
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub struct Store {
    dir: PathBuf,
    pub s: Snapshot,
    log_lines: usize,
}

/// Write `data` to `path` atomically (temp + fsync + rename + dir fsync).
pub fn atomic_write(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut f = File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    if let Some(d) = path.parent() {
        if let Ok(df) = File::open(d) {
            let _ = df.sync_all();
        }
    }
    Ok(())
}

fn new_device_id() -> String {
    let r = std::fs::read_to_string("/proc/sys/kernel/random/uuid").unwrap_or_default();
    let tail: String = r.trim().chars().filter(|c| c.is_ascii_hexdigit()).take(6).collect();
    if tail.len() == 6 {
        format!("zpod-{tail}")
    } else {
        format!("zpod-{:06x}", (now() ^ std::process::id() as u64) & 0xffffff)
    }
}

impl Store {
    pub fn open(dir: &Path) -> Store {
        let _ = std::fs::create_dir_all(dir);
        let mut s: Snapshot = std::fs::read(dir.join("state.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        s.schema = 1;
        if s.device.is_empty() {
            s.device = new_device_id();
        }
        let mut st = Store { dir: dir.to_path_buf(), s, log_lines: 0 };
        if let Ok(text) = std::fs::read_to_string(dir.join("state.log.jsonl")) {
            for line in text.lines() {
                // a torn (half-written) last line simply does not parse
                if let Ok(r) = serde_json::from_str::<Rec>(line) {
                    st.apply(&r);
                }
            }
        }
        st.compact();
        st
    }

    fn apply(&mut self, r: &Rec) {
        match r {
            Rec::Pos { t, item_id, pos_ms, speed, finished, last_played, .. } => {
                let e = self.s.items.entry(item_id.clone()).or_default();
                e.pos_ms = *pos_ms;
                e.speed = *speed;
                e.finished = *finished;
                e.last_played = (*last_played).max(e.last_played);
                e.updated = *t;
            }
            Rec::BookmarkAdd { bookmark, .. } => {
                self.s.bookmarks.retain(|b| b.id != bookmark.id);
                self.s.bookmarks.push(bookmark.clone());
            }
            Rec::BookmarkDel { id, .. } => self.s.bookmarks.retain(|b| &b.id != id),
            Rec::Settings { settings, .. } => self.s.settings = settings.clone(),
            Rec::Current { item_id, .. } => self.s.current = item_id.clone(),
            Rec::Forget { item_id, .. } => {
                self.s.items.remove(item_id);
                if &self.s.current == item_id {
                    self.s.current.clear();
                }
            }
        }
    }

    fn append(&mut self, r: Rec) {
        self.apply(&r);
        let line = serde_json::to_string(&r).unwrap_or_default();
        let ok = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("state.log.jsonl"))
            .and_then(|mut f| f.write_all(format!("{line}\n").as_bytes()))
            .is_ok();
        if !ok {
            eprintln!("spoken: cannot append to the state log in {}", self.dir.display());
        }
        self.log_lines += 1;
        if self.log_lines >= 500 {
            self.compact();
        }
    }

    /// Snapshot + empty log.
    pub fn compact(&mut self) {
        let data = serde_json::to_vec_pretty(&self.s).unwrap_or_default();
        match atomic_write(&self.dir.join("state.json"), &data) {
            Ok(()) => {
                let _ = std::fs::remove_file(self.dir.join("state.log.jsonl"));
                self.log_lines = 0;
            }
            Err(e) => eprintln!("spoken: cannot write state.json: {e}"),
        }
    }

    pub fn item(&self, id: &str) -> ItemState {
        self.s.items.get(id).cloned().unwrap_or_default()
    }

    pub fn set_pos(&mut self, item_id: &str, pos_ms: u64, speed: Option<f32>, finished: bool) {
        let cur = self.item(item_id);
        if cur.pos_ms == pos_ms && cur.speed == speed && cur.finished == finished && self.s.items.contains_key(item_id) {
            return;
        }
        let t = now();
        let device = self.s.device.clone();
        self.append(Rec::Pos { t, device, item_id: item_id.into(), pos_ms, speed, finished, last_played: t });
    }

    pub fn set_current(&mut self, item_id: &str) {
        if self.s.current != item_id {
            self.append(Rec::Current { t: now(), item_id: item_id.into() });
        }
    }

    pub fn add_bookmark(&mut self, item_id: &str, pos_ms: u64, note: &str) -> Bookmark {
        let t = now();
        let b = Bookmark { id: format!("{}-{}-{}", self.s.device, t, self.s.bookmarks.len()), item_id: item_id.into(), pos_ms, note: note.into(), created: t };
        self.append(Rec::BookmarkAdd { t, bookmark: b.clone() });
        b
    }

    pub fn del_bookmark(&mut self, id: &str) {
        self.append(Rec::BookmarkDel { t: now(), id: id.into() });
    }

    pub fn set_settings(&mut self, s: Settings) {
        self.append(Rec::Settings { t: now(), settings: s });
    }

    pub fn forget(&mut self, item_id: &str) {
        self.append(Rec::Forget { t: now(), item_id: item_id.into() });
    }
}

/// Smart rewind after a pause (BookPlayer/Prologue/T-Base): 3 s after
/// 30 s, 10 s after 5 min, 30 s after an hour.
pub fn smart_rewind_ms(paused_s: u64) -> u64 {
    if paused_s >= 3600 {
        30_000
    } else if paused_s >= 300 {
        10_000
    } else if paused_s >= 30 {
        3_000
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::tests::tmp;

    #[test]
    fn log_replay_compaction_and_torn_line() {
        let d = tmp("state");
        {
            let mut s = Store::open(&d);
            s.set_pos("a", 1000, Some(1.5), false);
            s.set_pos("a", 2000, Some(1.5), false);
            s.set_pos("b", 50, None, true);
            let bm = s.add_bookmark("a", 1500, "good bit");
            s.add_bookmark("a", 1700, "");
            s.del_bookmark(&bm.id);
            s.set_current("a");
            // the process dies here: no compaction
        }
        let mut f = OpenOptions::new().append(true).open(d.join("state.log.jsonl")).unwrap();
        f.write_all(b"{\"op\":\"pos\",\"t\":1,\"item_id\":\"a\",\"pos_m").unwrap();
        drop(f);
        let s = Store::open(&d);
        assert_eq!(s.item("a").pos_ms, 2000);
        assert_eq!(s.item("a").speed, Some(1.5));
        assert!(s.item("b").finished);
        assert_eq!(s.s.bookmarks.len(), 1);
        assert_eq!(s.s.bookmarks[0].pos_ms, 1700);
        assert_eq!(s.s.current, "a");
        assert!(!d.join("state.log.jsonl").exists(), "compacted on open");
        let dev = s.s.device.clone();
        assert!(dev.starts_with("zpod-"));
        drop(s);
        assert_eq!(Store::open(&d).s.device, dev, "device id is kept");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn rewind_steps() {
        assert_eq!(smart_rewind_ms(5), 0);
        assert_eq!(smart_rewind_ms(45), 3000);
        assert_eq!(smart_rewind_ms(600), 10000);
        assert_eq!(smart_rewind_ms(7200), 30000);
    }
}
