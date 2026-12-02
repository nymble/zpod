# AirPlay transmit (ZPOD → AirPlay speakers): test results and plan

**Status: PARKED** (Paul, t223u, 1 Dec 2026: "capture that thought/plan").
Nothing here is in an image. The sender binary and patch exist only in the
Mac mini scratch folder `~/cb/scratch/airplay-test`; the patch is copied to
[`docs/patches/libraop-cliraop-paced-send.diff`](patches/libraop-cliraop-paced-send.diff)
so the work is not lost. Resume from "Feature plan" below when Paul says go.

## Question

Can the Pi Zero W ZPOD *send* audio to an AirPlay speaker (rather than be an
AirPlay receiver, which the stock image did with shairport-sync)?

**Answer: yes for AirPlay 1 (RAOP) speakers, at a low CPU cost once the
sender paces itself.** AirPlay-2-only targets (HomePod, recent AirPlay 2
speakers that refuse RAOP) need a different stack (see "AirPlay 2" below).

## What was tested (1 Dec 2026)

| | |
|---|---|
| Sender | `cliraop` from philippe44/libraop (upstream commit `c14088d`), built static for ARMv6 hard-float with the Buildroot toolchain inside the `zpod-br` container (`build-armv6.sh`, `-mcpu=arm1176jzf-s -mfpu=vfp`), 2.4 MB static binary `cliraop-zpod` |
| Licenses | libraop MIT; ALAC codec Apache-2.0; OpenSSL 1.1.1 (OpenSSL/SSLeay licence, EOL upstream) statically linked. Runs as a **separate process**, so it does not affect the `GPL-3.0-or-later OR LicenseRef-Commercial` code |
| Target | "Dining" speaker, `10.10.1.147:7000`, RAOP, PCM, unencrypted |
| ZPOD | test8 v0.13.0, Wi-Fi SSID Pilgrim at `10.10.1.104`; MPD paused for the test and left paused |
| Source | `tone75.pcm`, 75 s of 44.1 kHz S16 stereo raw PCM; run from `/data/tmp/airplay-test` by `zpod-run-test.sh` (pushed from the Mac, cleaned up after) |
| Command | `cliraop-zpod -p 7000 -v 35 -d 5 10.10.1.147 tone75.pcm` |

### Results

| Run | Sender loop | Sender CPU | Whole system busy | Played | UDP datagrams out | Resends / UDP errors |
|---|---|---|---|---|---|---|
| 1 (13:33 PT) | upstream: spins when the speaker's buffer is full | **~89 %** | **~92-100 %** (pegged; `/proc/stat` delta: 7,727 busy of 8,406 ticks) | 73.75 s of 75 s | 9,513 | 0 / 0 |
| 2 (16:08 PT) | **paced** (patch below) | **5.9 %** | **~21 %** (1,673 busy of 8,116 ticks, including the test harness, Wi-Fi and the launcher) | 73.75 s of 75 s | 9,519 | 0 / 0 |

Both runs: no `RcvbufErrors`/`SndbufErrors`, RSS stable, ~260 MB free RAM
throughout. Run 1 sounded right but left nothing for the UI, MPD or Wi-Fi;
run 2 leaves ~79 % of the CPU free. Paul was asked to confirm audibly that
run 2 had no gaps (steady tone ~4:08:29-4:09:43 PM PT).

### Why run 1 burned the CPU

`cliraop`'s main loop asks `raopcl_accept_frames()` and, when the answer is
"not yet", loops straight back: a busy-wait on a single-core ARM1176. On a
Mac that is invisible; on the Zero it takes the whole core.

### The paced-loop patch

`docs/patches/libraop-cliraop-paced-send.diff` (90 added lines in
`src/cliraop.c`, POSIX only, Windows path untouched):

- Compute the packet period from the session sample rate:
  352 frames / 44.1 kHz = **7.982 ms** per RAOP packet.
- After each sent chunk, advance an absolute `CLOCK_MONOTONIC` deadline by
  one period; if more than two periods late, snap forward (no bursts).
- When the speaker cannot take frames, `clock_nanosleep(TIMER_ABSTIME)` until
  the next deadline (relative `nanosleep` fallback on macOS).
- At EOF, sleep a period per loop while the speaker drains, instead of
  spinning.

Not yet offered upstream. If the feature goes ahead, carry it as a Buildroot
package patch (`buildroot/package/libraop/0001-cliraop-paced-send.patch`)
and offer it to philippe44/libraop.

## Feature plan (estimate 3-5 working days, unchanged by the CPU fix)

| # | Piece | Work | Estimate |
|---|---|---|---|
| A1 | **Package the sender** | Buildroot package for libraop (`cliraop` only, static or against the image's OpenSSL if present), paced patch, size check on the squashfs, licence files into the SBOM | 0.5-1 d |
| A2 | **Find speakers** | The image has no mDNS. Options: (a) a pure-Rust mDNS browse in our code (`mdns-sd`, MIT/Apache) for `_raop._tcp` / `_airplay._tcp`, run only while the picker is open; (b) enable avahi (already in the Buildroot tree, but a daemon); (c) libraop's own `libmdns`. Recommend (a). Parse TXT records (`et` encryption, `cn` codecs, `am` model) to grey out AirPlay-2-only devices | 1 d |
| A3 | **Output picker** | Settings > Audio output (and a shortcut in Music Now Playing): *ZPOD (DAC)* or a found speaker; remembered on `/data`; per-speaker volume (RAOP `-v`), never the ALSA `Digital` mixer | 1 d |
| A4 | **Hand the audio over** | MPD: add a `pipe`/`fifo` output (44.1 kHz S16 stereo) and enable it instead of the ALSA output while AirPlay is selected; a small supervisor (`zpod-airplay`) runs `cliraop` reading the FIFO, restarts it on drop, and switches back to the DAC on failure. The spoken player (SPOKEN-AUDIO-PLAN.md) uses the same sink selection: its PCM goes to `aplay` or to the sender | 1-1.5 d |
| A5 | **Latency and controls** | RAOP adds ~2 s of buffer: pause/seek feel slow; show "AirPlay: Dining" in the status bar; flush on seek; test with 2+ speakers (one at a time first) | 0.5 d |
| A6 | Hardware test sheet + docs | TEST-BR-testN section; battery cost with Wi-Fi streaming | 0.5 d |

Risks: Wi-Fi 2.4 GHz on the Zero W is ~1-2 MB/s; PCM RAOP is ~1.4 Mbit/s
(fine), ALAC would cut it but costs CPU. OpenSSL 1.1.1 is end of life: if
encrypted RAOP is never needed, build without it, or move to OpenSSL 3.
Multi-room (several speakers in sync) is not in the 3-5 days.

## AirPlay 2 option (not recommended for the Zero W)

- **OwnTone** (formerly forked-daapd, GPL-2.0-or-later) can send AirPlay 2
  to HomePods and AirPlay 2 speakers, multi-room. It would run as a
  separate process (keeping our code's dual licence intact), but it pulls in
  libav/ffmpeg, SQLite, libevent, libgcrypt, libplist, libsodium and avahi.
  Expect a large image increase and much higher CPU/RAM than `cliraop` on a
  512 MB single-core ARMv6; it is a better fit for the Trillium Base (Pi 5),
  which already sends to AirPlay speakers (T-Base `ad1438d`/`a8792c3`).
- A middle path for AirPlay-2-only speakers: the ZPOD streams to the
  Trillium Base (or plays from it) and T-Base fans out over AirPlay 2.

## Receiver (the other direction)

The stock vendor image announced itself as AirPlay receiver "ZPOD"
(shairport-sync; see `docs/vendor/HOWARDQIAO.md`). shairport-sync, avahi and
nqptp are in the Buildroot tree if receive is ever wanted; not planned.

## Where things are

| What | Where |
|---|---|
| Scratch build, binaries, test tones, logs | Mac mini `~/cb/scratch/airplay-test/` (`build-armv6.sh`, `cliraop-zpod`, `zpod-run-test.sh`, `zpod-run.log`, `zpod-run2.log`, `zpod-sender*.log`) |
| libraop clone with the patch applied (uncommitted) | `~/cb/scratch/airplay-test/libraop` |
| Patch | `docs/patches/libraop-cliraop-paced-send.diff` |
