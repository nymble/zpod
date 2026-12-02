// Copyright (C) 2026 Paul Lambert
// SPDX-License-Identifier: GPL-3.0-or-later OR LicenseRef-Commercial
//! Readers for the Librarian's sidecars: a small YAML subset (`item.yaml`)
//! and tab-separated files (`files.tsv`, `probe.tsv`, `Extras/chapters.tsv`).
//!
//! The YAML reader knows only what the catalog writes: `key: value`,
//! nested maps by indentation, `- item` lists (at the key's indent or
//! deeper), single/double-quoted scalars that may wrap onto following
//! lines, `>`/`|` block scalars, `[a, b]` flow lists and `#` comments.
//! Keys are flattened with dots (`dc.creator`, `part_of.name`).

use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Str(String),
    List(Vec<String>),
}

#[derive(Default, Debug)]
pub struct Yaml {
    pub map: BTreeMap<String, Val>,
}

impl Yaml {
    pub fn str(&self, key: &str) -> Option<&str> {
        match self.map.get(key) {
            Some(Val::Str(s)) if !s.is_empty() => Some(s),
            Some(Val::List(v)) => v.first().map(|s| s.as_str()),
            _ => None,
        }
    }
    pub fn list(&self, key: &str) -> Vec<String> {
        match self.map.get(key) {
            Some(Val::List(v)) => v.clone(),
            Some(Val::Str(s)) if !s.is_empty() => vec![s.clone()],
            _ => Vec::new(),
        }
    }
    /// First key that has a non-empty value.
    pub fn first(&self, keys: &[&str]) -> Option<String> {
        keys.iter().find_map(|k| self.str(k)).map(|s| s.to_string())
    }
}

fn unquote(v: &str) -> String {
    let v = v.trim();
    if v.len() >= 2 && v.starts_with('\'') && v.ends_with('\'') {
        return v[1..v.len() - 1].replace("''", "'");
    }
    if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
        return v[1..v.len() - 1].replace("\\\"", "\"").replace("\\n", "\n").replace("\\\\", "\\");
    }
    // strip a trailing comment on plain scalars
    match v.find(" #") {
        Some(i) => v[..i].trim_end().to_string(),
        None => v.to_string(),
    }
}

/// True when a quoted scalar starts on this line but does not end on it.
fn open_quote(v: &str) -> Option<char> {
    let v = v.trim();
    let q = v.chars().next()?;
    if q != '\'' && q != '"' {
        return None;
    }
    let body = &v[1..];
    if q == '\'' {
        // '' is an escaped quote; the scalar is closed by a lone ' at the end
        let stripped = body.replace("''", "");
        if stripped.ends_with('\'') {
            None
        } else {
            Some(q)
        }
    } else if body.ends_with('"') && !body.ends_with("\\\"") {
        None
    } else {
        Some(q)
    }
}

fn flow_list(v: &str) -> Option<Vec<String>> {
    let v = v.trim();
    if v.starts_with('[') && v.ends_with(']') {
        let inner = &v[1..v.len() - 1];
        return Some(inner.split(',').map(unquote).filter(|s| !s.is_empty()).collect());
    }
    None
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

pub fn parse_yaml(text: &str) -> Yaml {
    let mut y = Yaml::default();
    let lines: Vec<&str> = text.lines().collect();
    // stack of (indent, key) for open maps
    let mut stack: Vec<(usize, String)> = Vec::new();
    // the key that the next "- item" lines belong to
    let mut list_key: Option<(usize, String)> = None;
    let mut i = 0;
    while i < lines.len() {
        let raw = lines[i];
        i += 1;
        let t = raw.trim();
        if t.is_empty() || t.starts_with('#') || t == "---" {
            continue;
        }
        let ind = indent_of(raw);
        if let Some(item) = t.strip_prefix("- ").or(if t == "-" { Some("") } else { None }) {
            if let Some((kind, key)) = &list_key {
                if ind >= *kind {
                    // a list of maps ("- name: x"): keep only scalar items
                    if !(item.contains(": ") && !item.starts_with('\'') && !item.starts_with('"')) {
                        let v = unquote(item);
                        match y.map.entry(key.clone()).or_insert(Val::List(Vec::new())) {
                            Val::List(l) => l.push(v),
                            s => *s = Val::List(vec![v]),
                        }
                    }
                    continue;
                }
            }
            continue;
        }
        let Some(colon) = find_key_colon(t) else { continue };
        let k = t[..colon].trim().trim_matches('"').trim_matches('\'').to_string();
        let mut v = t[colon + 1..].trim().to_string();
        while let Some((si, _)) = stack.last() {
            if *si >= ind {
                stack.pop();
            } else {
                break;
            }
        }
        if list_key.as_ref().is_some_and(|(li, _)| ind <= *li) {
            list_key = None;
        }
        let full = if stack.is_empty() {
            k.clone()
        } else {
            let mut s: String = stack.iter().map(|(_, k)| k.as_str()).collect::<Vec<_>>().join(".");
            s.push('.');
            s.push_str(&k);
            s
        };
        if v.is_empty() {
            stack.push((ind, k));
            list_key = Some((ind, full));
            continue;
        }
        if v == ">" || v == "|" || v == ">-" || v == "|-" || v == ">+" || v == "|+" {
            let folded = v.starts_with('>');
            let mut parts = Vec::new();
            while i < lines.len() && (lines[i].trim().is_empty() || indent_of(lines[i]) > ind) {
                parts.push(lines[i].trim().to_string());
                i += 1;
            }
            let s = if folded { parts.join(" ") } else { parts.join("\n") };
            y.map.insert(full, Val::Str(s.trim().to_string()));
            continue;
        }
        if open_quote(&v).is_some() {
            while i < lines.len() {
                let more = lines[i].trim();
                i += 1;
                v.push(' ');
                v.push_str(more);
                if open_quote(&v).is_none() {
                    break;
                }
            }
        }
        if let Some(l) = flow_list(&v) {
            y.map.insert(full, Val::List(l));
        } else if v.starts_with('{') {
            // flow maps ({}) carry nothing we read
        } else {
            y.map.insert(full, Val::Str(unquote(&v)));
        }
    }
    y
}

/// Position of the ':' that ends a mapping key (not inside quotes).
fn find_key_colon(t: &str) -> Option<usize> {
    let b = t.as_bytes();
    let (mut sq, mut dq) = (false, false);
    for (i, &c) in b.iter().enumerate() {
        match c {
            b'\'' if !dq => sq = !sq,
            b'"' if !sq => dq = !dq,
            b':' if !sq && !dq && (i + 1 == b.len() || b[i + 1] == b' ') => return Some(i),
            _ => {}
        }
    }
    None
}

/// A TSV with a header line; `#` lines are comments. Rows as header->value maps.
pub fn parse_tsv(text: &str) -> Vec<BTreeMap<String, String>> {
    let mut out = Vec::new();
    let mut header: Option<Vec<String>> = None;
    for line in text.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        match &header {
            None => header = Some(cols.iter().map(|s| s.trim().to_string()).collect()),
            Some(h) => {
                let mut m = BTreeMap::new();
                for (i, k) in h.iter().enumerate() {
                    m.insert(k.clone(), cols.get(i).map(|s| s.to_string()).unwrap_or_default());
                }
                out.push(m);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ITEM: &str = r#"# media-archive.item/v0.1 sidecar (S1 spoken).
schema: media-archive.item/v0.1
item_id: 77f5c234-7a62-5e6b-80ef-24c916324b93
title: Altered Carbon
kind: audiobook
genres:
- sci-fi
dc:
  title: Altered Carbon
  creator: Richard K. Morgan
  date: '2002'
  subject:
  - sci-fi
  - fiction
  description: 'Richard K. Morgan''s first Takeshi Kovacs novel (2002): in a future
    where minds are stored. Unabridged.'
categories: [sci-fi, noir]
ids: {}
part_of:
  name: Takeshi Kovacs
  volume: 1
spoken:
  narrators:
  - Todd McLaren
  abridged: false
notes: >
  18 MP3 parts
  of 17.2 h
title_sort: "Altered: Carbon"
"#;

    #[test]
    fn reads_catalog_item() {
        let y = parse_yaml(ITEM);
        assert_eq!(y.str("item_id"), Some("77f5c234-7a62-5e6b-80ef-24c916324b93"));
        assert_eq!(y.str("title"), Some("Altered Carbon"));
        assert_eq!(y.list("genres"), vec!["sci-fi"]);
        assert_eq!(y.str("dc.creator"), Some("Richard K. Morgan"));
        assert_eq!(y.str("dc.date"), Some("2002"));
        assert_eq!(y.list("dc.subject"), vec!["sci-fi", "fiction"]);
        assert_eq!(
            y.str("dc.description"),
            Some("Richard K. Morgan's first Takeshi Kovacs novel (2002): in a future where minds are stored. Unabridged.")
        );
        assert_eq!(y.list("categories"), vec!["sci-fi", "noir"]);
        assert_eq!(y.str("part_of.name"), Some("Takeshi Kovacs"));
        assert_eq!(y.str("part_of.volume"), Some("1"));
        assert_eq!(y.list("spoken.narrators"), vec!["Todd McLaren"]);
        assert_eq!(y.str("spoken.abridged"), Some("false"));
        assert_eq!(y.str("notes"), Some("18 MP3 parts of 17.2 h"));
        assert_eq!(y.str("title_sort"), Some("Altered: Carbon"));
        assert!(y.str("ids").is_none());
    }

    #[test]
    fn tsv_with_comments() {
        let t = "# chapters\nfile\tstart_ms\ttitle\tend_ms\na.mp3\t0\tPart 1\t100\nb.mp3\t0\tPart 2\n";
        let r = parse_tsv(t);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0]["title"], "Part 1");
        assert_eq!(r[1]["end_ms"], "");
    }
}
