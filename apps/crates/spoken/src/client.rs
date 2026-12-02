// Copyright (C) 2026 Paul Lambert
// SPDX-License-Identifier: GPL-3.0-or-later OR LicenseRef-Commercial
//! Talking to the background player; starting it when it is not running.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::proto::{socket_path, state_dir, Req};

pub fn request(r: &Req) -> Result<Value, String> {
    request_raw(&serde_json::to_string(r).map_err(|e| e.to_string())?)
}

pub fn request_raw(line: &str) -> Result<Value, String> {
    let mut s = UnixStream::connect(socket_path()).map_err(|e| format!("player not running ({e})"))?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(20)));
    writeln!(s, "{line}").map_err(|e| e.to_string())?;
    let mut r = BufReader::new(s);
    let mut out = String::new();
    r.read_line(&mut out).map_err(|e| e.to_string())?;
    serde_json::from_str(&out).map_err(|e| format!("bad reply: {e}"))
}

/// Start `spoken --daemon` in its own session (so the launcher stopping the
/// UI does not stop playback) and wait for its socket.
pub fn ensure_daemon() -> Result<(), String> {
    if UnixStream::connect(socket_path()).is_ok() {
        return Ok(());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = state_dir();
    let _ = std::fs::create_dir_all(&dir);
    let logp = dir.join("player.log");
    if std::fs::metadata(&logp).map(|m| m.len() > 1 << 20).unwrap_or(false) {
        let _ = std::fs::rename(&logp, dir.join("player.log.1"));
    }
    let log = std::fs::OpenOptions::new().create(true).append(true).open(&logp).map_err(|e| e.to_string())?;
    let mut c = std::process::Command::new(exe);
    c.arg("--daemon").stdin(std::process::Stdio::null()).stdout(log.try_clone().map_err(|e| e.to_string())?).stderr(log);
    use std::os::unix::process::CommandExt;
    // SAFETY: setsid in the child before exec; async-signal-safe.
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    c.spawn().map_err(|e| format!("cannot start the player: {e}"))?;
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(8) {
        if UnixStream::connect(socket_path()).is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err("the player did not start (see player.log)".into())
}

pub fn cli(args: &[String]) -> i32 {
    let line = match args[0].as_str() {
        "cmd" => match args.get(1) {
            Some(j) => j.clone(),
            None => {
                eprintln!("spoken cmd '<json>'");
                return 2;
            }
        },
        op @ ("status" | "library" | "storage" | "rescan" | "pause" | "toggle" | "stop" | "empty_trash") => format!("{{\"op\":\"{op}\"}}"),
        other => {
            eprintln!("spoken: unknown command {other}");
            return 2;
        }
    };
    if let Err(e) = ensure_daemon() {
        eprintln!("spoken: {e}");
        return 1;
    }
    match request_raw(&line) {
        Ok(v) => {
            println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            if v.get("ok") == Some(&Value::Bool(false)) {
                1
            } else {
                0
            }
        }
        Err(e) => {
            eprintln!("spoken: {e}");
            1
        }
    }
}
