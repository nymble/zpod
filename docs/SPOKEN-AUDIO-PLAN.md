# Spoken audio on the ZPOD: review, design and plan

Status: **plan for Paul**, 1 Dec 2026 (America/Los_Angeles). Research and
design only: nothing built, the attached ZPOD was not touched, no files on
the NAS or the Trillium Base were moved or written.

Paul (t223u): *"get me a spoken audio player ... use the large SSD to start
an adjunct library ... work with the librarian on a checkout [since dropped: copies only, §3.9] ... ways to
manage what we have stored locally, browse nicely, etc. in this small
format. tbase has the console larger window view for reference ... librarian
has structures and the data ... the player is best in class; review it for
such and improve. easy controls and searching of local files ... maintaining
position in listening ... speed controls for playback"*

Related: Librarian `~/music-catalog/docs/player-core-plan.md` (D5, "pcore"),
`docs/media-collection-structure-plan.md`, `schemas/item-kinds.yaml`;
T-Base `nymble/trillium-base` `docs/spoken-player.md`,
`docs/spoken-player-ux.md` (console alpha, `4c0bedc`); here
[MUSIC-PLAYER.md](MUSIC-PLAYER.md), [LIBRARY.md](LIBRARY.md),
[STORAGE.md](STORAGE.md), [BUTTONS.md](BUTTONS.md),
[AIRPLAY-TX-PLAN.md](AIRPLAY-TX-PLAN.md) (parked).

---

## 1. What exists today (survey, read-only)

### 1.1 The "large SSD" = the Trillium Base 1 TB drive

Paul connected a 1 TB drive to pilab/T-Base on 1 Dec ("for larger local to
pi trees ... moving and managing artifacts between the pi and the NAS and
the zpod"). T-Base set it up (Paul chose exFAT so the Mac can still read it):

| | |
|---|---|
| Device | `/dev/sda1`, Seagate, exFAT, label `4_1TB`, UUID `6B0F-5BBD` |
| Mount | `/data/tbase` on pilab (fstab, `nofail`, uid/gid 1000, `iocharset=utf8`); desktop auto-mount suppressed by a udev rule |
| Layout | `library/spoken/<Creator>/<Title>/`, `staging/{from-nas,to-nas,zpod}`, `scratch/`, `images/`, `manifest.json` |
| Contents | **24 sci-fi + history titles pinned, 6.06 GB, 984 files, every sha256 matched the NAS** (5:12-5:14 PM PT) |
| Code | trillium-base `3e73c14` (exFAT-safe pull, name mapping recorded in the manifest) |

So the adjunct library **has been started**; this plan builds on it rather
than inventing another one. The ZPOD side of the same idea is
`/data/media/spoken` on the 128 GB card (~115 GiB `/data`).

### 1.2 Spoken content

| Pile | Size | Files | State |
|---|---|---|---|
| NAS `Media/Spoken/` (filed by Librarian, batches S0 + S1) | **6.9 GB, 28 items, ~280 h** | 800 MP3, 53 AAC-LC m4a, 25 Opus | `item.yaml` (UUID5 `item_id`), `files.tsv`, `origin.tsv`, `probe.tsv`, `Extras/chapters.tsv`, `cover.jpg` for every item; series sidecars |
| NAS `Media/Audio Books/` (unfiled) | 21 GB, 54 top folders | 3,528 MP3, 40 Opus, no M4B | mystery (Christie, Sherlock Holmes BBC, "Cat Who"), classics, Bond, Hobbit, Old Time Radio, X Minus One, courses (Italian) |
| NAS `Media/_Staging/Spoken/` | 6.4 GB | 1,929 MP3 + a few others | Carlin, Bisbee extras, *Lennon Remembers*, incomplete sci-fi, review folders |

Filed items by kind: 14 audiobooks, 5 podcasts (Hardcore History, Opus),
4 radio episodes, 2 spoken-word albums, 1 oral history, 1 language course,
1 audio drama. Formats on the filed set (probe.tsv, per file):

| Codec | Rate | Ch | Files |
|---|---|---|---|
| MP3 | 44.1 kHz | mono | 531 |
| MP3 | 16 kHz | mono | 109 |
| MP3 | 22.05 kHz | mono | 55 |
| MP3 | 11.025 kHz | stereo | 53 |
| MP3 | 44.1 kHz | stereo | 52 |
| AAC-LC | 44.1 kHz | stereo | 53 (Bisbee) |
| Opus | 48 kHz | mono | 25 (Hardcore History) |

**No M4B, no embedded chapters and no HE-AAC exist anywhere on the NAS**
(Librarian confirmed, and the survey agrees). Chapters today come from
`Extras/chapters.tsv` (mostly one chapter per file, "Part N"). Most audio is
mono, low-rate MP3, which is good news for the Zero's CPU.

### 1.3 Reference UI: T-Base console "Spoken" app (alpha, live)

`http://pilab.local:8410/#spoken`. Home = Continue listening → Collections →
Browse chips → Recently added; tabs Authors / Series / Categories /
Narrators / Collections / All titles; book page with Chapters / Bookmarks /
Details; player with 0.5-3x pitch-kept speed (its own WSOLA), back 15 /
forward 30, sleep (minutes or end of chapter), smart rewind, "Back to …" for
15 s after a big jump; libraries with availability *remote / temp / pinned /
local*; pull to the 1 TB drive, keep offline, pin, remove. Paul's verdict:
"generally good - playback speed works well enough", with every entry needing
a real image (done). Its `/spoken/...` HTTP API was designed as the contract a
ZPOD or iPhone client could use.

### 1.4 Agreed constraints (D5, Librarian + T-Base + ZPOD)

- One shared Rust processing core ("pcore", provisional), per-device shells.
  symphonia (MPL-2.0) approved; **Sonic (`libsonic`, Apache-2.0, vendored)
  is the default stretcher on the ZPOD**.
- ZPOD: one decode thread, < 30-40 MB RSS, no C/C++ crates, static musl
  (`arm-unknown-linux-musleabihf`, cargo zigbuild on the Mac mini), no
  SQLite; plain ALSA, **never open the mixer**; the player pauses MPD or owns
  the DAC.
- Spoken cache `/data/media/spoken`, app state under `/data/zpod/appdata/`,
  atomic writes (battery power loss). Copy/expire through the T-Base
  manifest `/data/tbase/manifest.json` (one mechanism, owned by T-Base).
- T-Base converts what the ZPOD cannot decode (HE-AAC) at transfer time;
  nothing derived is written to the NAS.
- Resume keyed by `item_id`, never stored in the media or on the NAS.

---

## 2. Review: the current ZPOD player against best-in-class spoken-word players

The ZPOD Music app (Rust UI over MPD, MUSIC-PLAYER.md) is a good **music**
player: tag browsing, covers, playlists, gapless, play state that survives
the UI exiting and A/B updates. For spoken word it has almost nothing.

| Feature | Best in class (who does it well) | ZPOD today | Gap |
|---|---|---|---|
| **Per-book position memory** | Every book resumes where you left it, independent of what else you played (BookPlayer, Bound, Prologue, Smart AudioBook Player, Libby, Audible) | MPD keeps **one** queue position. Play an album and the book's place is gone | **Missing** |
| **Chapters** | M4B chapter atoms, ID3 CHAP, cue; chapter list with ticks; chapter-relative scrubber and "time left in chapter" (Audible, BookPlayer, Prologue) | Files are tracks; 108-part books show as an album of 108 tracks; no m4b chapter reading | **Missing** |
| **Variable speed, pitch kept** | 0.5-3x (Audible to 3.5x, BookPlayer 4x), per book, fine steps (Pocket Casts, Libby, Smart AudioBook) | MPD has no time-stretch | **Missing** (the biggest gap) |
| **Skip intervals** | Configurable back/forward (10/15/30/45/60 s); hold to scrub (all) | Right-hold seeks +10 s; Left = previous track; no "back 15 s" | **Mostly missing** |
| **Sleep timer** | Minutes or end of chapter, fade out, easy extend (shake in Smart AudioBook / BookPlayer) | None | **Missing** |
| **Bookmarks / notes** | Bookmarks with notes, list per book (BookPlayer, Prologue, Libby, Audible clips) | None | **Missing** |
| **Smart rewind after a pause** | Back 3-30 s depending on how long you paused (BookPlayer, Prologue, Smart AudioBook) | None | **Missing** |
| **Undo an accidental jump** | Libby "recent places"; T-Base "Back to …" | None | **Missing** |
| **Progress and finished state** | Progress bar per book, time left at the current speed, finished shelf, "Continue listening" first (Apple Books, Audiobookshelf, Prologue) | None (MPD stickers exist but hold play counts only) | **Missing** |
| **Browse by author / series / narrator / progress** | Audiobookshelf, Prologue, Bound (folders) | Artist → album from tags; audiobook tags are inconsistent (ID3 genre "Blues", "Speech", none) | **Weak** |
| **Search** | Instant search over title/author/series/narrator (all) | None (no keyboard); A-Z jump only | **Missing** |
| **Local storage management** | Downloaded vs streamable, size per book, remove after finishing, auto-delete finished (Libby, Audible, Pocket Casts) | Nothing on device; Diagnostics shows Data usage only; push scripts on the Mac | **Missing** |
| **Silence trimming / voice boost** | Pocket Casts Trim Silence, Overcast Smart Speed + Voice Boost, Smart AudioBook "skip silence" | None | Missing (later) |
| **Plays with the UI closed** | All | **Yes** (MPD) | Keep this property |
| **Covers** | All | **Yes** (art cache, 120x120) | Reuse |
| **Sync across devices** | Audible/Libby (cloud), Prologue (Plex server), BookPlayer (iCloud) | None | Missing; T-Base hub planned |

Honest summary: **0 of the 9 core spoken-word features exist**; only the
background playback and cover art carry over. A spoken player has to be a
new app with its own engine; MPD cannot be bent into one (no time-stretch,
one position). MPD stays the music player.

What the best apps get right that matters most on a tiny buttons-only
device: (1) one button resumes the right book at the right place (Continue
first); (2) speed is per book and visible; (3) skips are coarse and
predictable, scrubbing is hold-to-accelerate with an undo; (4) the sleep timer
is two presses; (5) progress is always visible as time left at the current
speed. Things to avoid (seen in reviews of Audible/Libby): deep menus,
settings sprawl, accidental scrubs with no undo.

---

## 3. Design

### 3.1 Shape

```text
 ┌──────────── ZPOD (Pi Zero W) ────────────┐
 │ spoken (UI app, 320x240)  ── socket ──►  zpod-spokend (daemon)
 │   zpod-ui widgets, textentry              decode (symphonia; Opus adapter)
 │                                          stretch (Sonic) → S16 → aplay hw:CARD=sndrpiaoidezpod
 │                                          MpdExclusive (pause MPD while speaking)
 │                                          index (in memory), state log, sleep, bookmarks
 │ /data/media/spoken/...   /data/zpod/appdata/spoken/...   /data/tbase/manifest.json (T-Base)
 └───────────────▲──────────────────────────┘
                 │ SSH/rsync (Wi-Fi 1-2 MB/s, USB 3-5 MB/s), push by T-Base
 ┌───────────────┴── Trillium Base (Pi 5) ──┐      ┌── NAS (read-only) ──┐
 │ 1 TB SSD /data/tbase: adjunct library    │◄─────│ Media/Spoken (master)│
 │ tbase-music::spoken index, manifest v1   │      └──────────────────────┘
 │ sync hub: resume logs, copy records      │      ┌── Mac mini ──────────┐
 │ console Spoken app (wide reference UI)   │◄────►│ Librarian: catalog,   │
 └──────────────────────────────────────────┘      │ sidecars, copy register│
                                                   └──────────────────────┘
```

- **Daemon + UI split** (like MPD + Music): playback continues when Paul goes
  Home or to the clock; a small CLI (`zpod-spoken status|play|pause|rescan|
  export-state --json`) gives T-Base and SSH the same control. Control socket
  `/run/zpod/spoken.sock`, line-based JSON.
- **Audio out = a pipe into `aplay`**, exactly like Pipit (no alsa-lib linked
  into the static binary, no mixer access). 200 ms buffer. MPD is paused via
  the existing `MpdExclusive` (zpod-music-core) while spoken plays and left
  paused afterwards (never auto-resumed). Starting music from the Music app
  stops spoken playback (the daemon watches MPD state). The ALSA `Digital`
  mixer stays owned by `zpod-buttons`; the spoken app has its own software
  gain in Settings only.
- **Same sink switch as the parked AirPlay plan** later: the PCM can go to
  the RAOP sender instead of `aplay`.

### 3.2 Engine and the CPU budget (Pi Zero W, ARM1176 1 GHz, no NEON)

Pipeline per item: read file → decode to f32 (mono kept mono) → Sonic
time-stretch at the item's speed → integer upsample to 44.1/48 kHz when the
source is 11.025/22.05/16 kHz (×4/×2/×3, cheap) → S16 → `aplay`.

| Stage | Estimate at 1.0x | At 2.0x | Basis |
|---|---|---|---|
| MP3 decode, 44.1 kHz mono (the common case) | 6-10 % | 12-20 % | mpg123 on ARM11 runs ~5 % per stereo stream; symphonia pure Rust assumed 2-3x slower; mono halves it; decode cost scales with speed |
| MP3 decode, 16-22 kHz mono | 3-5 % | 6-10 % | proportional to rate |
| AAC-LC 44.1 kHz stereo (Bisbee) | 12-20 % | 25-40 % | heavier than MP3 |
| Opus 48 kHz mono (pure-Rust `opus-rs`, as T-Base uses) | 15-35 % | 30-70 % | **highest risk**; libopus is NEON-optimised, the Zero has none |
| Sonic stretch, 44.1 kHz mono | 2-6 % | 2-6 % | Librarian's x86 bench 0.07-0.2 % of a core; ARM1176 assumed 20-40x slower |
| Upsample + S16 + pipe + aplay | 2-4 % | 2-4 % | Pipit's aplay pipe measured low |
| UI idle (screen static) / redraw | ~1 % / bursts | | launcher experience |

**Budget: ≤ 35 % CPU at 2.0x for MP3 mono, ≤ 15 MB RSS for the daemon.**
Reference point: the AirPlay sender test today ran at 5.9 % with the system at
21 %. All numbers above are **estimates until M0 measures them on the
device**. If Opus at 2x does not fit, T-Base converts Opus to MP3 (mono,
64 kbps, 44.1 kHz) at transfer time for the ZPOD only, the same rule as
HE-AAC (Paul's "add opus" decision stands for T-Base and Apple).

Above 2.5x Sonic can downmix stereo to mono first (speech loses nothing).
Denormals flushed at thread start (`flush_denormals`, moving into `zpod-dsp`).

### 3.3 Chapters and the item timeline

Precedence (pcore §5.3): `Extras/chapters.tsv` (Librarian's, explicit) →
embedded M4B chapters (`chpl`/chapter track via `mp4ameta`, MIT/Apache) →
ID3 CHAP/CTOC → one chapter per file. A multi-file item is one timeline;
chapters can span files. The scrubber and "time left" are chapter-relative
by default, book-relative on toggle. M4B support is built and tested with
generated fixtures even though no M4B is filed yet.

### 3.4 Position store on `/data` (survives A/B updates)

A/B updates replace only the system slots (p2/p3); `/data` (p4) is never
touched, so everything below survives updates and the Square-held fallback.

```text
/data/zpod/appdata/spoken/
  device.json         # device id (random, made once), schema version
  state.json          # compacted snapshot: per item_id resume, speed, finished, last_played
  state.log.jsonl     # append-only since the snapshot (one line per change)
  bookmarks.jsonl     # add/remove records (add-wins set with tombstones)
  settings.json       # skips, smart rewind, sleep default, gain, default speed per kind
  local-changes.jsonl # trashed / trash-emptied items, for T-Base's sync (→ copy-register `remove`)
  index.json          # rebuildable cache of the on-device index
```

Record (pcore §6.3 plus T-Base's `ItemState`, so both merge):

```json
{"t":"2026-12-01T18:00:00-08:00","hlc":"1796177000000:0:zpod-3f2a","device":"zpod-3f2a","user":"paul",
 "item_id":"77f5c234-7a62-5e6b-80ef-24c916324b93","pos_ms":7381000,
 "chapter":3,"chapter_offset_ms":181000,"file_sha256":"52ca…","file_off_ms":181000,
 "speed":1.6,"finished":false}
```

- Written on pause, stop, chapter change, speed change, sleep, every 30 s
  while playing, and on the battery monitor's low-battery event: about 120
  short appends an hour; compaction at daemon start (write temp, fsync,
  rename). A torn last line is ignored on read.
- Restore order: `file_sha256` + `file_off_ms`, then `pos_ms`, then chapter.
- Smart rewind on resume: 3 s after > 30 s paused, 10 s after > 5 min,
  30 s after > 1 h (same as T-Base).

### 3.5 On-device library and index

- Items live at `/data/media/spoken/<Creator>/<Title (Year)>/` — the same
  relative path as the archive and the T-Base drive, so Paul can recognise
  them over SSH/SMB — and are found by `item_id` through the manifest.
  Incoming copies stage in `/data/media/spoken/.incoming/<item_id>/` and are
  renamed into place only after sha256 verification (a cancelled copy leaves
  nothing visible).
- Each item is a full copy of the archive folder: audio, `item.yaml`,
  `files.tsv`, `probe.tsv`, `Extras/chapters.tsv`, `cover.jpg` (or a
  derived copy with its own `files.tsv` and a `derived_from` record).
- Index: loaded into memory at daemon start from the manifest and the item
  sidecars (`index.json` as a cache). No SQLite. 300 items ≈ < 1 MB.
  Search keys per item: title, creator, narrators, series name, categories,
  genres, kind, year; folded to lowercase ASCII (diacritics removed) and
  prefix-matched per word. Ranking: exact title prefix > word prefix in title
  > creator/series > narrator/category; in-progress items first on ties.
- Reuse `tbase-music::spoken::{model, store}` types if they build for
  ARMv6 musl without rusqlite (ask to T-Base, §5); otherwise pin pcore crates
  when they exist. `sort_key` comes from the single shared copy.

### 3.6 Screens (320x240, status bar 20 px, 7 list rows of 30 px)

```text
 Spoken (home)                      Now listening
┌────────────────────────────────┐ ┌────────────────────────────────┐
│12:41  ▮▮▮ 82%       Wi-Fi  ▶   │ │12:41            1.6x ☾25m  82% │
│┌────┐ Altered Carbon           │ │┌──────┐ Altered Carbon         │
││cvr │ Part 7 of 18             │ ││ 96px │ Richard K. Morgan      │
││64px│ 9h 12m left at 1.6x  ▶OK │ ││cover │ Part 7 of 18           │
│└────┘ ████████░░░░░░  46%      │ │└──────┘ Todd McLaren           │
│ Continue listening          3 ▸│ │ 23:14 ━━━━━━━●──────── -36:46  │
│ Browse                        ▸│ │ book ▬▬▬▬▬▬▬▬▬░░░░░░░ 46%      │
│ Search                        ▸│ │ ◀15  ▶❚❚  30▶   [Back to 1:02:10]│
│ On this ZPOD    6.2 GB · 28   ▸│ │ ▲▼ speed  ● chapters  ▲bkmk ■sleep│
│ Bookmarks                     ▸│ └────────────────────────────────┘
└────────────────────────────────┘
```

| Screen | Content |
|---|---|
| **Home** | "Continue" card for the last item (OK = resume); then rows: Continue listening (in progress, newest first), Browse, Search, On this ZPOD (size, count), Bookmarks, Settings |
| **Browse** | Authors · Series · Kinds · Categories · Narrators · Progress (Not started / In progress / Finished) · Recently added · All titles. Counts on the right |
| **Item lists** | 32 px cover, title, `creator · 17h 12m` and a thin progress bar or ✓ finished; series ordered by volume; hold Up/Down = letter jump (as Music) |
| **Book page** | cover 96 px, title, author, narrator, kind, length, time left at speed, size on device; actions: Resume/Play/Play again · Chapters · Bookmarks · Details · Mark finished · Remove from ZPOD |
| **Now listening** | as drawn: chapter scrubber with elapsed / remaining at speed, book progress line, speed and sleep in the header, transient "Back to h:mm:ss" after any jump > 60 s (15 s) |
| **Chapters** | grouped by part/disc where `chapters.tsv` says so; ✓ listened, accent = current; OK jumps (with undo) |
| **Bookmarks** | per book and global; time, chapter, optional note (typed with the text entry) |
| **Speed** overlay | big `1.6x` while Up/Down are pressed; presets on OK: 0.8 1.0 1.2 1.4 1.6 1.8 2.0 2.5 3.0 |
| **Sleep** overlay | Off · 10 · 15 · 30 · 45 · 60 min · End of chapter; last 30 s fades out; any button in the fade adds the same time again |
| **Search** | text entry on top (zpod-ui `textentry`, unmasked, `abc/123` grid or a USB keyboard), results update after each character; scope chip (All / On this ZPOD / In progress); recent searches |
| **On this ZPOD** | storage bar (Spoken · Music · Other · Free of 115 GiB); sort by size / last played / finished first; each row size + state (in progress / finished / not started / arriving 62 %); actions: Remove (to trash); bulk: *Remove finished*, *Empty trash*; "Arriving" section for copies in flight. These are plain local copies (no checkout/return) |
| **Settings** | skip back/forward lengths, smart rewind on/off, default speed per kind (e.g. podcasts 1.4x), sleep default, spoken gain, "remove finished after N days" (off by default) |

### 3.7 Button map

Consistent with Music (MUSIC-PLAYER.md) where it can be, but tuned for
listening: speed and skips are the most used controls.

| Button | Lists / pages | Now listening |
|---|---|---|
| Up / Down | move (autorepeat); hold = letter jump / page | **speed +0.1x / -0.1x** (0.5-3.0, overlay) |
| Left | back | **back 15 s** (hold = scrub back, accelerating; release seeks) |
| Right / OK | open / play | Right = **forward 30 s** (hold = scrub forward); **OK = chapters** |
| Circle | open | **Back to** the place before the last jump (when shown); otherwise book page |
| Triangle | jump to Now listening | **add bookmark** (toast "Bookmark 1:23:45") |
| Square | **search** (from any list) | **sleep timer** (cycles; hold = sleep menu) |
| X | back (X on Home exits to the launcher) | back to the list; playback continues |
| Play | play / pause the current item | play / pause (smart rewind on resume) |
| Home | launcher; playback continues | same |
| Vol +/- | unchanged: `zpod-buttons` sets `Digital`; the app only shows the toast | same |

Decision for Paul: Up/Down as speed (recommended, the BookPlayer/Libby
"speed is always one press away" model) versus Up/Down = previous/next
chapter (then speed moves under OK).

### 3.8 Adjunct library on the 1 TB SSD (T-Base owns it)

Keep T-Base's layout and add only what the ZPOD flow needs:

```text
/data/tbase/                          (pilab, exFAT 1 TB)
  library/spoken/<Creator>/<Title>/   full item folders (Librarian's sidecars), temp or pinned
  derived/zpod-spoken-v1/<item_id>/   (new) ZPOD copies of items the Zero cannot decode well
                                      (HE-AAC; Opus if M0 says so): MP3 mono 64 kbps 44.1 kHz,
                                      + item.yaml, files.tsv (of the derived files), chapters.tsv,
                                      derived_from.json {item_id, sha256_of_files_tsv, recipe}
  staging/zpod/<device>/<item_id>/    outbound staging for a push in progress
  manifest.json                       the Pi's own copies (manifest v1)
  devices/<device>/manifest.json      (new) mirror of each ZPOD's manifest, as last synced
  devices/<device>/state.log.jsonl    (new) each device's resume log as received (hub input)
```

Catalog compatibility: every item folder is a byte-for-byte copy of the
Librarian's (sha256 in `files.tsv`), so the same parser reads NAS, SSD and
ZPOD copies. The Librarian registers the SSD and each ZPOD as libraries
(`libraries/pilab-ssd-spoken.yaml`, `libraries/zpod-spoken.yaml`, role
`copy`), so holdings can show where every copy is. Growing the adjunct
library = the Librarian files more of `Audio Books/` (21 GB unfiled) into
`Spoken/`, then T-Base pulls by genre/series as Paul asks.

### 3.9 Copy flow (copies, not checkouts)

Decision (Paul, via the Librarian, 1 Dec 2026): there is **no checkout or
return**. A spoken item on the pilab SSD or on a ZPOD is just a *copy*; a
full-quality (original-profile) copy whose hash matches also counts toward
redundant storage. The Librarian's copy register is
`/Volumes/Media/_meta/catalog/copies/copies.jsonl` (schema
`media-archive.copy/v0.1`, `~/music-catalog` e297062, `tools/copies.py
record|verify|remove|list|redundancy|validate|holdings`), with
`copies/holdings.tsv` giving each item's redundancy count. Records are keyed
by (item_id, library, profile); the last line wins; state is
present / stale / removed / failed. Only **present, original-profile** copies
with a matching `sha256_of_files_tsv` count; `zpod-spoken-v1` transcodes never
count. Nothing here reads or writes `circulation/` (dropped).

```text
 1 choose   Paul picks items in the T-Base console (Spoken > select > "Copy to ZPOD"),
            or on the ZPOD (Home > Get more, when on Wi-Fi: lists the T-Base library
            through its /spoken API), or from the Mac mini (push script).
 2 prepare  T-Base picks the source: SSD copy if present, else NAS (read-only).
            Original files are preferred (they count toward redundancy); a
            zpod-spoken-v1 transcode only when the Zero cannot decode the original.
 3 transfer T-Base pushes over SSH with rsync --partial into
            /data/media/spoken/.incoming/<name>/ (resumable; Wi-Fi 1-2 MB/s:
            Altered Carbon 247 MB ≈ 2-4 min, all 28 filed items 6.9 GB ≈ 1-2 h);
            verifies sha256 on the ZPOD against files.tsv, renames into place
            (the player rescans by itself within 10 s); T-Base records the copy
            (`copies.py record`, library zpod-spoken, profile original or
            zpod-spoken-v1).
 4 listen   Offline on the ZPOD. Positions, bookmarks and finished go to the
            device's own log (pos_ms stays device-local).
 5 sync     Whenever T-Base can reach the ZPOD: pull the state log and
            local-changes.jsonl; merge last-write-wins (tbase-spoken-model
            `sync::merge_lww`, HLC `wall_ms:counter:node`); push merged state back;
            device proposals (bookmarks chapter-relative, finished, ratings; never
            raw positions) go to the Librarian's proposals/spoken/ inbox.
 6 remove   "Remove from ZPOD" moves the folder to /data/media/spoken/.trash/<date>/
            (space visible at once) and logs {op: trashed, item_id, library,
            sha256_of_files_tsv} in local-changes.jsonl. The ZPOD never writes the
            copy register: T-Base's sync turns the log line into a `remove` event.
```

The ZPOD never needs NAS credentials; the NAS stays read-only for everyone
except the Librarian's filing.

Fallback while T-Base's push is being built (built, M3):
`scripts/zpod-spoken-push.sh <item folder…>` from the Mac mini (dry run,
`.incoming` staging, sha256 verify against `files.tsv`, no overwrite, atomic
rename, chown to the app user). It copies originals as they are and prints
the copy-register line for T-Base to record; it does not write the register.

### 3.10 Who owns what

| Area | Librarian (Mac mini, `~/music-catalog`) | T-Base (pilab, `nymble/trillium-base`) | ZPOD (`nymble/zpod`) |
|---|---|---|---|
| Master files, filing, sidecars (`item.yaml`, `files.tsv`, `probe.tsv`, `chapters.tsv`, covers, series/collections), kinds | **Owns** | reads | reads (copies) |
| Library records (`libraries/*.yaml`), copy register (`copies/copies.jsonl`, `holdings.tsv`, redundancy), annotation intake (bookmarks, finished, ratings) | **Owns** | reports | reports via T-Base |
| Adjunct library on the 1 TB SSD, its manifest, pull/pin/evict | | **Owns** | |
| Library index crate (`tbase-music::spoken` → pcore-index), `sort_key`, manifest v1 types | schema input | **Owns** (others pin) | pins |
| Transfer to the ZPOD, transfer-time conversion, `/data/tbase/` on the ZPOD, sync hub, recording copies in the register, console UI | | **Owns** | provides `zpod-spoken` CLI + rules |
| On-device player (daemon, UI), Sonic integration for ARMv6, `zpod-dsp` (`flush_denormals`, `MpdExclusive`, `Stretcher` trait), `/data/media/spoken`, `/data/zpod/appdata/spoken`, device-side management and search | | pins `zpod-dsp` | **Owns** |
| Wide reference UI | | **Owns** | follows its model |

---

## 4. Decisions for Paul

1. **Button map**: Up/Down = speed (recommended) or chapter.
2. **Opus on the ZPOD**: native decode if M0 shows it fits at 2x, otherwise
   T-Base sends an MP3 copy for the ZPOD only (recommended rule; decide after
   M0).
3. ~~Checkout authority~~ — decided: no checkouts; copies only, recorded by
   T-Base in the Librarian's copy register (§3.9).
4. **Device-side removal**: the ZPOD may remove items itself (to trash,
   reconciled at the next sync). Recommended yes.
5. **Auto-remove finished** items after N days: off by default (recommended).
6. **Placement**: Spoken as its own app on the launcher (with Music), fitting
   the pending menu restructure (t212u).
7. **Go-aheads needed later**: running the M0 benchmark on the attached ZPOD
   (copies a test binary and a few audio files into `/data/tmp`, pauses MPD,
   restores it), and publishing a test image (M5).

---

## 5. Contract asks (drafts for the parent to relay; not sent)

See the report that accompanies this commit; summarised:

- **Librarian:** copy register (done: `copies/copies.jsonl`); register the SSD and
  ZPOD as copy libraries; annotation proposals keyed by `item_id` for spoken;
  keep `probe.tsv` rate/channels; any M4B/HE-AAC sources Paul owns for test
  items; per-kind player defaults (`player.resume`, default speed); read
  `catalog.v1` `kind: spoken` lines from the ZPOD.
- **T-Base:** manifest v1 types as a pinnable no-C crate; single-writer rule
  for `/data/tbase/` on the ZPOD; the push recipe (`.incoming` → rename,
  rsync `--partial`, `zpod-spoken rescan`); `derived/zpod-spoken-v1`;
  state-log merge and `hub-state.json`; a "Send to ZPOD"/"On ZPOD" view; an
  API endpoint so the ZPOD can request a copy; the `Stretcher` trait in
  `zpod-dsp` (Sonic default, their WSOLA as a second backend);
  whether `tbase-music::spoken::{model,store}` builds for ARMv6 musl.

---

## 6. Milestones and estimates (working days, ZPOD side)

| M | Scope | Est. | Gate |
|---|---|---|---|
| **M0** spikes | Static ARMv6 bench binary (Mac mini build): symphonia MP3 (44.1 mono/stereo, 16 kHz), AAC-LC, Opus (`opus-rs`) at 1x/2x/3x; Sonic at 1-3x; aplay pipe; RSS. Fixtures copied from `Spoken/` (Altered Carbon part, Bisbee track, Punic Nightmares episode, Pimsleur lesson). Render Sonic vs T-Base WSOLA samples on the Mac for a blind listen by Paul | 2-3 | **Go-ahead to run on the ZPOD**; Opus decision |
| **M1** engine + daemon | `zpod-spokend`: decode, Sonic, upsample, aplay sink, MpdExclusive, chapter sources (tsv, per-file, ID3 CHAP, M4B with fixtures), item timeline, resume log + compaction, smart rewind, sleep, bookmarks, undo jump; socket + CLI; host tests + simulator | 4-5 | CPU/RSS within budget on the sim profile |
| **M2** UI | Home, Now listening, Chapters, Bookmarks, Browse lists, Book page, speed and sleep overlays, Settings; simulator screenshots for Paul | 4-5 | Paul's review of screenshots and button map |
| **M3** search + local management | in-memory index + search screen (textentry reuse), On this ZPOD (sizes, free space, trash, remove finished), `catalog.v1` spoken lines; `scripts/zpod-spoken-push.sh` fallback from the Mac mini | 3 | |
| **M4** copies + sync | receive path, read `/data/tbase/manifest.json`, `local-changes.jsonl`, state export/import with T-Base, "Get more" over the T-Base API | 3-4 (plus T-Base's side) | T-Base contract agreed |
| **M5** image + hardware test | app + daemon in the Buildroot image (A/B update, Square-held fallback kept), TEST-BR-testN Spoken section, battery and CPU on device | 2 | **Release go-ahead** |
| M6 later | trim silence, voice boost/compressor, per-kind speed defaults, listening history, AirPlay sink (with AIRPLAY-TX-PLAN) | 3-5 | |

**Total to a first hardware-testable player (M0-M3 + push script): about
13-16 working days; with copies/sync and the image (M4-M5): about 18-22.**
M1 and M2 can overlap once the socket protocol is fixed.

## 7. Risks

- ARMv6 decode cost (Opus, AAC-LC at speed) is unmeasured: M0 first.
- `libsonic` and `opus-rs` are young single-maintainer crates: vendor Sonic,
  keep Opus behind an adapter with a conformance check against the Mac.
- MPD coexistence: pausing MPD over its socket works for Pipit; confirm no
  click/underrun when the DAC changes hands.
- Two writers to `/data/tbase/` on the ZPOD would corrupt the manifest: the
  single-writer rule in §3.9 avoids it.
- Power loss mid-write: atomic rename + append-only logs; mid-copy:
  `.incoming` staging.
- exFAT name mapping on the SSD: transfers use the manifest's `files[].rel`,
  never re-derive names.

---

## 8. Build status (branch `spoken-app`, 1 Dec 2026)

M1-M3 built first pass, GUI first (no release, no image; installed and tested on a ZPOD, see 8.1):

- `apps/crates/spoken` (`zpod-spoken`, bin `spoken`): background player
  (`spoken --daemon`: symphonia decode → mono → Sonic at speed → S16 → `aplay
  plughw:CARD=sndrpiaoidezpod`, MPD paused/output handed back, own gain, never
  the `Digital` mixer), socket protocol + CLI (`spoken status|library|storage|
  rescan|pause|toggle|stop|cmd '<json>'`), per-book resume (JSONL log +
  snapshot in `/data/zpod/appdata/spoken`), chapters (chapters.tsv / files),
  15/30 s skips, smart rewind, sleep timer with fade and end-of-chapter,
  bookmarks, jump undo, finished, remove to trash, in-memory search, library
  rescan on change. `player.resume` (auto = off for spoken-word albums) and
  `player.default_speed` from item.yaml are honoured.
- UI: Home (Continue card), Now listening, Chapters, Browse (Authors, Series,
  Kinds, Narrators, Categories, Recently added, progress filters), item
  lists with covers, Book page, Search (text-entry grid, live matches;
  Triangle shows results), On this ZPOD (storage bar, remove finished, empty
  trash), Bookmarks, Settings; speed overlay and toasts.
- `apps/packages/spoken` (manifest, icon; Home menu after Music),
  `apps/tools/spoken-sim.sh` + `tools/sim/spoken.txt` (headless screenshots),
  `scripts/zpod-spoken-push.sh`.

Not yet: tbase-spoken-model pin (position log in its StateRecord/HLC form,
manifest parsing), embedded
chapters (M4B, ID3 CHAP), letter jump, recent searches, per-kind default
speed setting, USB keyboard in search, "Get more", sync (M4).

### 8.1 Device test, 1 Dec 2026 (Pi Zero W, image test8 v0.13.0, USB)

Installed with `zpod-app-push.sh` (spoken 0.1.0) and six items pushed with
`zpod-spoken-push.sh` (1.7 GB, free space 111 GiB of 118): Foundation and
Empire (MP3 mono, 10 files), Trader to the Stars (MP3 mono, 27 files), Punic
Nightmares (Opus mono 48 kHz, 3 chapters), Class Clown (MP3 stereo, spoken-word
album, `resume` off), A People's History of Bisbee (AAC-LC stereo, 60 files,
1.3 GB), X Minus One (MP3 16 kHz mono). Keys were injected through the real
`zpod-buttons` evdev node; screens are the app's own framebuffer, saved by an
opt-in test hook (only when `<state>/testhook` exists).

Daemon CPU, % of one core (Pi Zero W, 12 s windows; `aplay` adds 1%, the UI
under 0.5%):

| item (format)                 | 1.0x | 1.5x | 2.0x |
|-------------------------------|-----:|-----:|-----:|
| Foundation (MP3 mono 44.1k)   |  6.4 | 13.6 | 18.8 |
| Class Clown (MP3 stereo 44.1k)| 10.9 | 20.1 | 28.0 |
| Bisbee (AAC-LC stereo 44.1k)  |  9.7 | 17.8 | 25.4 |
| Punic (Opus mono 48k)         |  8.8 | 18.8 | 25.3 |
| X Minus One (MP3 16k mono)    |  2.6 |  4.9 |  6.6 |

Daemon RSS 3-4 MB. Worst case (stereo 2.0x) 28%: enough headroom, and no
underruns in any run.

Passed on the device: launch via the launcher; playback through aplay; MPD
paused and its output disabled while playing, output re-enabled and left
paused on pause (Digital mixer untouched at 80%); speed 1.0/1.5/2.0; skips;
chapter jump; bookmark (and jump to it from the Bookmarks list); sleep timer
(end of chapter stopped at the chapter end, 1 minute timer paused after 60 s
and handed the DAC back); app stop/relaunch with the daemon still playing and
the position, speed and bookmarks intact; daemon killed, UI restarted it and the
place was kept (sleep timer is not persisted); Class Clown starts at 0 every
time; Remove to trash as user `zpod` (`.trash/<date>/`, one `trashed` line in
`local-changes.jsonl`, cancel leaves it alone), Empty trash (`trash_emptied`);
rescan: a pushed item showed up on Home within seconds, with its cover.

Fixed after the test: push script (openrsync has no `--chmod`; `/data/media/
spoken` came out 0700 so the `zpod` user could not read it; now staged items
are chmod/chown'd before the atomic move), AppleDouble `._*` files in the
package, a list page left empty after its last book was removed ("Nothing
here yet") now closes, the Storage screen title no longer truncates.
