// Copyright (C) 2026 Paul Lambert
// SPDX-License-Identifier: GPL-3.0-or-later OR LicenseRef-Commercial
//! In-memory search over the on-device library: title, creator, narrators,
//! series, genres, chapter titles. Accent- and case-folded word prefixes;
//! every query word must match somewhere. Ranked title > creator/series >
//! narrator/genre > chapter.

use crate::library::Item;

pub fn fold(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        let c = match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' => 'a',
            'ç' | 'Ç' => 'c',
            'è' | 'é' | 'ê' | 'ë' | 'È' | 'É' | 'Ê' | 'Ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' | 'Ì' | 'Í' | 'Î' | 'Ï' => 'i',
            'ñ' | 'Ñ' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' => 'o',
            'ù' | 'ú' | 'û' | 'ü' | 'Ù' | 'Ú' | 'Û' | 'Ü' => 'u',
            'ý' | 'ÿ' | 'Ý' => 'y',
            c if c.is_alphanumeric() => c.to_ascii_lowercase(),
            '\'' | '’' => continue,
            _ => ' ',
        };
        o.push(c);
    }
    o
}

fn words(s: &str) -> Vec<String> {
    fold(s).split_whitespace().map(String::from).collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub item: usize,
    pub score: u32,
    /// Chapter that matched (when only a chapter title did).
    pub chapter: Option<usize>,
}

struct Doc {
    fields: Vec<(u32, Vec<String>)>,
    chapters: Vec<Vec<String>>,
}

pub struct Index {
    docs: Vec<Doc>,
}

impl Index {
    pub fn build(items: &[Item]) -> Index {
        let docs = items
            .iter()
            .map(|it| Doc {
                fields: vec![
                    (100, words(&it.title)),
                    (60, words(&it.creator)),
                    (60, words(&it.series)),
                    (40, words(&it.narrators.join(" "))),
                    (30, words(&it.genres.join(" "))),
                    (20, words(&it.kind.replace('-', " "))),
                    (20, words(&it.year)),
                ],
                chapters: it.chapters.iter().map(|c| words(&c.title)).collect(),
            })
            .collect();
        Index { docs }
    }

    pub fn query(&self, q: &str, max: usize) -> Vec<Hit> {
        let qw = words(q);
        if qw.is_empty() {
            return Vec::new();
        }
        let mut hits = Vec::new();
        for (i, d) in self.docs.iter().enumerate() {
            let mut total = 0;
            let mut chap = None;
            let mut ok = true;
            for w in &qw {
                let mut best = 0;
                let mut fields = 0;
                for (wt, fw) in &d.fields {
                    let mut f = 0;
                    for x in fw {
                        if x == w {
                            f = f.max(*wt + 5);
                        } else if x.starts_with(w.as_str()) {
                            f = f.max(*wt);
                        }
                    }
                    if f > 0 {
                        fields += 1;
                        best = best.max(f);
                    }
                }
                // matching in more places (title and creator) ranks higher
                if fields > 1 {
                    best += 10 * (fields - 1);
                }
                if best == 0 {
                    for (ci, cw) in d.chapters.iter().enumerate() {
                        if cw.iter().any(|x| x.starts_with(w.as_str())) {
                            best = 10;
                            chap.get_or_insert(ci);
                            break;
                        }
                    }
                }
                if best == 0 {
                    ok = false;
                    break;
                }
                total += best;
            }
            if ok {
                hits.push(Hit { item: i, score: total, chapter: if total >= 20 * qw.len() as u32 { None } else { chap } });
            }
        }
        hits.sort_by(|a, b| b.score.cmp(&a.score).then(a.item.cmp(&b.item)));
        hits.truncate(max);
        hits
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Chapter;

    fn item(title: &str, creator: &str, chapters: &[&str]) -> Item {
        Item {
            title: title.into(),
            creator: creator.into(),
            chapters: chapters.iter().map(|t| Chapter { title: t.to_string(), ..Default::default() }).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn ranks_and_folds() {
        let items = vec![
            item("The Count of Monte Cristo", "Alexandre Dumas", &["Marseilles", "The Château d'If"]),
            item("Monty Python Live", "Monty Python", &[]),
            item("Les Misérables", "Victor Hugo", &["Fantine"]),
        ];
        let ix = Index::build(&items);
        let h = ix.query("mont", 10);
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].item, 1, "title+creator beats title");
        assert_eq!(ix.query("miserables", 5)[0].item, 2);
        assert_eq!(ix.query("chateau", 5), vec![Hit { item: 0, score: 10, chapter: Some(1) }]);
        assert!(ix.query("dumas hugo", 5).is_empty());
        assert_eq!(ix.query("dumas count", 5)[0].item, 0);
        assert!(ix.query("  ", 5).is_empty());
    }
}
