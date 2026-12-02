// Copyright (C) 2026 Paul Lambert
// SPDX-License-Identifier: GPL-3.0-or-later OR LicenseRef-Commercial
//! The audio engine: one thread that decodes the item's files in order
//! (Symphonia, MPL-2.0, plus the pure-Rust Opus decoder `symphonia-opus`),
//! mixes to mono, changes speed with the pitch kept (Sonic via `libsonic`,
//! Apache-2.0; bypassed at 1.0x), applies the spoken gain, and writes S16
//! into `aplay` (plughw: ALSA converts rate and mono->stereo; no ALSA mixer
//! is ever opened). Without `aplay` (the Mac simulator) a null sink keeps
//! real-time pace.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::common::Tier;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Time, TimeBase};

pub const DEFAULT_PCM: &str = "plughw:CARD=sndrpiaoidezpod,DEV=0";

fn codecs() -> &'static CodecRegistry {
    static R: OnceLock<CodecRegistry> = OnceLock::new();
    R.get_or_init(|| {
        let mut r = CodecRegistry::new();
        symphonia::default::register_enabled_codecs(&mut r);
        r.register_audio_decoder_at_tier::<symphonia_opus::OpusDecoder>(Tier::Fallback);
        r
    })
}

fn open_format(path: &Path) -> Result<Box<dyn FormatReader>, String> {
    let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Duration of a file in ms: from the container if it knows, else by
/// walking the packets (no decoding).
pub fn probe_duration(path: &Path) -> Option<u64> {
    let mut f = open_format(path).ok()?;
    let track = f.default_track(TrackType::Audio)?;
    let id = track.id;
    let tb = track.time_base;
    if let (Some(n), Some(tb)) = (track.num_frames, tb) {
        if let Some(t) = tb.calc_time(symphonia::core::units::Timestamp::new(n as i64)) {
            return Some((t.as_secs_f64() * 1000.0) as u64);
        }
    }
    let mut end = 0u64;
    loop {
        match f.next_packet() {
            Ok(Some(p)) if p.track_id == id => {
                let e = p.pts.saturating_add(p.dur);
                end = end.max(e.get() as u64);
            }
            Ok(Some(_)) => {}
            _ => break,
        }
    }
    let tb = tb?;
    tb.calc_time(symphonia::core::units::Timestamp::from(end as i64)).map(|t| (t.as_secs_f64() * 1000.0) as u64)
}

/// One open file: packets in, mono f32 out.
pub struct Decoder {
    format: Box<dyn FormatReader>,
    dec: Box<dyn AudioDecoder>,
    track_id: u32,
    tb: Option<TimeBase>,
    skip_until: f64,
    scratch: Vec<f32>,
    pub rate: u32,
}

impl Decoder {
    pub fn open(path: &Path, start_ms: u64) -> Result<Decoder, String> {
        let format = open_format(path)?;
        let track = format.default_track(TrackType::Audio).ok_or("no audio track")?;
        let params = track.codec_params.as_ref().and_then(|p| p.audio()).ok_or("no audio codec parameters")?.clone();
        let track_id = track.id;
        let tb = track.time_base;
        let rate = params.sample_rate.unwrap_or(44100);
        let dec = codecs().make_audio_decoder(&params, &AudioDecoderOptions::default()).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut d = Decoder { format, dec, track_id, tb, skip_until: 0.0, scratch: Vec::new(), rate };
        if start_ms > 50 {
            d.seek(start_ms)?;
        }
        Ok(d)
    }

    pub fn seek(&mut self, ms: u64) -> Result<(), String> {
        let secs = ms as f64 / 1000.0;
        let time = Time::try_from_secs_f64(secs).ok_or("bad seek time")?;
        self.format
            .seek(SeekMode::Accurate, SeekTo::Time { time, track_id: Some(self.track_id) })
            .map_err(|e| format!("seek: {e}"))?;
        self.dec.reset();
        self.skip_until = secs;
        Ok(())
    }

    /// Append the next packet's frames (mono) to `out`. `Ok(false)` at the end.
    pub fn next_into(&mut self, out: &mut Vec<f32>) -> Result<bool, String> {
        loop {
            let pkt = match self.format.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) => return Ok(false),
                Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(false),
                Err(Error::ResetRequired) => return Ok(false),
                Err(e) => return Err(e.to_string()),
            };
            if pkt.track_id != self.track_id {
                continue;
            }
            let pkt_secs = self.tb.and_then(|tb| tb.calc_time(pkt.pts)).map(|t| t.as_secs_f64());
            let buf = match self.dec.decode(&pkt) {
                Ok(b) => b,
                Err(Error::DecodeError(_)) => continue,
                Err(Error::ResetRequired) => {
                    self.dec.reset();
                    continue;
                }
                Err(e) => return Err(e.to_string()),
            };
            let ch = buf.spec().channels().count().max(1);
            let rate = buf.spec().rate();
            if rate > 0 {
                self.rate = rate;
            }
            self.scratch.resize(buf.samples_interleaved(), 0.0);
            buf.copy_to_slice_interleaved(&mut self.scratch[..]);
            let frames = self.scratch.len() / ch;
            let mut skip = 0usize;
            if self.skip_until > 0.0 {
                if let Some(t) = pkt_secs {
                    let end = t + frames as f64 / self.rate as f64;
                    if end <= self.skip_until {
                        continue;
                    }
                    skip = (((self.skip_until - t) * self.rate as f64).round().max(0.0) as usize).min(frames);
                }
                self.skip_until = 0.0;
            }
            out.reserve(frames - skip);
            if ch == 1 {
                out.extend_from_slice(&self.scratch[skip..frames]);
            } else {
                // speech: average the first two channels
                for f in skip..frames {
                    out.push(0.5 * (self.scratch[f * ch] + self.scratch[f * ch + 1]));
                }
            }
            return Ok(true);
        }
    }
}

/// Mono S16 sink.
pub trait Sink: Send {
    fn write(&mut self, s16: &[i16]) -> Result<(), String>;
    fn rate(&self) -> u32;
}

pub struct Aplay {
    child: Child,
    stdin: Option<ChildStdin>,
    rate: u32,
    bytes: Vec<u8>,
}

impl Aplay {
    pub fn open(pcm: &str, rate: u32) -> Result<Aplay, String> {
        let mut child = Command::new("aplay")
            .args(["-q", "-t", "raw", "-f", "S16_LE", "-c", "1", "-r", &rate.to_string(), "-D", pcm, "--buffer-time=200000", "--period-time=50000"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("aplay: {e}"))?;
        let stdin = child.stdin.take();
        #[cfg(target_os = "linux")]
        if let Some(s) = &stdin {
            use std::os::fd::AsRawFd;
            // ~100 ms at 44.1 kHz mono: pause and seek feel immediate
            // SAFETY: fcntl on a pipe fd we own; failure keeps the default size.
            unsafe { libc::fcntl(s.as_raw_fd(), libc::F_SETPIPE_SZ, 8192 as libc::c_int) };
        }
        std::thread::sleep(Duration::from_millis(30));
        if let Ok(Some(st)) = child.try_wait() {
            return Err(format!("aplay exited at once ({st}); is the DAC busy?"));
        }
        Ok(Aplay { child, stdin, rate, bytes: Vec::new() })
    }
}

impl Sink for Aplay {
    fn write(&mut self, s: &[i16]) -> Result<(), String> {
        self.bytes.clear();
        for v in s {
            self.bytes.extend_from_slice(&v.to_le_bytes());
        }
        self.stdin.as_mut().ok_or("aplay closed")?.write_all(&self.bytes).map_err(|e| format!("aplay: {e}"))
    }
    fn rate(&self) -> u32 {
        self.rate
    }
}

impl Drop for Aplay {
    fn drop(&mut self) {
        drop(self.stdin.take());
        // what is queued is at most ~0.3 s; don't wait for it
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Paces like a DAC, plays nothing (simulator, tests, no aplay).
pub struct NullSink {
    rate: u32,
    t0: Instant,
    frames: u64,
    pub realtime: bool,
}

impl NullSink {
    pub fn new(rate: u32, realtime: bool) -> Self {
        NullSink { rate, t0: Instant::now(), frames: 0, realtime }
    }
}

impl Sink for NullSink {
    fn write(&mut self, s: &[i16]) -> Result<(), String> {
        self.frames += s.len() as u64;
        if self.realtime {
            let due = self.t0 + Duration::from_micros(self.frames * 1_000_000 / self.rate as u64);
            let now = Instant::now();
            // keep ~100 ms ahead, like a pipe
            if due > now + Duration::from_millis(100) {
                std::thread::sleep(due - now - Duration::from_millis(100));
            }
        }
        Ok(())
    }
    fn rate(&self) -> u32 {
        self.rate
    }
}

pub type SinkFactory = Box<dyn Fn(u32) -> Result<Box<dyn Sink>, String> + Send>;

/// The default sink: aplay when it exists, else the null sink.
pub fn default_sinks() -> SinkFactory {
    let pcm = std::env::var("ZPOD_SPOKEN_PCM").unwrap_or_else(|_| DEFAULT_PCM.into());
    let null = std::env::var("ZPOD_SPOKEN_SINK").map(|v| v == "null").unwrap_or(false)
        || !["/usr/bin/aplay", "/bin/aplay", "/usr/local/bin/aplay"].iter().any(|p| Path::new(p).exists());
    Box::new(move |rate| -> Result<Box<dyn Sink>, String> {
        if null {
            Ok(Box::new(NullSink::new(rate, true)))
        } else {
            Ok(Box::new(Aplay::open(&pcm, rate)?))
        }
    })
}

pub enum Cmd {
    /// Load files (with durations, ms) and position; `play` starts at once.
    Load { files: Vec<PathBuf>, durs: Vec<u64>, pos_ms: u64, speed: f32, play: bool },
    Play,
    Pause,
    Seek(u64),
    Speed(f32),
    /// Linear gain 0..1 (volume x fade).
    Gain(f32),
    Unload,
}

#[derive(Default)]
pub struct Shared {
    pub pos_ms: AtomicU64,
    pub playing: AtomicBool,
    /// Set when the last file ended.
    pub ended: AtomicBool,
    pub error: Mutex<Option<String>>,
}

pub struct Engine {
    pub tx: Sender<Cmd>,
    pub shared: Arc<Shared>,
}

impl Engine {
    pub fn start(sinks: SinkFactory) -> Engine {
        let (tx, rx) = std::sync::mpsc::channel();
        let shared = Arc::new(Shared::default());
        let sh = shared.clone();
        std::thread::Builder::new()
            .name("spoken-audio".into())
            .spawn(move || run(rx, sh, sinks))
            .expect("audio thread");
        Engine { tx, shared }
    }
    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }
    pub fn pos(&self) -> u64 {
        self.shared.pos_ms.load(Ordering::Relaxed)
    }
}

struct Track {
    files: Vec<PathBuf>,
    starts: Vec<u64>,
    durs: Vec<u64>,
}

impl Track {
    fn locate(&self, pos: u64) -> (usize, u64) {
        for i in 0..self.files.len() {
            if pos < self.starts[i] + self.durs[i] || i + 1 == self.files.len() {
                return (i, pos.saturating_sub(self.starts[i]));
            }
        }
        (0, 0)
    }
}

struct Run {
    track: Option<Track>,
    idx: usize,
    dec: Option<Decoder>,
    /// frames decoded in the current file since `file_off_ms`
    frames: u64,
    file_off_ms: u64,
    pos_ms: u64,
    speed: f32,
    gain: f32,
    sonic: Option<libsonic::SonicStream>,
    sink: Option<Box<dyn Sink>>,
    playing: bool,
}

fn set_err(sh: &Shared, e: Option<String>) {
    if let Some(m) = &e {
        eprintln!("spoken: {m}");
    }
    *sh.error.lock().unwrap() = e;
}

fn run(rx: Receiver<Cmd>, sh: Arc<Shared>, sinks: SinkFactory) {
    flush_denormals();
    let mut r = Run { track: None, idx: 0, dec: None, frames: 0, file_off_ms: 0, pos_ms: 0, speed: 1.0, gain: 1.0, sonic: None, sink: None, playing: false };
    let mut mono: Vec<f32> = Vec::with_capacity(8192);
    let mut out16: Vec<i16> = Vec::with_capacity(16384);
    loop {
        // commands: block while idle, poll while playing
        let cmd = if r.playing {
            match rx.try_recv() {
                Ok(c) => Some(c),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => return,
            }
        } else {
            match rx.recv() {
                Ok(c) => Some(c),
                Err(_) => return,
            }
        };
        if let Some(c) = cmd {
            match c {
                Cmd::Load { files, durs, pos_ms, speed, play } => {
                    let mut starts = Vec::new();
                    let mut acc = 0;
                    for d in &durs {
                        starts.push(acc);
                        acc += d;
                    }
                    r.track = Some(Track { files, starts, durs });
                    r.dec = None;
                    r.sonic = None;
                    r.speed = speed;
                    r.pos_ms = pos_ms;
                    r.playing = play;
                    sh.ended.store(false, Ordering::Relaxed);
                    set_err(&sh, None);
                }
                Cmd::Play => {
                    if r.track.is_some() {
                        r.playing = true;
                        sh.ended.store(false, Ordering::Relaxed);
                    }
                }
                Cmd::Pause => {
                    r.playing = false;
                    r.sink = None; // close aplay: the DAC is free while paused
                    r.dec = None; // reopen exactly at pos_ms on resume
                    r.sonic = None;
                }
                Cmd::Seek(ms) => {
                    r.pos_ms = ms;
                    r.dec = None;
                    r.sonic = None;
                    sh.ended.store(false, Ordering::Relaxed);
                }
                Cmd::Speed(s) => {
                    let s = s.clamp(0.5, 3.0);
                    if (s - r.speed).abs() > 0.001 {
                        r.speed = s;
                        if let Some(so) = &mut r.sonic {
                            so.set_speed(s);
                        }
                    }
                }
                Cmd::Gain(g) => r.gain = g.clamp(0.0, 1.5),
                Cmd::Unload => {
                    r.track = None;
                    r.dec = None;
                    r.sonic = None;
                    r.sink = None;
                    r.playing = false;
                    r.pos_ms = 0;
                }
            }
            sh.playing.store(r.playing, Ordering::Relaxed);
            sh.pos_ms.store(r.pos_ms, Ordering::Relaxed);
            continue;
        }
        if !r.playing {
            continue;
        }
        let Some(track) = &r.track else {
            r.playing = false;
            continue;
        };
        // open the file at pos_ms
        if r.dec.is_none() {
            let (i, off) = track.locate(r.pos_ms);
            match Decoder::open(&track.files[i], off) {
                Ok(d) => {
                    r.idx = i;
                    r.file_off_ms = off;
                    r.frames = 0;
                    if r.sink.as_ref().map(|s| s.rate()) != Some(d.rate) {
                        r.sink = None;
                        match sinks(d.rate) {
                            Ok(s) => r.sink = Some(s),
                            Err(e) => {
                                set_err(&sh, Some(e));
                                r.playing = false;
                                sh.playing.store(false, Ordering::Relaxed);
                                continue;
                            }
                        }
                    }
                    r.sonic = None;
                    r.dec = Some(d);
                }
                Err(e) => {
                    set_err(&sh, Some(e));
                    // skip the unreadable file
                    if i + 1 < track.files.len() {
                        r.pos_ms = track.starts[i + 1];
                    } else {
                        r.playing = false;
                        sh.ended.store(true, Ordering::Relaxed);
                        sh.playing.store(false, Ordering::Relaxed);
                    }
                    continue;
                }
            }
        }
        let dec = r.dec.as_mut().unwrap();
        mono.clear();
        let more = match dec.next_into(&mut mono) {
            Ok(m) => m,
            Err(e) => {
                set_err(&sh, Some(e));
                false
            }
        };
        let rate = dec.rate.max(1);
        r.frames += mono.len() as u64;
        let file_pos = r.file_off_ms + r.frames * 1000 / rate as u64;
        r.pos_ms = track.starts[r.idx] + file_pos;
        // speed
        let samples: Vec<f32> = if (r.speed - 1.0).abs() < 0.001 {
            r.sonic = None;
            std::mem::take(&mut mono)
        } else {
            if r.sonic.is_none() {
                match libsonic::SonicStream::new(rate, 1) {
                    Ok(mut s) => {
                        s.set_speed(r.speed);
                        r.sonic = Some(s);
                    }
                    Err(e) => set_err(&sh, Some(format!("sonic: {e}"))),
                }
            }
            match &mut r.sonic {
                Some(s) => {
                    s.write_f32(&mono);
                    if !more {
                        s.flush();
                    }
                    let n = s.available_frames();
                    s.read_f32(n)
                }
                None => std::mem::take(&mut mono),
            }
        };
        out16.clear();
        let g = r.gain;
        out16.extend(samples.iter().map(|v| ((v * g).clamp(-1.0, 1.0) * 32767.0) as i16));
        mono = samples; // reuse the allocation
        if !out16.is_empty() {
            if let Some(s) = &mut r.sink {
                if let Err(e) = s.write(&out16) {
                    set_err(&sh, Some(e));
                    r.sink = None;
                    r.dec = None;
                    r.playing = false;
                }
            }
        }
        if !more {
            r.dec = None;
            r.sonic = None;
            if r.idx + 1 < track.files.len() {
                r.pos_ms = track.starts[r.idx + 1];
            } else {
                r.pos_ms = track.starts[r.idx] + track.durs[r.idx];
                r.playing = false;
                r.sink = None;
                sh.ended.store(true, Ordering::Relaxed);
            }
        }
        sh.playing.store(r.playing, Ordering::Relaxed);
        sh.pos_ms.store(r.pos_ms, Ordering::Relaxed);
    }
}

/// Flush-to-zero on ARM (VFP FZ bit) so near-silence does not hit slow denormal paths.
fn flush_denormals() {
    #[cfg(all(target_arch = "arm", target_os = "linux"))]
    unsafe {
        let mut fpscr: u32;
        core::arch::asm!("vmrs {}, fpscr", out(reg) fpscr);
        fpscr |= 1 << 24;
        core::arch::asm!("vmsr fpscr, {}", in(reg) fpscr);
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A mono 16-bit WAV of `secs` seconds of a 220 Hz tone.
    pub fn write_wav(path: &Path, rate: u32, secs: f32) {
        let n = (rate as f32 * secs) as u32;
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + n * 2).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * 2).to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&(n * 2).to_le_bytes());
        for i in 0..n {
            let v = ((i as f32 * 220.0 * std::f32::consts::TAU / rate as f32).sin() * 12000.0) as i16;
            b.extend_from_slice(&v.to_le_bytes());
        }
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b).unwrap();
    }

    struct Count(u32, Arc<AtomicU64>);
    impl Sink for Count {
        fn write(&mut self, s: &[i16]) -> Result<(), String> {
            self.1.fetch_add(s.len() as u64, Ordering::Relaxed);
            Ok(())
        }
        fn rate(&self) -> u32 {
            self.0
        }
    }

    fn play_all(speed: f32) -> (u64, u64) {
        let d = crate::library::tests::tmp(&format!("eng{}", (speed * 10.0) as u32));
        let a = d.join("a.wav");
        let b = d.join("b.wav");
        write_wav(&a, 16000, 1.0);
        write_wav(&b, 16000, 2.0);
        assert_eq!(probe_duration(&a), Some(1000));
        let n = Arc::new(AtomicU64::new(0));
        let n2 = n.clone();
        let e = Engine::start(Box::new(move |rate| Ok(Box::new(Count(rate, n2.clone())) as Box<dyn Sink>)));
        e.send(Cmd::Load { files: vec![a, b], durs: vec![1000, 2000], pos_ms: 500, speed, play: true });
        let t0 = Instant::now();
        while !e.shared.ended.load(Ordering::Relaxed) {
            assert!(t0.elapsed() < Duration::from_secs(10), "did not finish");
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = std::fs::remove_dir_all(&d);
        (n.load(Ordering::Relaxed), e.pos())
    }

    #[test]
    fn plays_files_in_order_from_an_offset() {
        let (frames, pos) = play_all(1.0);
        // 0.5 s left of file a + 2 s of b at 16 kHz
        assert!((frames as i64 - 40000).abs() < 1200, "{frames}");
        assert_eq!(pos, 3000);
    }

    #[test]
    fn double_speed_halves_the_output() {
        let (frames, _) = play_all(2.0);
        assert!((frames as i64 - 20000).abs() < 2500, "{frames}");
    }
}
