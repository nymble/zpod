// Copyright (C) 2026 Paul Lambert
// SPDX-License-Identifier: GPL-3.0-or-later OR LicenseRef-Commercial
//! The 320x240 UI. It never plays audio itself: every action is a request
//! to the background player (`spoken --daemon`), so leaving the app keeps
//! the book playing. Screens are a stack; most are lists built from the
//! library view (`rows`), Now listening and the search entry are drawn by
//! hand (`view`).

mod model;
mod view;

use std::time::{Duration, Instant};

use zpod_core::{Key, KeyState, PlayState};
use zpod_hal::Platform;
use zpod_ui::status::draw_status_bar;

pub use model::{App, Backend};

struct Socket;

impl Backend for Socket {
    fn req(&mut self, r: crate::proto::Req) -> serde_json::Value {
        match crate::client::request(&r) {
            Ok(v) => v,
            Err(e) => serde_json::json!({"ok": false, "error": e}),
        }
    }
}

pub fn run() -> i32 {
    let mut p = match Platform::open() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("spoken: cannot open display: {e}");
            return 1;
        }
    };
    if p.is_sim() && std::env::var_os("ZPOD_SPOKEN_MPD").is_none() {
        std::env::set_var("ZPOD_SPOKEN_MPD", "off");
    }
    let started = crate::client::ensure_daemon();
    let mut app = App::new(Box::new(Socket));
    if let Err(e) = started {
        app.toast(&e);
    }
    app.refresh(true);
    let mut status = zpod_core::StatusInfo::default();
    let mut title = String::new();
    let mut last_poll = Instant::now();
    loop {
        let mut st = p.status.poll();
        st.play = match app.st.state.as_str() {
            "playing" => PlayState::Playing,
            "paused" => PlayState::Paused,
            _ => st.play,
        };
        let t = app.title();
        if app.dirty || st != status || t != title {
            draw_status_bar(&mut p.fb, &t, &st);
            status = st;
            title = t;
        }
        if app.dirty {
            view::draw(&mut p.fb, &mut app);
            app.dirty = false;
        }
        p.flush();
        let playing = app.st.state == "playing";
        let wait = if app.toast_left().is_some() || app.speed_overlay_left().is_some() {
            150
        } else if playing {
            500
        } else {
            1000
        };
        let ev = p.next_event(Some(Duration::from_millis(wait)));
        if last_poll.elapsed() >= Duration::from_millis(if playing { 450 } else { 1000 }) || ev.is_some() {
            last_poll = Instant::now();
            app.tick();
        }
        let Some(ev) = ev else { continue };
        if ev.state == KeyState::Release {
            continue;
        }
        if matches!(ev.key, Key::VolUp | Key::VolDown) {
            continue; // zpod-buttons owns the mixer; the platform shows the overlay
        }
        if ev.key == Key::Home {
            break;
        }
        if !app.key(ev.key, ev.state == KeyState::Repeat) {
            break;
        }
    }
    0
}
