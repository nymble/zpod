// Copyright (C) 2026 Paul Lambert
// SPDX-License-Identifier: GPL-3.0-or-later OR LicenseRef-Commercial
//! The on-device spoken library: item folders under the spoken root
//! (`/data/media/spoken/<Creator>/<Title>/`), read from the Librarian's
//! sidecars when present (`item.yaml`, `probe.tsv`, `Extras/chapters.tsv`,
//! `cover.jpg`), otherwise from folder and file names.
//!
//! An item is one timeline over its audio files in play order; chapters are
//! positions on that timeline (from `chapters.tsv`, else one per file).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::meta::{parse_tsv, parse_yaml};

pub const AUDIO_EXTS: &[&str] = &["mp3", "m4a", "m4b", "aac", "flac", "ogg", "oga", "opus", "wav"];

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct FileEntry {
    /// Relative to the item folder.
    pub rel: String,
    pub dur_ms: u64,
    pub bytes: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Chapter {
    pub title: String,
    /// Item timeline.
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub creator: String,
    pub narrators: Vec<String>,
    pub series: String,
    pub volume: String,
    pub kind: String,
    pub genres: Vec<String>,
    pub year: String,
    pub description: String,
    /// Item folder relative to the spoken root.
    pub dir: String,
    pub files: Vec<FileEntry>,
    pub chapters: Vec<Chapter>,
    pub duration_ms: u64,
    /// All files in the folder (audio, sidecars, cover).
    pub bytes: u64,
    /// Unix seconds the folder appeared (its mtime).
    pub added: u64,
    /// Cover file relative to the item folder.
    pub cover: Option<String>,
    /// Why it cannot be played (empty = playable).
    pub problem: String,
    /// Resume where you stopped (false: always start at the beginning).
    /// `player.resume` in item.yaml; Librarian default: off for spoken-word albums.
    pub resume: bool,
    /// `player.default_speed` in item.yaml (the item's own default).
    #[serde(default)]
    pub default_speed: Option<f32>,
}

impl Item {
    /// (file index, offset in that file) for an item-timeline position.
    pub fn locate(&self, pos_ms: u64) -> (usize, u64) {
        let mut base = 0;
        for (i, f) in self.files.iter().enumerate() {
            if pos_ms < base + f.dur_ms || i + 1 == self.files.len() {
                return (i, pos_ms.saturating_sub(base).min(f.dur_ms));
            }
            base += f.dur_ms;
        }
        (0, 0)
    }
    /// Item-timeline start of file `i`.
    pub fn file_start(&self, i: usize) -> u64 {
        self.files.iter().take(i).map(|f| f.dur_ms).sum()
    }
    /// Index of the chapter containing `pos_ms`.
    pub fn chapter_at(&self, pos_ms: u64) -> usize {
        match self.chapters.iter().rposition(|c| c.start_ms <= pos_ms) {
            Some(i) => i,
            None => 0,
        }
    }
    pub fn path(&self, root: &Path) -> PathBuf {
        root.join(&self.dir)
    }
    /// "Title" or "Series 2: Title" style sort key.
    pub fn sort_title(&self) -> String {
        sort_key(&self.title)
    }
}

/// Case-insensitive, leading article removed, numbers padded (natural sort).
pub fn sort_key(s: &str) -> String {
    let l = s.trim().to_lowercase();
    let l = ["the ", "a ", "an "].iter().find_map(|a| l.strip_prefix(a)).map(|s| s.to_string()).unwrap_or(l);
    natural_key(&l)
}

/// Pad every run of digits to 8 places so "Part 2" < "Part 10".
pub fn natural_key(s: &str) -> String {
    let mut out = String::new();
    let mut digits = String::new();
    for c in s.chars() {
        if c.is_ascii_digit() {
            digits.push(c);
        } else {
            if !digits.is_empty() {
                out.push_str(&format!("{:0>8}", digits));
                digits.clear();
            }
            out.push(c);
        }
    }
    if !digits.is_empty() {
        out.push_str(&format!("{:0>8}", digits));
    }
    out
}

fn is_audio(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| AUDIO_EXTS.contains(&e.to_ascii_lowercase().as_str()))
}

fn skip_name(n: &str) -> bool {
    n.starts_with('.') || n.starts_with('_') || n.starts_with('@')
}

/// Audio files under an item folder (recursively, skipping Extras and hidden folders), relative paths.
fn audio_files(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    fn walk(base: &Path, d: &Path, out: &mut Vec<String>, depth: u32) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if skip_name(&name) {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if depth < 2 && !name.eq_ignore_ascii_case("Extras") {
                    walk(base, &p, out, depth + 1);
                }
            } else if ft.is_file() && is_audio(&p) {
                if let Ok(r) = p.strip_prefix(base) {
                    out.push(r.to_string_lossy().to_string());
                }
            }
        }
    }
    walk(dir, dir, &mut out, 0);
    out.sort_by_key(|r| natural_key(&r.to_lowercase()));
    out
}

fn dir_bytes(dir: &Path) -> u64 {
    let mut n = 0;
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    for e in rd.flatten() {
        let Ok(md) = e.metadata() else { continue };
        if md.is_dir() {
            n += dir_bytes(&e.path());
        } else {
            n += md.len();
        }
    }
    n
}

/// Durations not in `probe.tsv` are asked from `probe` (decoder) and kept in `cache`
/// (key "<item dir>/<rel>:<bytes>").
pub type DurationProbe<'a> = &'a mut dyn FnMut(&Path) -> Option<u64>;

pub fn scan(root: &Path, cache: &mut BTreeMap<String, u64>, probe: DurationProbe) -> Vec<Item> {
    let mut dirs = Vec::new();
    find_items(root, root, 0, &mut dirs);
    let mut items: Vec<Item> = dirs.iter().filter_map(|d| load_item(root, d, cache, probe)).collect();
    // two folders with the same item_id: keep the first, flag the rest
    let mut seen = BTreeMap::new();
    for it in items.iter_mut() {
        if let Some(prev) = seen.insert(it.id.clone(), it.dir.clone()) {
            it.problem = format!("same item as {prev}");
            it.id = format!("dir:{}", it.dir);
        }
    }
    items.sort_by_key(|i| (sort_key(&i.creator), i.sort_title()));
    items
}

fn find_items(root: &Path, d: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    if depth > 0 {
        if d.join("item.yaml").is_file() || !audio_files_shallow(d).is_empty() {
            out.push(d.to_path_buf());
            return;
        }
    }
    if depth >= 3 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(d) else { return };
    let mut subs: Vec<PathBuf> = rd
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .filter(|e| !skip_name(&e.file_name().to_string_lossy()))
        .map(|e| e.path())
        .collect();
    subs.sort();
    for s in subs {
        find_items(root, &s, depth + 1, out);
    }
}

fn audio_files_shallow(d: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(d)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_file() && is_audio(p)).collect())
        .unwrap_or_default()
}

fn clean_title_from_file(rel: &str) -> String {
    let stem = Path::new(rel).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    stem.replace('_', " ").trim().to_string()
}

pub fn load_item(root: &Path, dir: &Path, cache: &mut BTreeMap<String, u64>, probe: DurationProbe) -> Option<Item> {
    let rel_dir = dir.strip_prefix(root).ok()?.to_string_lossy().to_string();
    let y = std::fs::read_to_string(dir.join("item.yaml")).map(|t| parse_yaml(&t)).unwrap_or_default();
    let folder = dir.file_name()?.to_string_lossy().to_string();
    let parent = dir.parent().and_then(|p| p.strip_prefix(root).ok()).map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    let mut it = Item {
        id: y.first(&["item_id"]).unwrap_or_else(|| format!("dir:{rel_dir}")),
        title: y.first(&["title", "dc.title"]).unwrap_or_else(|| strip_year(&folder)),
        creator: y
            .first(&["dc.creator", "creator", "authors", "creators", "author"])
            .unwrap_or_else(|| if parent.is_empty() { String::new() } else { parent.clone() }),
        narrators: y.list("spoken.narrators"),
        series: y.first(&["part_of.name"]).unwrap_or_default(),
        volume: y.first(&["part_of.volume"]).unwrap_or_default(),
        kind: y.first(&["kind"]).unwrap_or_else(|| "audiobook".into()),
        genres: {
            let mut g = y.list("genres");
            for c in y.list("categories") {
                if !g.contains(&c) {
                    g.push(c);
                }
            }
            g
        },
        year: y.first(&["dc.date", "year"]).map(|d| d.chars().take(4).collect()).unwrap_or_else(|| year_of(&folder)),
        description: y.first(&["description", "dc.description"]).unwrap_or_default(),
        dir: rel_dir.clone(),
        added: std::fs::metadata(dir).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0),
        bytes: dir_bytes(dir),
        ..Default::default()
    };
    it.default_speed = y.str("player.default_speed").and_then(|v| v.parse::<f32>().ok()).filter(|v| (0.5..=3.0).contains(v));
    it.resume = match y.str("player.resume") {
        Some("off") | Some("false") | Some("no") => false,
        Some("on") | Some("true") | Some("yes") => true,
        // "auto" or missing: Librarian default, off for spoken-word albums
        _ => it.kind != "spoken-word-album",
    };
    // cover
    for c in ["cover.jpg", "cover.jpeg", "folder.jpg", "cover.png", "folder.png"] {
        if dir.join(c).is_file() {
            it.cover = Some(c.to_string());
            break;
        }
    }
    if it.cover.is_none() {
        if let Ok(rd) = std::fs::read_dir(dir) {
            let mut fronts: Vec<String> = rd
                .flatten()
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| n.to_lowercase().starts_with("front") && (n.to_lowercase().ends_with(".jpg") || n.to_lowercase().ends_with(".png")))
                .collect();
            fronts.sort();
            it.cover = fronts.into_iter().next();
        }
    }
    // files, in play order: chapters.tsv order first, then the rest
    let found = audio_files(dir);
    let chap_rows = std::fs::read_to_string(dir.join("Extras/chapters.tsv")).map(|t| parse_tsv(&t)).unwrap_or_default();
    let mut order: Vec<String> = Vec::new();
    for r in &chap_rows {
        let f = r.get("file").cloned().unwrap_or_default();
        if !f.is_empty() && f != "*" && found.contains(&f) && !order.contains(&f) {
            order.push(f);
        }
    }
    for f in &found {
        if !order.contains(f) {
            order.push(f.clone());
        }
    }
    let probe_rows = std::fs::read_to_string(dir.join("probe.tsv")).map(|t| parse_tsv(&t)).unwrap_or_default();
    let probed: BTreeMap<String, u64> = probe_rows
        .iter()
        .filter_map(|r| Some((r.get("path")?.clone(), r.get("duration_ms")?.parse().ok()?)))
        .collect();
    for rel in order {
        let p = dir.join(&rel);
        let bytes = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
        let key = format!("{rel_dir}/{rel}:{bytes}");
        let dur = match probed.get(&rel) {
            Some(&d) if d > 0 => d,
            _ => match cache.get(&key) {
                Some(&d) => d,
                None => {
                    let d = probe(&p).unwrap_or(0);
                    if d > 0 {
                        cache.insert(key, d);
                    }
                    d
                }
            },
        };
        it.files.push(FileEntry { rel, dur_ms: dur, bytes });
    }
    it.duration_ms = it.files.iter().map(|f| f.dur_ms).sum();
    // chapters
    let mut chaps: Vec<Chapter> = Vec::new();
    for r in &chap_rows {
        let f = r.get("file").cloned().unwrap_or_default();
        let start: u64 = r.get("start_ms").and_then(|s| s.trim().parse().ok()).unwrap_or(0);
        let base = if f.is_empty() || f == "*" {
            Some(0)
        } else {
            it.files.iter().position(|x| x.rel == f).map(|i| it.file_start(i))
        };
        if let Some(b) = base {
            let title = r.get("title").cloned().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| format!("Chapter {}", chaps.len() + 1));
            chaps.push(Chapter { title, start_ms: b + start, end_ms: 0 });
        }
    }
    if chaps.is_empty() {
        if it.files.len() == 1 {
            chaps.push(Chapter { title: it.title.clone(), start_ms: 0, end_ms: 0 });
        } else {
            for (i, f) in it.files.iter().enumerate() {
                chaps.push(Chapter { title: clean_title_from_file(&f.rel), start_ms: it.file_start(i), end_ms: 0 });
            }
        }
    }
    chaps.sort_by_key(|c| c.start_ms);
    chaps.dedup_by_key(|c| c.start_ms);
    for i in 0..chaps.len() {
        chaps[i].end_ms = if i + 1 < chaps.len() { chaps[i + 1].start_ms } else { it.duration_ms };
    }
    it.chapters = chaps;
    if it.files.is_empty() {
        it.problem = "no audio files".into();
    } else if it.duration_ms == 0 {
        it.problem = "cannot read the audio".into();
    }
    Some(it)
}

fn year_of(folder: &str) -> String {
    // "Title (2002)"
    if let (Some(a), Some(b)) = (folder.rfind('('), folder.rfind(')')) {
        let y = &folder[a + 1..b];
        if y.len() >= 4 && y[..4].chars().all(|c| c.is_ascii_digit()) {
            return y[..4].to_string();
        }
    }
    String::new()
}

fn strip_year(folder: &str) -> String {
    match folder.rfind(" (") {
        Some(i) if !year_of(folder).is_empty() => folder[..i].to_string(),
        _ => folder.to_string(),
    }
}

pub fn fmt_dur(ms: u64) -> String {
    let s = ms / 1000;
    let (h, m) = (s / 3600, (s / 60) % 60);
    if h > 0 {
        format!("{h}h {m:02}m")
    } else {
        format!("{m}m")
    }
}

/// h:mm:ss or m:ss
pub fn fmt_clock(ms: u64) -> String {
    let s = ms / 1000;
    let (h, m, sec) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{sec:02}")
    } else {
        format!("{m}:{sec:02}")
    }
}

pub fn fmt_bytes(b: u64) -> String {
    let b = b as f64;
    if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.0} MB", b / 1e6)
    } else {
        format!("{:.0} KB", b / 1e3)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("spoken-test-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn touch(p: &Path, n: usize) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, vec![0u8; n]).unwrap();
    }

    #[test]
    fn scans_catalog_and_loose_folders() {
        let root = tmp("scan");
        let a = root.join("Richard K. Morgan/Altered Carbon (2002)");
        touch(&a.join("AC 02 of 3.mp3"), 10);
        touch(&a.join("AC 01 of 3.mp3"), 10);
        touch(&a.join("AC 10 of 3.mp3"), 10);
        touch(&a.join("cover.jpg"), 5);
        std::fs::write(a.join("item.yaml"), "item_id: abc\ntitle: Altered Carbon\ndc:\n  creator: Richard K. Morgan\n  date: '2002'\npart_of:\n  name: Takeshi Kovacs\n  volume: 1\nspoken:\n  narrators:\n  - Todd McLaren\ngenres:\n- sci-fi\n").unwrap();
        std::fs::write(
            a.join("probe.tsv"),
            "path\tsha256\tduration_ms\nAC 01 of 3.mp3\tx\t1000\nAC 02 of 3.mp3\tx\t2000\nAC 10 of 3.mp3\tx\t3000\n",
        )
        .unwrap();
        let b = root.join("Loose Author/Some Talk (1999)");
        touch(&b.join("talk.mp3"), 10);
        touch(&root.join("_Staging/x/y.mp3"), 1);
        touch(&root.join(".trash/2026-12-01/z/z.mp3"), 1);
        let mut cache = BTreeMap::new();
        let mut probes = 0;
        let items = scan(&root, &mut cache, &mut |_p| {
            probes += 1;
            Some(4242)
        });
        assert_eq!(items.len(), 2, "{items:?}");
        let ac = items.iter().find(|i| i.id == "abc").unwrap();
        assert_eq!(ac.files.iter().map(|f| f.rel.as_str()).collect::<Vec<_>>(), ["AC 01 of 3.mp3", "AC 02 of 3.mp3", "AC 10 of 3.mp3"]);
        assert_eq!(ac.duration_ms, 6000);
        assert_eq!(ac.chapters.len(), 3);
        assert_eq!(ac.chapters[2].start_ms, 3000);
        assert_eq!(ac.chapters[2].end_ms, 6000);
        assert_eq!(ac.creator, "Richard K. Morgan");
        assert_eq!(ac.series, "Takeshi Kovacs");
        assert_eq!(ac.narrators, ["Todd McLaren"]);
        assert_eq!(ac.year, "2002");
        assert_eq!(ac.cover.as_deref(), Some("cover.jpg"));
        assert_eq!(ac.locate(2500), (1, 1500));
        assert_eq!(ac.locate(9999), (2, 3000));
        assert_eq!(ac.chapter_at(3000), 2);
        let loose = items.iter().find(|i| i.title == "Some Talk").unwrap();
        assert_eq!(loose.creator, "Loose Author");
        assert_eq!(loose.year, "1999");
        assert_eq!(loose.id, "dir:Loose Author/Some Talk (1999)");
        assert_eq!(loose.duration_ms, 4242);
        assert_eq!(probes, 1);
        // the cache answers the second scan
        let _ = scan(&root, &mut cache, &mut |_p| panic!("probed again"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn chapters_tsv_sets_order_and_titles() {
        let root = tmp("chap");
        let a = root.join("Susan Wille/Bisbee");
        for f in ["t1.m4a", "t10.m4a", "t2.m4a"] {
            touch(&a.join(f), 10);
        }
        std::fs::create_dir_all(a.join("Extras")).unwrap();
        std::fs::write(a.join("Extras/chapters.tsv"), "file\tstart_ms\ttitle\tend_ms\nt10.m4a\t0\tTen\nt2.m4a\t0\tTwo\nt2.m4a\t500\tTwo b\n").unwrap();
        let mut cache = BTreeMap::new();
        let items = scan(&root, &mut cache, &mut |_| Some(1000));
        let it = &items[0];
        assert_eq!(it.files.iter().map(|f| f.rel.as_str()).collect::<Vec<_>>(), ["t10.m4a", "t2.m4a", "t1.m4a"]);
        assert_eq!(it.chapters.iter().map(|c| (c.title.as_str(), c.start_ms)).collect::<Vec<_>>(), [("Ten", 0), ("Two", 1000), ("Two b", 1500)]);
        assert_eq!(it.chapters[2].end_ms, 3000);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn formatting() {
        assert_eq!(fmt_dur(61_838_700), "17h 10m");
        assert_eq!(fmt_clock(3_723_000), "1:02:03");
        assert_eq!(fmt_clock(83_000), "1:23");
        assert_eq!(sort_key("The Diamond Age"), sort_key("diamond age"));
        assert!(natural_key("part 2") < natural_key("part 10"));
    }
}
