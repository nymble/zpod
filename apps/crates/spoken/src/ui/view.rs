// Copyright (C) 2026 Paul Lambert
// SPDX-License-Identifier: GPL-3.0-or-later OR LicenseRef-Commercial
//! Drawing. Body is y 20..224 (status bar above, hints below).

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;

use embedded_graphics::{
    pixelcolor::Rgb565,
    prelude::*,
    primitives::{PrimitiveStyle, RoundedRectangle, Triangle},
};
use zpod_ui::image::Image565;
use zpod_ui::text::{self, Align};
use zpod_ui::textfield::EntryNote;
use zpod_ui::theme::*;
use zpod_ui::widgets::{self, ListState};
use zpod_ui::{fill, rect, Canvas, Font};

use super::model::{fmt_speed, kind_label, App, RowData, Screen, ITEM_ROW_H, ROW_H};
use crate::library::{fmt_bytes, fmt_clock, fmt_dur, Item};
use crate::proto::SleepMode;

const BODY_Y: i32 = STATUS_H;
const BODY_H: i32 = 240 - STATUS_H - widgets::HINTS_H;

thread_local! {
    static COVERS: RefCell<HashMap<(String, u32), Option<Image565>>> = RefCell::new(HashMap::new());
}

fn decode_cover(path: &Path, size: u32) -> Option<Image565> {
    let data = std::fs::read(path).ok()?;
    if data.starts_with(&[0xFF, 0xD8]) {
        let mut d = jpeg_decoder::Decoder::new(&data[..]);
        d.read_info().ok()?;
        let info = d.info()?;
        if info.width as u64 * info.height as u64 > 16_000_000 {
            return None;
        }
        d.scale(size as u16, size as u16).ok()?;
        let px = d.decode().ok()?;
        let info = d.info()?;
        let rgb: Vec<u8> = match info.pixel_format {
            jpeg_decoder::PixelFormat::RGB24 => px,
            jpeg_decoder::PixelFormat::L8 => px.iter().flat_map(|&l| [l, l, l]).collect(),
            _ => return None,
        };
        return Some(Image565::from_rgb_scaled(&rgb, info.width as u32, info.height as u32, 3, size, size, true));
    }
    let dec = png::Decoder::new(std::io::Cursor::new(data));
    let mut r = dec.read_info().ok()?;
    let mut buf = vec![0; r.output_buffer_size()?];
    let fi = r.next_frame(&mut buf).ok()?;
    let bpp = match fi.color_type {
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        _ => return None,
    };
    if fi.bit_depth != png::BitDepth::Eight {
        return None;
    }
    Some(Image565::from_rgb_scaled(&buf[..fi.buffer_size()], fi.width, fi.height, bpp, size, size, true))
}

/// Cover art (cached), or a coloured tile with initials.
fn cover<D: Canvas>(d: &mut D, app: &App, it: &Item, x: i32, y: i32, size: u32) {
    let key = (it.id.clone(), size);
    let drawn = COVERS.with(|c| {
        let mut c = c.borrow_mut();
        let img = c.entry(key).or_insert_with(|| it.cover.as_ref().and_then(|f| decode_cover(&Path::new(&app.lib.root).join(&it.dir).join(f), size)));
        if let Some(img) = img {
            img.draw(d, x, y);
            true
        } else {
            false
        }
    });
    if drawn {
        return;
    }
    let h = it.title.bytes().fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    let pal = [rgb(70, 40, 110), rgb(30, 80, 120), rgb(110, 50, 40), rgb(30, 100, 70), rgb(100, 80, 20), rgb(60, 60, 90)];
    let bg = pal[(h % pal.len() as u32) as usize];
    fill(d, x, y, size, size, bg);
    let ini: String = it.title.split_whitespace().filter(|w| w.chars().next().is_some_and(|c| c.is_alphanumeric())).take(2).filter_map(|w| w.chars().next()).collect::<String>().to_uppercase();
    let f = if size >= 64 { Font::Huge } else { Font::BodyBold };
    let fh = if size >= 64 { 24 } else { 12 };
    text::draw_aligned(d, f, &ini, x + size as i32 / 2, y + (size as i32 - fh) / 2, Align::Center, WHITE);
}

pub fn draw<D: Canvas>(d: &mut D, app: &mut App) {
    fill(d, 0, BODY_Y, 320, BODY_H as u32, BG);
    match app.screen().clone() {
        Screen::Home => home(d, app),
        Screen::Now => now(d, app),
        Screen::Book(id) => book(d, app, &id),
        Screen::Local => local(d, app),
        Screen::Search if app.search.as_ref().is_some_and(|s| s.typing) => search_entry(d, app),
        _ => {
            let rows = app.rows();
            let item_rows = rows.first().is_some_and(|r| r.item.is_some() || !r.sub.is_empty());
            let rh = if item_rows { ITEM_ROW_H } else { ROW_H };
            if rows.is_empty() {
                let msg = match app.screen() {
                    Screen::Bookmarks(_) => "No bookmarks yet. Triangle adds one while listening.",
                    Screen::Items(_) => "Nothing here yet.",
                    _ => "(empty)",
                };
                text::draw_aligned(d, Font::Body, msg, 160, 110, Align::Center, DIM);
            }
            draw_rows(d, app, &rows, BODY_Y + 2, rh, app.visible_rows(), *app.sel(), 0);
            let open = match app.screen() {
                Screen::Chapters(_) | Screen::Bookmarks(_) => "play",
                Screen::Settings => "change",
                _ => "open",
            };
            let search = if matches!(app.screen(), Screen::Search) { "new search" } else { "search" };
            widgets::hints(d, &[("OK", open), ("X", "back"), ("Tri", "now"), ("Sq", search)]);
        }
    }
    if let Some(c) = &app.confirm {
        let mut lines: Vec<(&str, Rgb565)> = c.lines.iter().map(|l| (l.as_str(), FG)).collect();
        lines.push(("", FG));
        let ok = format!("OK {}   X cancel", c.ok);
        lines.push((ok.as_str(), ACCENT));
        widgets::confirm(d, &c.title, &lines, WARN);
        widgets::hints(d, &[("OK", &c.ok), ("X", "cancel")]);
    }
    if let Some(sp) = app.speed_overlay_left() {
        let s = fmt_speed(sp);
        let r = rect(90, 80, 140, 70);
        let _ = RoundedRectangle::with_equal_corners(r, Size::new(10, 10)).into_styled(PrimitiveStyle::with_fill(PANEL)).draw(d);
        let _ = RoundedRectangle::with_equal_corners(r, Size::new(10, 10)).into_styled(PrimitiveStyle::with_stroke(ACCENT, 2)).draw(d);
        text::draw_aligned(d, Font::Digits32, &s.trim_end_matches('x'), 150, 94, Align::Center, ACCENT);
        text::draw(d, Font::Large, "x", 150 + text::width(Font::Digits32, s.trim_end_matches('x')) / 2 + 4, 110, ACCENT);
        text::draw_aligned(d, Font::Tiny, "speed, pitch kept", 160, 136, Align::Center, DIM);
    }
    if let Some(m) = app.toast_left() {
        widgets::toast(d, m);
    }
}

fn sel_box<D: Canvas>(d: &mut D, x: i32, y: i32, w: i32, h: i32) {
    let _ = RoundedRectangle::with_equal_corners(rect(x, y, w as u32, h as u32), Size::new(4, 4)).into_styled(PrimitiveStyle::with_fill(SEL)).draw(d);
}

/// Rows `ls.top..` at y0; `offset` = list index of rows[0] (Home: the card is 0).
#[allow(clippy::too_many_arguments)]
fn draw_rows<D: Canvas>(d: &mut D, app: &App, rows: &[RowData], y0: i32, rh: i32, visible: usize, ls: ListState, offset: usize) {
    let len = rows.len() + offset;
    let top = ls.top.max(offset);
    let shown = visible.saturating_sub(offset.saturating_sub(ls.top));
    let scroll = len > visible;
    let w = if scroll { 314 } else { 320 };
    for k in 0..shown {
        let idx = top + k;
        if idx >= len {
            break;
        }
        let r = &rows[idx - offset];
        let y = y0 + k as i32 * rh;
        let selected = idx == ls.sel;
        if selected {
            sel_box(d, 2, y + 1, w - 4, rh - 2);
        }
        let mut tx = 10;
        if r.mark {
            fill(d, 4, y + 5, 3, (rh - 10) as u32, ACCENT);
        }
        let it = r.item.and_then(|i| app.lib.items.get(i));
        if let (Some(it), true) = (it, rh >= 34) {
            cover(d, app, it, 10, y + (rh - 32) / 2, 32);
            tx = 50;
        }
        let mut rw = 0;
        if !r.right.is_empty() {
            rw = text::width(Font::Small, &r.right) + 10;
            let c = if r.right == "done" { OK } else if selected { FG } else { DIM };
            text::draw(d, Font::Small, &r.right, w - rw, y + (rh - 11) / 2, c);
        }
        let maxw = w - rw - tx - 6;
        let tc = if r.dim && !selected { DIM } else { FG };
        if rh >= 34 && (!r.sub.is_empty() || it.is_some()) {
            text::draw_fit(d, Font::BodyBold, &r.title, tx, y + 4, maxw, tc);
            text::draw_fit(d, Font::Small, &r.sub, tx, y + 20, maxw, if selected { FG } else { DIM });
            if let Some(it) = it {
                if let Some(p) = app.progress(it).filter(|p| *p < 1.0) {
                    widgets::progress_bar(d, tx, y + rh - 4, (maxw.max(20)) as u32, 2, p, ACCENT, FAINT);
                }
            }
        } else {
            text::draw_fit(d, Font::Body, &r.title, tx, y + (rh - 13) / 2, maxw, tc);
        }
    }
    if scroll && visible > 0 {
        let h = visible as i32 * rh - 4;
        let thumb = ((visible as i32 * h) / len as i32).max(8);
        let pos = if len > visible { ls.top as i32 * (h - thumb) / (len - visible) as i32 } else { 0 };
        fill(d, 316, y0 + 2, 2, h as u32, FAINT);
        fill(d, 315, y0 + 2 + pos, 4, thumb as u32, DIM);
    }
}

fn home<D: Canvas>(d: &mut D, app: &App) {
    let ls = *app.sel();
    let card_sel = ls.sel == 0;
    let (x, y, h) = (2, BODY_Y + 2, 66);
    if card_sel {
        sel_box(d, x, y, 316, h);
    } else {
        let _ = RoundedRectangle::with_equal_corners(rect(x, y, 316, h as u32), Size::new(4, 4)).into_styled(PrimitiveStyle::with_fill(PANEL)).draw(d);
    }
    let id = if app.st.item_id.is_empty() { app.lib.current.clone() } else { app.st.item_id.clone() };
    match app.item(&id).map(|(_, it)| it.clone()) {
        Some(it) => {
            cover(d, app, &it, x + 6, y + 5, 56);
            let tx = x + 70;
            let playing = app.st.state == "playing" && app.st.item_id == it.id;
            let verb = if playing { "Now listening" } else if app.state_of(&it.id).finished { "Play again" } else { "Continue" };
            text::draw(d, Font::Tiny, verb, tx, y + 4, if card_sel { FG } else { ACCENT });
            text::draw_fit(d, Font::BodyBold, &it.title, tx, y + 16, 240, FG);
            let pos = app.pos_of(&it.id);
            let c = it.chapter_at(pos);
            let sub = if it.chapters.len() > 1 { format!("Chapter {} of {}  ·  {}", c + 1, it.chapters.len(), app.left_text(&it)) } else { app.left_text(&it) };
            text::draw_fit(d, Font::Small, &sub, tx, y + 34, 240, if card_sel { FG } else { DIM });
            widgets::progress_bar(d, tx, y + 54, 200, 4, app.progress(&it).unwrap_or(0.0), ACCENT, FAINT);
            let pct = format!("{}%", (app.progress(&it).unwrap_or(0.0) * 100.0) as u32);
            text::draw(d, Font::Tiny, &pct, tx + 208, y + 51, if card_sel { FG } else { DIM });
        }
        None => {
            let (a, b) = if app.lib.items.is_empty() {
                ("No spoken items on this ZPOD yet", "Push from the Mac: scripts/zpod-spoken-push.sh")
            } else {
                ("Pick something to listen to", "OK: Browse   Sq: Search")
            };
            text::draw(d, Font::BodyBold, a, x + 10, y + 14, FG);
            text::draw(d, Font::Small, b, x + 10, y + 38, if card_sel { FG } else { DIM });
        }
    }
    let rows = app.rows();
    // list index 0 is the card; rows follow
    let mut ls2 = ls;
    ls2.top = 0;
    draw_rows(d, app, &rows, BODY_Y + 72, ROW_H, 7, ls2, 1);
    let ok = if card_sel { if app.st.state == "playing" { "now listening" } else { "resume" } } else { "open" };
    widgets::hints(d, &[("OK", ok), ("Play", "play/pause"), ("Sq", "search"), ("X", "exit")]);
}

fn play_icon<D: Canvas>(d: &mut D, cx: i32, cy: i32, playing: bool, c: Rgb565) {
    if playing {
        fill(d, cx - 7, cy - 8, 5, 16, c);
        fill(d, cx + 2, cy - 8, 5, 16, c);
    } else {
        let _ = Triangle::new(Point::new(cx - 6, cy - 9), Point::new(cx - 6, cy + 9), Point::new(cx + 9, cy)).into_styled(PrimitiveStyle::with_fill(c)).draw(d);
    }
}

fn skip_icon<D: Canvas>(d: &mut D, cx: i32, cy: i32, back: bool, secs: u32, c: Rgb565) {
    let s = if back { -1 } else { 1 };
    for k in 0..2 {
        let x = cx + s * (k * 7 - 4);
        let _ = Triangle::new(Point::new(x - s * 4, cy - 6), Point::new(x - s * 4, cy + 6), Point::new(x + s * 5, cy)).into_styled(PrimitiveStyle::with_fill(c)).draw(d);
    }
    let label = secs.to_string();
    text::draw_aligned(d, Font::Tiny, &label, cx, cy + 9, Align::Center, DIM);
}

fn now<D: Canvas>(d: &mut D, app: &App) {
    let st = &app.st;
    let Some((_, it)) = app.item(&st.item_id) else {
        text::draw_aligned(d, Font::Body, "Nothing in the player", 160, 110, Align::Center, DIM);
        widgets::hints(d, &[("X", "back")]);
        return;
    };
    let it = it.clone();
    let y0 = BODY_Y + 6;
    cover(d, app, &it, 8, y0, 96);
    let tx = 114;
    let tw = 320 - tx - 6;
    // title over two lines when long
    let title_lines = wrap2(Font::Title, &it.title, tw);
    let mut y = y0;
    for l in &title_lines {
        text::draw(d, Font::Title, l, tx, y, FG);
        y += 18;
    }
    text::draw_fit(d, Font::Small, &it.creator, tx, y + 2, tw, DIM);
    y += 18;
    if let Some(n) = it.narrators.first() {
        text::draw_fit(d, Font::Small, &format!("read by {n}"), tx, y, tw, FAINT);
        y += 16;
    }
    let chap = if st.chapters > 1 { format!("Chapter {} of {}", st.chapter + 1, st.chapters) } else { kind_label(&it.kind).to_string() };
    text::draw_fit(d, Font::Small, &chap, tx, y.max(y0 + 64), tw, ACCENT);
    if !st.chapter_title.is_empty() && st.chapters > 1 {
        text::draw_fit(d, Font::Body, &st.chapter_title, tx, y.max(y0 + 64) + 15, tw, FG);
    }
    // chapter scrubber: elapsed / remaining at speed
    let sp = st.speed.max(0.5) as f64;
    let (cs, ce) = if st.chapter_end_ms > st.chapter_start_ms { (st.chapter_start_ms, st.chapter_end_ms) } else { (0, st.dur_ms) };
    let el = st.pos_ms.saturating_sub(cs);
    let rem = ce.saturating_sub(st.pos_ms);
    let sy = BODY_Y + 112;
    let els = fmt_clock(el);
    let rems = format!("-{}", fmt_clock((rem as f64 / sp) as u64));
    text::draw(d, Font::Small, &els, 8, sy, FG);
    text::draw_aligned(d, Font::Small, &rems, 312, sy, Align::Right, FG);
    let bx = 8 + text::width(Font::Small, "00:00:00") + 4;
    let bw = 312 - text::width(Font::Small, "-00:00:00") - 4 - bx;
    let frac = if ce > cs { el as f32 / (ce - cs) as f32 } else { 0.0 };
    widgets::progress_bar(d, bx, sy + 5, bw as u32, 4, frac, ACCENT, FAINT);
    let kx = bx + (frac.clamp(0.0, 1.0) * bw as f32) as i32;
    fill(d, kx - 2, sy + 1, 5, 12, WHITE);
    // book progress
    let by = sy + 22;
    let bfrac = if st.dur_ms > 0 { st.pos_ms as f32 / st.dur_ms as f32 } else { 0.0 };
    text::draw(d, Font::Tiny, "book", 8, by, DIM);
    widgets::progress_bar(d, 36, by + 3, 150, 3, bfrac, CYAN, FAINT);
    let left = format!("{}%  ·  {} left", (bfrac * 100.0) as u32, fmt_dur((st.dur_ms.saturating_sub(st.pos_ms) as f64 / sp) as u64));
    text::draw(d, Font::Tiny, &left, 194, by, DIM);
    // transport
    let ty = by + 30;
    let s = &app.lib.settings;
    skip_icon(d, 80, ty, true, s.skip_back_s, FG);
    let _ = embedded_graphics::primitives::Circle::with_center(Point::new(160, ty), 34).into_styled(PrimitiveStyle::with_fill(if st.state == "playing" { SEL } else { PANEL })).draw(d);
    play_icon(d, 161, ty, st.state == "playing", WHITE);
    skip_icon(d, 240, ty, false, s.skip_fwd_s, FG);
    // speed / sleep chips
    let chip = |d: &mut D, x: i32, label: &str, on: bool| {
        let w = text::width(Font::Tiny, label) + 10;
        let _ = RoundedRectangle::with_equal_corners(rect(x, ty - 7, w as u32, 14), Size::new(6, 6)).into_styled(PrimitiveStyle::with_fill(if on { ACCENT } else { PANEL })).draw(d);
        text::draw(d, Font::Tiny, label, x + 5, ty - 4, if on { BLACK } else { DIM });
    };
    chip(d, 8, &fmt_speed(st.speed), (st.speed - 1.0).abs() > 0.01);
    let sl = match st.sleep {
        SleepMode::Off => "sleep".to_string(),
        SleepMode::Minutes { .. } => format!("{}m", st.sleep_left_s.div_ceil(60)),
        SleepMode::EndOfChapter => "ch end".into(),
    };
    chip(d, 272, &sl, st.sleep != SleepMode::Off);
    if let Some(b) = st.back_to_ms {
        let msg = format!("Circle: back to {}", fmt_clock(b));
        let w = text::width(Font::Small, &msg) + 16;
        let r = rect(160 - w / 2, by + 50, w as u32, 18);
        let _ = RoundedRectangle::with_equal_corners(r, Size::new(8, 8)).into_styled(PrimitiveStyle::with_fill(ACCENT)).draw(d);
        text::draw_aligned(d, Font::Small, &msg, 160, by + 53, Align::Center, BLACK);
    } else if !st.error.is_empty() {
        text::draw_fit(d, Font::Small, &st.error, 8, by + 52, 304, WARN);
    }
    widgets::hints(d, &[("<>", "skip"), ("^v", "speed"), ("OK", "chapters"), ("Tri", "bookmark"), ("Sq", "sleep")]);
}

fn wrap2(f: Font, s: &str, w: i32) -> Vec<String> {
    if text::width(f, s) <= w {
        return vec![s.to_string()];
    }
    let mut first = String::new();
    let mut rest = s;
    for (i, _) in s.match_indices(' ') {
        if text::width(f, &s[..i]) <= w {
            first = s[..i].to_string();
            rest = s[i + 1..].trim_start();
        } else {
            break;
        }
    }
    if first.is_empty() {
        return vec![text::fit(f, s, w)];
    }
    vec![first, text::fit(f, rest, w)]
}

fn book<D: Canvas>(d: &mut D, app: &App, id: &str) {
    let Some((_, it)) = app.item(id) else { return };
    let it = it.clone();
    let y0 = BODY_Y + 6;
    cover(d, app, &it, 8, y0, 64);
    let tx = 80;
    let tw = 234;
    let mut y = y0;
    for l in wrap2(Font::BodyBold, &it.title, tw) {
        text::draw(d, Font::BodyBold, &l, tx, y, FG);
        y += 15;
    }
    text::draw_fit(d, Font::Small, &it.creator, tx, y + 1, tw, DIM);
    y += 15;
    let mut meta = vec![kind_label(&it.kind).to_string(), fmt_dur(it.duration_ms)];
    if !it.year.is_empty() {
        meta.push(it.year.clone());
    }
    text::draw_fit(d, Font::Tiny, &meta.join("  ·  "), tx, y + 2, tw, FAINT);
    y += 13;
    if let Some(n) = it.narrators.first() {
        text::draw_fit(d, Font::Tiny, &format!("Read by {n}"), tx, y + 2, tw, FAINT);
    }
    let py = y0 + 70;
    let p = app.progress(&it);
    let line = if app.state_of(id).finished {
        "Finished".to_string()
    } else if p.is_some() {
        format!("{}%  ·  {}", (p.unwrap() * 100.0) as u32, app.left_text(&it))
    } else {
        "Not started".to_string()
    };
    text::draw(d, Font::Small, &line, 8, py, if app.state_of(id).finished { OK } else { FG });
    widgets::progress_bar(d, 8, py + 15, 304, 3, p.unwrap_or(0.0), ACCENT, FAINT);
    let rows = app.rows();
    draw_rows(d, app, &rows, py + 22, ROW_H, app.visible_rows(), *app.sel(), 0);
    widgets::hints(d, &[("OK", "select"), ("X", "back"), ("Tri", "now"), ("Sq", "search")]);
}

fn local<D: Canvas>(d: &mut D, app: &App) {
    let s = &app.storage;
    let y = BODY_Y + 4;
    let used = s.total.saturating_sub(s.free);
    let line = format!("Spoken {}  ·  free {} of {}", fmt_bytes(s.spoken_bytes), fmt_bytes(s.free), fmt_bytes(s.total));
    text::draw_fit(d, Font::Small, &line, 8, y, 304, FG);
    let (bx, bw) = (8, 304u32);
    fill(d, bx, y + 16, bw, 8, FAINT);
    if s.total > 0 {
        let uw = (bw as u64 * used / s.total) as u32;
        let sw = (bw as u64 * s.spoken_bytes / s.total).max(if s.spoken_bytes > 0 { 2 } else { 0 }) as u32;
        fill(d, bx, y + 16, uw, 8, DIM);
        fill(d, bx, y + 16, sw.min(uw.max(sw)), 8, ACCENT);
    }
    let rows = app.rows();
    draw_rows(d, app, &rows, y + 30, 40, app.visible_rows(), *app.sel(), 0);
    widgets::hints(d, &[("OK", "select"), ("X", "back"), ("Tri", "now")]);
}

fn search_entry<D: Canvas>(d: &mut D, app: &App) {
    let s = app.search.as_ref().unwrap();
    let n = s.hits.len();
    let heading = if s.query.is_empty() { "Search".to_string() } else if n == 1 { "1 match".into() } else { format!("{n} matches") };
    let first = s.hits.first().map(|h| app.lib.items[h.item].title.clone()).unwrap_or_default();
    let note = if first.is_empty() { EntryNote::None } else { EntryNote::Info(&first) };
    s.entry.draw(d, &heading, "Title, author, series, chapter", "Show", &["Type to search; Enter shows the matches"], note);
    let x = if s.query.is_empty() { "cancel" } else { "delete" };
    widgets::hints(d, &[("OK", "pick"), ("X", x), ("Sq", "abc/123"), ("Tri", "results")]);
}
