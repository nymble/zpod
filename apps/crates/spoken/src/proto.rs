// Copyright (C) 2026 Paul Lambert
// SPDX-License-Identifier: GPL-3.0-or-later OR LicenseRef-Commercial
//! The player's control protocol: one JSON object per line over a Unix
//! socket, one JSON reply line. The UI, the `spoken` CLI and (later) the
//! T-Base sync all use it.

use serde::{Deserialize, Serialize};

use crate::library::Item;
use crate::state::{Bookmark, ItemState, Settings};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Req {
    Status,
    Library,
    Play { item_id: String, pos_ms: Option<u64> },
    Toggle,
    Pause,
    Stop,
    Seek { pos_ms: u64 },
    Skip { delta_ms: i64 },
    Chapter { delta: i32 },
    Speed { speed: f32 },
    SpeedStep { delta: f32 },
    Sleep { mode: SleepMode },
    SleepCycle,
    SleepExtend,
    BackTo,
    Bookmark { note: String },
    BookmarkDel { id: String },
    Finished { item_id: String, finished: bool },
    Remove { item_id: String },
    EmptyTrash,
    Storage,
    Rescan,
    Settings { settings: Settings },
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SleepMode {
    #[default]
    Off,
    Minutes { min: u32 },
    EndOfChapter,
}

/// The cycle Square walks through.
pub const SLEEP_CYCLE: [SleepMode; 7] = [
    SleepMode::Off,
    SleepMode::Minutes { min: 10 },
    SleepMode::Minutes { min: 15 },
    SleepMode::Minutes { min: 30 },
    SleepMode::Minutes { min: 45 },
    SleepMode::Minutes { min: 60 },
    SleepMode::EndOfChapter,
];

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Status {
    /// "playing", "paused" or "stopped" (nothing loaded).
    pub state: String,
    pub item_id: String,
    pub title: String,
    pub creator: String,
    pub pos_ms: u64,
    pub dur_ms: u64,
    pub chapter: usize,
    pub chapters: usize,
    pub chapter_title: String,
    pub chapter_start_ms: u64,
    pub chapter_end_ms: u64,
    pub speed: f32,
    pub volume: u32,
    pub sleep: SleepMode,
    /// Seconds left on a minutes timer.
    pub sleep_left_s: u64,
    /// "Back to …" after a jump, for 15 s.
    pub back_to_ms: Option<u64>,
    pub error: String,
    /// Bumped when the library or listening state changed (reload `library`).
    pub version: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LibraryView {
    pub root: String,
    pub items: Vec<Item>,
    pub states: std::collections::BTreeMap<String, ItemState>,
    pub bookmarks: Vec<Bookmark>,
    pub settings: Settings,
    pub current: String,
    pub version: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct StorageInfo {
    pub root: String,
    pub total: u64,
    pub free: u64,
    pub spoken_bytes: u64,
    pub items: usize,
    pub trash_bytes: u64,
    pub trash_items: usize,
}

/// Per-app state dir: `$ZPOD_DATA_DIR/spoken` (the launcher sets
/// `/data/zpod/appdata`), else `/data/zpod/appdata/spoken` when it exists (so
/// a root SSH shell finds the same files), else the zpod-hal default.
pub fn state_dir() -> std::path::PathBuf {
    if let Some(d) = std::env::var_os("ZPOD_DATA_DIR") {
        return std::path::PathBuf::from(d).join("spoken");
    }
    let dev = std::path::Path::new("/data/zpod/appdata");
    if dev.is_dir() {
        return dev.join("spoken");
    }
    zpod_hal::data_dir("spoken")
}

pub fn socket_path() -> std::path::PathBuf {
    match std::env::var_os("ZPOD_SPOKEN_SOCK") {
        Some(p) => p.into(),
        None => state_dir().join("player.sock"),
    }
}

/// The on-device spoken library (`/data/media/spoken`, bind-mounted at
/// `/srv/zpod/media/spoken`).
pub fn spoken_root() -> std::path::PathBuf {
    std::env::var_os("ZPOD_SPOKEN_ROOT").map(Into::into).unwrap_or_else(|| "/data/media/spoken".into())
}
