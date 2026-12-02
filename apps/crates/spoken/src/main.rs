// Copyright (C) 2026 Paul Lambert
// SPDX-License-Identifier: GPL-3.0-or-later OR LicenseRef-Commercial
//! `spoken`: the ZPOD spoken-word player (audiobooks, lectures, podcasts,
//! radio, language courses). See docs/SPOKEN.md.
//!
//! ```text
//! spoken                 the 320x240 UI (starts the background player if needed)
//! spoken --daemon        the background player
//! spoken status|library|storage|rescan|pause|toggle   one request, JSON reply
//! spoken cmd '<json>'    any request, e.g. '{"op":"play","item_id":"…"}'
//! ```

mod client;
mod daemon;
mod engine;
mod library;
mod meta;
mod proto;
mod search;
mod state;
mod ui;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(|s| s.as_str()) {
        None => ui::run(),
        Some("--daemon") => daemon::run(),
        Some("--version") => {
            println!("spoken {}", env!("CARGO_PKG_VERSION"));
            0
        }
        Some("-h") | Some("--help") => {
            println!("usage: spoken [--daemon | status | library | storage | rescan | pause | toggle | cmd '<json>']");
            0
        }
        Some(_) => client::cli(&args),
    };
    std::process::exit(code);
}
