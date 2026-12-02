// Copyright (C) 2026 Paul Lambert
// SPDX-License-Identifier: GPL-3.0-or-later OR LicenseRef-Commercial
//! UI state and button handling (no drawing): testable on the host
//! against an in-process player.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::Value;
use zpod_core::Key;
use zpod_ui::textentry::{Outcome, Pad, TextEntry};
use zpod_ui::textfield::TextField;
use zpod_ui::widgets::ListState;

use crate::library::{fmt_bytes, fmt_clock, fmt_dur, sort_key, Item};
use crate::proto::{LibraryView, Req, SleepMode, Status, StorageInfo};
use crate::search::{Hit, Index};
use crate::state::{ItemState, Settings};

pub trait Backend {
    fn req(&mut self, r: Req) -> Value;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Authors,
    Series,
    Kinds,
    Narrators,
    Categories,
}

impl Group {
    pub fn label(self) -> &'static str {
        match self {
            Group::Authors => "Authors",
            Group::Series => "Series",
            Group::Kinds => "Kinds",
            Group::Narrators => "Narrators",
            Group::Categories => "Categories",
        }
    }
    fn keys(self, it: &Item) -> Vec<String> {
        let v = match self {
            Group::Authors => vec![it.creator.clone()],
            Group::Series => vec![it.series.clone()],
            Group::Kinds => vec![kind_label(&it.kind).to_string()],
            Group::Narrators => it.narrators.clone(),
            Group::Categories => it.genres.clone(),
        };
        v.into_iter().filter(|s| !s.trim().is_empty()).collect()
    }
}

pub fn kind_label(k: &str) -> &str {
    match k {
        "audiobook" => "Audiobooks",
        "podcast" | "podcast-episode" => "Podcasts",
        "spoken-word-album" => "Spoken word",
        "lecture" | "course" => "Lectures",
        "radio" | "radio-drama" | "radio-episode" | "audio-drama" => "Radio & drama",
        "language" | "language-course" => "Language",
        "oral-history" => "Oral history",
        "" => "Other",
        other => other,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Filter {
    InProgress,
    NotStarted,
    Finished,
    Recent,
    All,
    In(Group, String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Screen {
    Home,
    Now,
    Browse,
    Groups(Group),
    Items(Filter),
    Book(String),
    Chapters(String),
    Bookmarks(Option<String>),
    Search,
    Local,
    Settings,
}

/// What OK does on a row.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    None,
    Open(Screen),
    /// Resume (or start) an item and show Now listening.
    Play(String),
    PlayAt(String, u64),
    Finished(String, bool),
    AskRemove(String),
    AskRemoveFinished,
    AskEmptyTrash,
    Setting(usize),
    Rescan,
}

#[derive(Clone, Debug, Default)]
pub struct RowData {
    pub title: String,
    pub sub: String,
    pub right: String,
    /// Index into `lib.items`: draw the cover and the progress line.
    pub item: Option<usize>,
    pub mark: bool,
    pub dim: bool,
    pub act: Option<Act>,
}

impl RowData {
    fn link(title: impl Into<String>, right: impl Into<String>, act: Act) -> RowData {
        RowData { title: title.into(), right: right.into(), act: Some(act), ..Default::default() }
    }
}

pub struct Confirm {
    pub title: String,
    pub lines: Vec<String>,
    pub ok: String,
    pub req: Vec<Req>,
}

pub struct SearchState {
    pub entry: TextEntry,
    pub typing: bool,
    pub hits: Vec<Hit>,
    pub query: String,
}

pub struct Frame {
    pub screen: Screen,
    pub ls: ListState,
}

pub struct App {
    be: Box<dyn Backend>,
    pub lib: LibraryView,
    pub st: Status,
    pub storage: StorageInfo,
    pub index: Index,
    pub stack: Vec<Frame>,
    pub search: Option<SearchState>,
    pub confirm: Option<Confirm>,
    pub dirty: bool,
    toast: Option<(String, Instant)>,
    speed_shown: Option<Instant>,
    last_sec: u64,
    pub version: u64,
}

pub const ROW_H: i32 = 22;
pub const ITEM_ROW_H: i32 = 38;
const TOAST: Duration = Duration::from_millis(1800);
const SPEED_OVERLAY: Duration = Duration::from_millis(1200);
const SKIP_BACK_CHOICES: [u32; 6] = [10, 15, 20, 30, 45, 60];
const SKIP_FWD_CHOICES: [u32; 6] = [15, 30, 45, 60, 90, 120];
const SPEED_CHOICES: [f32; 9] = [0.8, 0.9, 1.0, 1.1, 1.2, 1.3, 1.5, 1.8, 2.0];

impl App {
    pub fn new(be: Box<dyn Backend>) -> App {
        App {
            be,
            lib: LibraryView::default(),
            st: Status::default(),
            storage: StorageInfo::default(),
            index: Index::build(&[]),
            stack: vec![Frame { screen: Screen::Home, ls: ListState::default() }],
            search: None,
            confirm: None,
            dirty: true,
            toast: None,
            speed_shown: None,
            last_sec: u64::MAX,
            version: 0,
        }
    }

    pub fn screen(&self) -> &Screen {
        &self.stack.last().unwrap().screen
    }

    pub fn toast(&mut self, msg: &str) {
        self.toast = Some((msg.to_string(), Instant::now()));
        self.dirty = true;
    }
    pub fn toast_left(&self) -> Option<&str> {
        self.toast.as_ref().filter(|(_, t)| t.elapsed() < TOAST).map(|(m, _)| m.as_str())
    }
    pub fn speed_overlay_left(&self) -> Option<f32> {
        self.speed_shown.filter(|t| t.elapsed() < SPEED_OVERLAY).map(|_| self.st.speed)
    }

    fn send(&mut self, r: Req) -> Value {
        let v = self.be.req(r);
        if let Some(s) = v.get("status").and_then(|s| serde_json::from_value::<Status>(s.clone()).ok()) {
            self.set_status(s);
        }
        if v.get("ok") == Some(&Value::Bool(false)) {
            let e = v.get("error").and_then(|e| e.as_str()).unwrap_or("failed").to_string();
            self.toast(&e);
        }
        self.dirty = true;
        v
    }

    fn set_status(&mut self, s: Status) {
        let changed = s.version != self.version;
        self.st = s;
        if changed {
            self.refresh(false);
        }
    }

    /// Reload the library view (and storage numbers).
    pub fn refresh(&mut self, status_too: bool) {
        if status_too {
            let v = self.be.req(Req::Status);
            if v.get("ok") != Some(&Value::Bool(false)) {
                if let Ok(s) = serde_json::from_value::<Status>(v) {
                    self.st = s;
                }
            }
        }
        let v = self.be.req(Req::Library);
        if v.get("ok") == Some(&Value::Bool(false)) {
            let e = v.get("error").and_then(|e| e.as_str()).unwrap_or("player not answering").to_string();
            self.toast(&e);
            return;
        }
        if let Ok(l) = serde_json::from_value::<LibraryView>(v) {
            self.lib = l;
            self.index = Index::build(&self.lib.items);
        }
        let v = self.be.req(Req::Storage);
        if v.get("ok") != Some(&Value::Bool(false)) {
            if let Ok(s) = serde_json::from_value::<StorageInfo>(v) {
                self.storage = s;
            }
        }
        self.version = self.st.version.max(self.lib.version);
        if let Some(s) = self.search.as_mut() {
            s.hits = self.index.query(&s.query, 50);
        }
        // a removed book: drop pages that showed it
        let ids: std::collections::HashSet<&str> = self.lib.items.iter().map(|i| i.id.as_str()).collect();
        let gone = |s: &Screen| matches!(s, Screen::Book(id) | Screen::Chapters(id) if !ids.contains(id.as_str()));
        while self.stack.len() > 1 && gone(self.screen()) {
            self.stack.pop();
        }
        // ... and a group or a series that lost its last book ("Nothing here yet" would be a dead end)
        while self.stack.len() > 1 && matches!(self.screen(), Screen::Groups(_) | Screen::Items(Filter::In(..))) && self.rows().is_empty() {
            self.stack.pop();
        }
        self.dirty = true;
    }

    /// Poll the player; redraw when something visible changed.
    pub fn tick(&mut self) {
        let v = self.be.req(Req::Status);
        if v.get("ok") == Some(&Value::Bool(false)) {
            // the player went away: start it again (it reloads its state)
            if crate::client::ensure_daemon().is_err() {
                return;
            }
        }
        let Ok(s) = serde_json::from_value::<Status>(v) else { return };
        let sec = s.pos_ms / 1000;
        let visible_change = s.state != self.st.state || s.sleep_left_s / 60 != self.st.sleep_left_s / 60 || s.back_to_ms != self.st.back_to_ms || s.error != self.st.error || s.item_id != self.st.item_id;
        let now_screen = matches!(self.screen(), Screen::Now);
        if visible_change || (now_screen && sec != self.last_sec) {
            self.dirty = true;
        }
        self.last_sec = sec;
        self.set_status(s);
        if self.toast.as_ref().is_some_and(|(_, t)| t.elapsed() >= TOAST) {
            self.toast = None;
            self.dirty = true;
        }
        if self.speed_shown.is_some_and(|t| t.elapsed() >= SPEED_OVERLAY) {
            self.speed_shown = None;
            self.dirty = true;
        }
    }

    pub fn item(&self, id: &str) -> Option<(usize, &Item)> {
        self.lib.items.iter().enumerate().find(|(_, i)| i.id == id)
    }

    pub fn state_of(&self, id: &str) -> ItemState {
        self.lib.states.get(id).cloned().unwrap_or_default()
    }

    /// Position shown for an item: live for the one in the player.
    pub fn pos_of(&self, id: &str) -> u64 {
        if self.st.item_id == id {
            self.st.pos_ms
        } else {
            self.state_of(id).pos_ms
        }
    }

    pub fn speed_of(&self, id: &str) -> f32 {
        if self.st.item_id == id {
            self.st.speed
        } else {
            self.state_of(id).speed.or(self.item(id).and_then(|(_, i)| i.default_speed)).unwrap_or(self.lib.settings.default_speed)
        }
    }

    pub fn progress(&self, it: &Item) -> Option<f32> {
        let s = self.state_of(&it.id);
        if s.finished {
            return Some(1.0);
        }
        let p = self.pos_of(&it.id);
        if p == 0 || it.duration_ms == 0 {
            return None;
        }
        Some(p as f32 / it.duration_ms as f32)
    }

    pub fn left_text(&self, it: &Item) -> String {
        let sp = self.speed_of(&it.id).max(0.5);
        let left = it.duration_ms.saturating_sub(self.pos_of(&it.id));
        let t = fmt_dur((left as f64 / sp as f64) as u64);
        if (sp - 1.0).abs() < 0.01 {
            format!("{t} left")
        } else {
            format!("{t} left at {}", fmt_speed(sp))
        }
    }

    fn in_progress(&self) -> Vec<usize> {
        let mut v: Vec<(u64, usize)> = self
            .lib
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, it)| {
                let s = self.state_of(&it.id);
                (!s.finished && (s.pos_ms > 0 || self.st.item_id == it.id) && it.resume).then_some((s.last_played.max(s.updated), i))
            })
            .collect();
        v.sort_by(|a, b| b.0.cmp(&a.0));
        v.into_iter().map(|(_, i)| i).collect()
    }

    fn filtered(&self, f: &Filter) -> Vec<usize> {
        let all = 0..self.lib.items.len();
        let mut v: Vec<usize> = match f {
            Filter::InProgress => return self.in_progress(),
            Filter::Recent => {
                let mut v: Vec<usize> = all.collect();
                v.sort_by(|&a, &b| self.lib.items[b].added.cmp(&self.lib.items[a].added));
                v.truncate(30);
                return v;
            }
            Filter::NotStarted => all.filter(|&i| {
                let it = &self.lib.items[i];
                let s = self.state_of(&it.id);
                !s.finished && s.pos_ms == 0 && self.st.item_id != it.id
            }).collect(),
            Filter::Finished => all.filter(|&i| self.state_of(&self.lib.items[i].id).finished).collect(),
            Filter::All => all.collect(),
            Filter::In(g, k) => all.filter(|&i| g.keys(&self.lib.items[i]).iter().any(|x| x == k)).collect(),
        };
        let series = matches!(f, Filter::In(Group::Series, _));
        v.sort_by_cached_key(|&i| {
            let it = &self.lib.items[i];
            if series {
                (crate::library::natural_key(&it.volume), it.sort_title())
            } else {
                (String::new(), it.sort_title())
            }
        });
        v
    }

    fn groups(&self, g: Group) -> Vec<(String, usize)> {
        let mut m: BTreeMap<String, (String, usize)> = BTreeMap::new();
        for it in &self.lib.items {
            for k in g.keys(it) {
                let e = m.entry(sort_key(&k)).or_insert((k.clone(), 0));
                e.1 += 1;
            }
        }
        m.into_values().collect()
    }

    fn item_row(&self, i: usize) -> RowData {
        let it = &self.lib.items[i];
        let s = self.state_of(&it.id);
        let right = if s.finished {
            "done".to_string()
        } else {
            self.progress(it).map(|p| format!("{}%", (p * 100.0) as u32)).unwrap_or_default()
        };
        let mut sub = it.creator.clone();
        if !it.volume.is_empty() && !it.series.is_empty() {
            sub = format!("{} {}", it.series, it.volume);
        }
        if it.duration_ms > 0 {
            sub = if sub.is_empty() { fmt_dur(it.duration_ms) } else { format!("{sub} · {}", fmt_dur(it.duration_ms)) };
        }
        if !it.problem.is_empty() {
            sub = it.problem.clone();
        }
        RowData { title: it.title.clone(), sub, right, item: Some(i), mark: self.st.item_id == it.id, dim: s.finished, act: Some(Act::Open(Screen::Book(it.id.clone()))) }
    }

    /// The rows of a list screen.
    pub fn rows(&self) -> Vec<RowData> {
        let l = &self.lib;
        match self.screen().clone() {
            Screen::Home => {
                let cont = self.in_progress().len();
                let bm = l.bookmarks.len();
                vec![
                    RowData::link("Continue listening", if cont > 0 { cont.to_string() } else { String::new() }, Act::Open(Screen::Items(Filter::InProgress))),
                    RowData::link("Browse", l.items.len().to_string(), Act::Open(Screen::Browse)),
                    RowData::link("Search", "", Act::Open(Screen::Search)),
                    RowData::link("On this ZPOD", format!("{} · {}", fmt_bytes(self.storage.spoken_bytes), l.items.len()), Act::Open(Screen::Local)),
                    RowData::link("Bookmarks", if bm > 0 { bm.to_string() } else { String::new() }, Act::Open(Screen::Bookmarks(None))),
                    RowData::link("Settings", "", Act::Open(Screen::Settings)),
                ]
            }
            Screen::Browse => {
                let n = |f: Filter| self.filtered(&f).len().to_string();
                let g = |g: Group| self.groups(g).len();
                let mut v = Vec::new();
                for grp in [Group::Authors, Group::Series, Group::Kinds, Group::Narrators, Group::Categories] {
                    let c = g(grp);
                    if c > 0 {
                        v.push(RowData::link(grp.label(), c.to_string(), Act::Open(Screen::Groups(grp))));
                    }
                }
                v.push(RowData::link("Recently added", "", Act::Open(Screen::Items(Filter::Recent))));
                v.push(RowData::link("In progress", n(Filter::InProgress), Act::Open(Screen::Items(Filter::InProgress))));
                v.push(RowData::link("Not started", n(Filter::NotStarted), Act::Open(Screen::Items(Filter::NotStarted))));
                v.push(RowData::link("Finished", n(Filter::Finished), Act::Open(Screen::Items(Filter::Finished))));
                v.push(RowData::link("All titles", l.items.len().to_string(), Act::Open(Screen::Items(Filter::All))));
                v
            }
            Screen::Groups(g) => self.groups(g).into_iter().map(|(k, n)| RowData::link(k.clone(), n.to_string(), Act::Open(Screen::Items(Filter::In(g, k))))).collect(),
            Screen::Items(f) => self.filtered(&f).into_iter().map(|i| self.item_row(i)).collect(),
            Screen::Book(id) => {
                let Some((_, it)) = self.item(&id) else { return Vec::new() };
                let s = self.state_of(&id);
                let playing_this = self.st.item_id == id && self.st.state == "playing";
                let first = if playing_this {
                    RowData::link("Now listening", "", Act::Open(Screen::Now))
                } else if s.finished {
                    RowData::link("Play again", "", Act::Play(id.clone()))
                } else if s.pos_ms > 0 && it.resume {
                    RowData::link("Resume", fmt_clock(s.pos_ms), Act::Play(id.clone()))
                } else {
                    RowData::link("Play", "", Act::Play(id.clone()))
                };
                let nb = l.bookmarks.iter().filter(|b| b.item_id == id).count();
                let mut v = vec![first, RowData::link("Chapters", it.chapters.len().to_string(), Act::Open(Screen::Chapters(id.clone())))];
                if nb > 0 {
                    v.push(RowData::link("Bookmarks", nb.to_string(), Act::Open(Screen::Bookmarks(Some(id.clone())))));
                }
                v.push(if s.finished { RowData::link("Mark not finished", "", Act::Finished(id.clone(), false)) } else { RowData::link("Mark finished", "", Act::Finished(id.clone(), true)) });
                v.push(RowData::link("Remove from ZPOD", fmt_bytes(it.bytes), Act::AskRemove(id.clone())));
                v
            }
            Screen::Chapters(id) => {
                let Some((_, it)) = self.item(&id) else { return Vec::new() };
                let pos = self.pos_of(&id);
                let cur = it.chapter_at(pos);
                it.chapters
                    .iter()
                    .enumerate()
                    .map(|(n, c)| RowData {
                        title: if c.title.is_empty() { format!("Chapter {}", n + 1) } else { c.title.clone() },
                        right: fmt_clock(c.end_ms.saturating_sub(c.start_ms)),
                        mark: n == cur,
                        dim: c.end_ms <= pos && n != cur,
                        act: Some(Act::PlayAt(id.clone(), c.start_ms)),
                        ..Default::default()
                    })
                    .collect()
            }
            Screen::Bookmarks(only) => {
                let mut v: Vec<_> = l.bookmarks.iter().filter(|b| only.as_ref().is_none_or(|i| *i == b.item_id)).collect();
                v.sort_by(|a, b| b.created.cmp(&a.created));
                v.into_iter()
                    .map(|b| {
                        let (title, chap) = match self.item(&b.item_id) {
                            Some((_, it)) => {
                                let c = it.chapter_at(b.pos_ms);
                                (it.title.clone(), it.chapters.get(c).map(|ch| if ch.title.is_empty() { format!("Chapter {}", c + 1) } else { ch.title.clone() }).unwrap_or_default())
                            }
                            None => ("(not on this ZPOD)".into(), String::new()),
                        };
                        let sub = if b.note.is_empty() { chap.clone() } else { format!("{chap} · {}", b.note) };
                        RowData {
                            title: if only.is_some() { if b.note.is_empty() { chap } else { b.note.clone() } } else { title },
                            sub: if only.is_some() { String::new() } else { sub },
                            right: fmt_clock(b.pos_ms),
                            act: Some(Act::PlayAt(b.item_id.clone(), b.pos_ms)),
                            ..Default::default()
                        }
                    })
                    .collect()
            }
            Screen::Search => {
                let Some(s) = &self.search else { return Vec::new() };
                s.hits
                    .iter()
                    .map(|h| {
                        let mut r = self.item_row(h.item);
                        if let Some(c) = h.chapter {
                            if let Some(ch) = self.lib.items[h.item].chapters.get(c) {
                                r.sub = format!("Chapter: {}", ch.title);
                                r.act = Some(Act::PlayAt(self.lib.items[h.item].id.clone(), ch.start_ms));
                            }
                        }
                        r
                    })
                    .collect()
            }
            Screen::Local => {
                let mut v = Vec::new();
                if self.storage.trash_bytes > 0 {
                    v.push(RowData::link("Empty trash", format!("{} · {}", fmt_bytes(self.storage.trash_bytes), self.storage.trash_items), Act::AskEmptyTrash));
                }
                let fin = self.filtered(&Filter::Finished);
                if !fin.is_empty() {
                    let b: u64 = fin.iter().map(|&i| l.items[i].bytes).sum();
                    v.push(RowData::link(format!("Remove finished ({})", fin.len()), fmt_bytes(b), Act::AskRemoveFinished));
                }
                let mut items: Vec<usize> = (0..l.items.len()).collect();
                items.sort_by(|&a, &b| l.items[b].bytes.cmp(&l.items[a].bytes));
                for i in items {
                    let mut r = self.item_row(i);
                    let s = self.state_of(&l.items[i].id);
                    r.sub = if s.finished {
                        "finished".into()
                    } else if let Some(p) = self.progress(&l.items[i]) {
                        format!("in progress {}%", (p * 100.0) as u32)
                    } else {
                        "not started".into()
                    };
                    r.right = fmt_bytes(l.items[i].bytes);
                    v.push(r);
                }
                v.push(RowData::link("Rescan", "", Act::Rescan));
                v
            }
            Screen::Settings => {
                let s = &l.settings;
                vec![
                    RowData::link("Skip back", format!("{} s", s.skip_back_s), Act::Setting(0)),
                    RowData::link("Skip forward", format!("{} s", s.skip_fwd_s), Act::Setting(1)),
                    RowData::link("Smart rewind", if s.smart_rewind { "On" } else { "Off" }, Act::Setting(2)),
                    RowData::link("Default speed", fmt_speed(s.default_speed), Act::Setting(3)),
                    RowData::link("Spoken volume", format!("{}%", s.volume), Act::Setting(4)),
                    RowData::link("Library", self.lib.root.clone(), Act::None),
                    RowData::link("Version", env!("CARGO_PKG_VERSION"), Act::None),
                ]
            }
            Screen::Now => Vec::new(),
        }
    }

    pub fn title(&self) -> String {
        let mut t = match self.screen() {
            Screen::Home => "Spoken".to_string(),
            Screen::Now => String::new(),
            Screen::Browse => "Browse".into(),
            Screen::Groups(g) => g.label().into(),
            Screen::Items(Filter::In(_, k)) => k.clone(),
            Screen::Items(Filter::InProgress) => "Continue listening".into(),
            Screen::Items(Filter::Recent) => "Recently added".into(),
            Screen::Items(Filter::NotStarted) => "Not started".into(),
            Screen::Items(Filter::Finished) => "Finished".into(),
            Screen::Items(Filter::All) => "All titles".into(),
            Screen::Book(_) => "Book".into(),
            Screen::Chapters(_) => "Chapters".into(),
            Screen::Bookmarks(_) => "Bookmarks".into(),
            Screen::Search => "Search".into(),
            Screen::Local => "Storage".into(),
            Screen::Settings => "Settings".into(),
        };
        if matches!(self.screen(), Screen::Now) {
            t = "Listening".into();
        }
        t
    }

    fn list_len(&self) -> usize {
        self.rows().len() + usize::from(matches!(self.screen(), Screen::Home))
    }

    pub fn visible_rows(&self) -> usize {
        match self.screen() {
            Screen::Home => 6,
            Screen::Book(_) => 4,
            Screen::Local => 4,
            Screen::Search => 5,
            _ => {
                let item_rows = self.rows().first().is_some_and(|r| r.item.is_some() || !r.sub.is_empty());
                let h = 240 - 20 - 16;
                (h / if item_rows { ITEM_ROW_H } else { ROW_H }) as usize
            }
        }
    }

    fn push(&mut self, s: Screen) {
        let mut ls = ListState::default();
        if let Screen::Chapters(id) = &s {
            if let Some((_, it)) = self.item(id) {
                ls.sel = it.chapter_at(self.pos_of(id));
            }
        }
        if s == Screen::Search && self.search.is_none() {
            self.search = Some(SearchState { entry: TextEntry::new(TextField::new(false, 40)), typing: true, hits: Vec::new(), query: String::new() });
        }
        if s == Screen::Search {
            if let Some(ss) = self.search.as_mut() {
                ss.typing = ss.hits.is_empty();
            }
        }
        if s == Screen::Local {
            if let Ok(st) = serde_json::from_value::<StorageInfo>(self.be.req(Req::Storage)) {
                self.storage = st;
            }
        }
        self.stack.push(Frame { screen: s, ls });
        let (len, vis) = (self.list_len(), self.visible_rows());
        self.stack.last_mut().unwrap().ls.scroll_into_view(len, vis);
        self.dirty = true;
    }

    fn pop(&mut self) -> bool {
        if self.stack.len() <= 1 {
            return false;
        }
        self.stack.pop();
        self.dirty = true;
        true
    }

    fn open_now(&mut self) {
        if self.st.item_id.is_empty() {
            self.toast("Nothing in the player");
            return;
        }
        if let Some(i) = self.stack.iter().position(|f| f.screen == Screen::Now) {
            self.stack.truncate(i + 1);
            self.dirty = true;
        } else {
            self.push(Screen::Now);
        }
    }

    fn act(&mut self, a: Act) {
        match a {
            Act::None => {}
            Act::Open(Screen::Now) => self.open_now(),
            Act::Open(s) => self.push(s),
            Act::Play(id) => {
                let v = self.send(Req::Play { item_id: id, pos_ms: None });
                if v["ok"] == true {
                    self.open_now();
                }
            }
            Act::PlayAt(id, pos) => {
                let v = if self.st.item_id == id {
                    self.send(Req::Seek { pos_ms: pos });
                    if self.st.state != "playing" {
                        self.send(Req::Toggle)
                    } else {
                        Value::Bool(true)
                    }
                } else {
                    self.send(Req::Play { item_id: id, pos_ms: Some(pos) })
                };
                if v.get("ok") != Some(&Value::Bool(false)) {
                    self.open_now();
                }
            }
            Act::Finished(id, f) => {
                self.send(Req::Finished { item_id: id, finished: f });
                self.toast(if f { "Marked finished" } else { "Marked not finished" });
            }
            Act::AskRemove(id) => {
                let Some((_, it)) = self.item(&id) else { return };
                self.confirm = Some(Confirm {
                    title: "Remove from ZPOD?".into(),
                    lines: vec![it.title.clone(), format!("{} moves to the trash", fmt_bytes(it.bytes)), "Listening position is kept".into()],
                    ok: "remove".into(),
                    req: vec![Req::Remove { item_id: id }],
                });
                self.dirty = true;
            }
            Act::AskRemoveFinished => {
                let fin = self.filtered(&Filter::Finished);
                let b: u64 = fin.iter().map(|&i| self.lib.items[i].bytes).sum();
                self.confirm = Some(Confirm {
                    title: format!("Remove {} finished?", fin.len()),
                    lines: vec![format!("{} moves to the trash", fmt_bytes(b)), "Empty the trash to free the space".into()],
                    ok: "remove".into(),
                    req: fin.iter().map(|&i| Req::Remove { item_id: self.lib.items[i].id.clone() }).collect(),
                });
                self.dirty = true;
            }
            Act::AskEmptyTrash => {
                self.confirm = Some(Confirm {
                    title: "Empty the trash?".into(),
                    lines: vec![format!("{} in {} items", fmt_bytes(self.storage.trash_bytes), self.storage.trash_items), "This deletes them for good".into()],
                    ok: "delete".into(),
                    req: vec![Req::EmptyTrash],
                });
                self.dirty = true;
            }
            Act::Setting(n) => {
                let mut s: Settings = self.lib.settings.clone();
                let next = |v: &[u32], cur: u32| v[(v.iter().position(|&x| x == cur).map_or(0, |i| i + 1)) % v.len()];
                match n {
                    0 => s.skip_back_s = next(&SKIP_BACK_CHOICES, s.skip_back_s),
                    1 => s.skip_fwd_s = next(&SKIP_FWD_CHOICES, s.skip_fwd_s),
                    2 => s.smart_rewind = !s.smart_rewind,
                    3 => {
                        let i = SPEED_CHOICES.iter().position(|&x| (x - s.default_speed).abs() < 0.01).map_or(0, |i| i + 1);
                        s.default_speed = SPEED_CHOICES[i % SPEED_CHOICES.len()];
                    }
                    4 => s.volume = if s.volume >= 100 { 40 } else { s.volume + 10 },
                    _ => {}
                }
                self.send(Req::Settings { settings: s });
            }
            Act::Rescan => {
                self.send(Req::Rescan);
                self.toast(&format!("{} items", self.lib.items.len()));
            }
        }
    }

    /// A button. Returns false to leave the app.
    pub fn key(&mut self, k: Key, repeat: bool) -> bool {
        self.dirty = true;
        if let Some(c) = self.confirm.take() {
            match k {
                Key::Ok | Key::Circle | Key::Right => {
                    for r in c.req {
                        self.send(r);
                    }
                    self.refresh(true);
                    self.toast("Done");
                }
                Key::Cross | Key::Left => {}
                _ => self.confirm = Some(c),
            }
            return true;
        }
        if k == Key::PlayPause {
            if self.st.item_id.is_empty() {
                // nothing loaded: start the selected/continue item
                if let Some(id) = self.lib.items.iter().find(|i| i.id == self.lib.current).map(|i| i.id.clone()) {
                    self.act(Act::Play(id));
                }
            } else {
                self.send(Req::Toggle);
            }
            return true;
        }
        if matches!(self.screen(), Screen::Now) {
            return self.key_now(k, repeat);
        }
        if matches!(self.screen(), Screen::Search) && self.search.as_ref().is_some_and(|s| s.typing) {
            return self.key_search(k);
        }
        let (len, vis) = (self.list_len(), self.visible_rows());
        let home = matches!(self.screen(), Screen::Home);
        match k {
            Key::Up | Key::Down => {
                let d = if k == Key::Up { -1 } else { 1 };
                let f = self.stack.last_mut().unwrap();
                if repeat {
                    f.ls.page(d, len, vis);
                } else {
                    f.ls.step(d, len, vis);
                }
            }
            Key::Left | Key::Cross => {
                if !self.pop() {
                    return !matches!(k, Key::Cross);
                }
            }
            Key::Triangle => self.open_now(),
            Key::Square => {
                if matches!(self.screen(), Screen::Search) {
                    if let Some(s) = self.search.as_mut() {
                        s.typing = true;
                    }
                } else {
                    self.push(Screen::Search);
                }
            }
            Key::Ok | Key::Right | Key::Circle => {
                let sel = self.stack.last().unwrap().ls.sel;
                let act = if home {
                    if sel == 0 {
                        if self.st.item_id.is_empty() && self.lib.current.is_empty() {
                            Some(Act::Open(Screen::Browse))
                        } else if self.st.state == "playing" {
                            Some(Act::Open(Screen::Now))
                        } else {
                            let id = if self.st.item_id.is_empty() { self.lib.current.clone() } else { self.st.item_id.clone() };
                            Some(Act::Play(id))
                        }
                    } else {
                        self.rows().get(sel - 1).and_then(|r| r.act.clone())
                    }
                } else {
                    self.rows().get(sel).and_then(|r| r.act.clone())
                };
                if let Some(a) = act {
                    self.act(a);
                }
            }
            _ => {}
        }
        true
    }

    fn key_now(&mut self, k: Key, repeat: bool) -> bool {
        let s = self.lib.settings.clone();
        match k {
            Key::Up | Key::Down => {
                self.send(Req::SpeedStep { delta: if k == Key::Up { 0.1 } else { -0.1 } });
                self.speed_shown = Some(Instant::now());
            }
            Key::Left => {
                self.send(Req::Skip { delta_ms: -(s.skip_back_s as i64 * 1000) });
            }
            Key::Right => {
                self.send(Req::Skip { delta_ms: s.skip_fwd_s as i64 * 1000 });
            }
            Key::Ok => {
                let id = self.st.item_id.clone();
                if !repeat {
                    self.push(Screen::Chapters(id));
                }
            }
            Key::Circle => {
                if self.st.back_to_ms.is_some() {
                    self.send(Req::BackTo);
                    self.toast("Back");
                } else {
                    let id = self.st.item_id.clone();
                    self.push(Screen::Book(id));
                }
            }
            Key::Triangle => {
                let v = self.send(Req::Bookmark { note: String::new() });
                if v["ok"] == true {
                    let p = v["bookmark"]["pos_ms"].as_u64().unwrap_or(self.st.pos_ms);
                    self.toast(&format!("Bookmark {}", fmt_clock(p)));
                    self.refresh(false);
                }
            }
            Key::Square => {
                if repeat {
                    return true;
                }
                if matches!(self.st.sleep, SleepMode::Minutes { .. }) && self.st.sleep_left_s <= 30 {
                    self.send(Req::SleepExtend);
                } else {
                    self.send(Req::SleepCycle);
                }
                let msg = match self.st.sleep {
                    SleepMode::Off => "Sleep off".to_string(),
                    SleepMode::Minutes { min } => format!("Sleep in {min} min"),
                    SleepMode::EndOfChapter => "Sleep at chapter end".into(),
                };
                self.toast(&msg);
            }
            Key::Cross => {
                if !self.pop() {
                    return false;
                }
            }
            _ => {}
        }
        true
    }

    fn key_search(&mut self, k: Key) -> bool {
        let p = match k {
            Key::Up => Pad::Up,
            Key::Down => Pad::Down,
            Key::Left => Pad::Left,
            Key::Right => Pad::Right,
            Key::Ok | Key::Circle => Pad::Select,
            Key::Cross => Pad::Back,
            Key::Square => Pad::NextSet,
            // Triangle: show the matches (the field is never masked)
            Key::Triangle => {
                let s = self.search.as_mut().unwrap();
                if s.hits.is_empty() {
                    self.toast("No matches");
                } else {
                    s.typing = false;
                    self.stack.last_mut().unwrap().ls = ListState::default();
                }
                return true;
            }
            _ => return true,
        };
        let s = self.search.as_mut().unwrap();
        match s.entry.pad(p) {
            Outcome::Cancel => {
                self.search = None;
                self.pop();
            }
            Outcome::Submit => {
                if s.hits.is_empty() {
                    self.toast("No matches");
                } else {
                    s.typing = false;
                    let f = self.stack.last_mut().unwrap();
                    f.ls = ListState::default();
                }
            }
            Outcome::WantKeyboard => self.toast("USB keyboard: plug it in, then type"),
            _ => {
                let q = s.entry.field.as_str().to_string();
                if q != s.query {
                    s.hits = self.index.query(&q, 50);
                    s.query = q;
                }
            }
        }
        true
    }

    /// The selected row index on the current list (Home: 0 = the card).
    pub fn sel(&self) -> &ListState {
        &self.stack.last().unwrap().ls
    }
}

pub fn fmt_speed(s: f32) -> String {
    let t = format!("{:.2}", s);
    let t = t.trim_end_matches('0').trim_end_matches('.');
    let t = if t.contains('.') { t.to_string() } else { format!("{t}.0") };
    format!("{t}x")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::{NoMpd, Player};
    use crate::engine::{self, tests::write_wav, NullSink};
    use crate::library::tests::tmp;

    struct InProc(Player);
    impl Backend for InProc {
        fn req(&mut self, r: Req) -> Value {
            self.0.handle(r)
        }
    }

    fn app(name: &str) -> (App, std::path::PathBuf) {
        let d = tmp(name);
        let root = d.join("spoken");
        for (dir, yaml) in [
            ("Iain Banks/Excession (1996)", "item_id: ex\ntitle: Excession\ndc:\n  creator: Iain M. Banks\nkind: audiobook\npart_of:\n  name: Culture\n  volume: 5\nspoken:\n  narrators:\n  - Peter Kenny\n"),
            ("Iain Banks/Consider Phlebas (1987)", "item_id: cp\ntitle: Consider Phlebas\ndc:\n  creator: Iain M. Banks\nkind: audiobook\npart_of:\n  name: Culture\n  volume: 1\n"),
            ("Monty Python/Live at Drury Lane (1974)", "item_id: mp\ntitle: Live at Drury Lane\ndc:\n  creator: Monty Python\nkind: spoken-word-album\n"),
        ] {
            write_wav(&root.join(dir).join("01.wav"), 8000, 2.0);
            write_wav(&root.join(dir).join("02.wav"), 8000, 2.0);
            std::fs::write(root.join(dir).join("item.yaml"), yaml).unwrap();
        }
        let p = Player::new(root, d.join("state"), Box::new(|r| Ok(Box::new(NullSink::new(r, true)) as Box<dyn engine::Sink>)), Box::new(NoMpd));
        let mut a = App::new(Box::new(InProc(p)));
        a.refresh(true);
        (a, d)
    }

    #[test]
    fn browse_play_bookmark_search_remove() {
        let (mut a, d) = app("ui");
        assert_eq!(a.lib.items.len(), 3);
        // Home: card + 6 rows; open Browse > Series > Culture: ordered by volume
        a.key(Key::Down, false);
        a.key(Key::Down, false);
        a.key(Key::Ok, false);
        assert_eq!(*a.screen(), Screen::Browse);
        let rows = a.rows();
        assert_eq!(rows[0].title, "Authors");
        assert_eq!(rows[1].title, "Series");
        a.key(Key::Down, false);
        a.key(Key::Ok, false);
        assert_eq!(*a.screen(), Screen::Groups(Group::Series));
        a.key(Key::Ok, false);
        let titles: Vec<_> = a.rows().iter().map(|r| r.title.clone()).collect();
        assert_eq!(titles, ["Consider Phlebas", "Excession"]);
        // book page > Play: Now listening
        a.key(Key::Ok, false);
        assert_eq!(*a.screen(), Screen::Book("cp".into()));
        assert_eq!(a.rows()[0].title, "Play");
        a.key(Key::Ok, false);
        assert_eq!(*a.screen(), Screen::Now);
        assert_eq!(a.st.state, "playing");
        // speed on Up, bookmark on Triangle, pause on Play
        a.key(Key::Up, false);
        assert!((a.st.speed - 1.1).abs() < 0.01);
        a.key(Key::PlayPause, false);
        assert_eq!(a.st.state, "paused");
        a.key(Key::Triangle, false);
        assert_eq!(a.lib.bookmarks.len(), 1);
        assert!(a.toast_left().unwrap().starts_with("Bookmark"));
        // OK = chapters, current one marked
        a.key(Key::Ok, false);
        assert!(matches!(a.screen(), Screen::Chapters(_)));
        assert!(a.rows()[0].mark);
        a.key(Key::Down, false);
        a.key(Key::Ok, false);
        assert_eq!(*a.screen(), Screen::Now);
        assert_eq!(a.st.chapter, 1);
        // Home lists it under Continue listening
        while a.stack.len() > 1 {
            a.key(Key::Cross, false);
        }
        assert_eq!(a.rows()[0].right, "1");
        // Sleep cycles on Square
        a.key(Key::Triangle, false);
        a.key(Key::Square, false);
        assert_eq!(a.st.sleep, SleepMode::Minutes { min: 10 });
        a.key(Key::Cross, false);
        // search "phleb" (typed straight into the field)
        a.key(Key::Square, false);
        assert_eq!(*a.screen(), Screen::Search);
        for c in "phleb".chars() {
            a.search.as_mut().unwrap().entry.field.apply(zpod_ui::textfield::Edit::Insert(c));
        }
        a.key(Key::Right, false);
        a.key(Key::Left, false); // any move refreshes the hits
        assert_eq!(a.search.as_ref().unwrap().hits.len(), 1);
        // remove from ZPOD via its book page, with a confirm
        a.search = None;
        a.key(Key::Cross, false);
        a.stack.truncate(1);
        a.act(Act::Open(Screen::Items(Filter::In(Group::Authors, "Monty Python".into()))));
        a.act(Act::Open(Screen::Book("mp".into())));
        let n = a.rows().len();
        a.stack.last_mut().unwrap().ls.sel = n - 1;
        a.key(Key::Ok, false);
        assert!(a.confirm.is_some());
        a.key(Key::Ok, false);
        assert_eq!(a.lib.items.len(), 2);
        assert_eq!(*a.screen(), Screen::Home, "the removed book's page closes, and so does its now-empty author page");
        assert!(a.storage.trash_bytes > 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn speed_format() {
        assert_eq!(fmt_speed(1.0), "1.0x");
        assert_eq!(fmt_speed(1.25), "1.25x");
        assert_eq!(fmt_speed(1.6), "1.6x");
    }
}
