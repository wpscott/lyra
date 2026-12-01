# lyric-overlay

A lyric renderer for Windows that reads playback state from the system media
session (SMTC) instead of from a player plugin. The end goal is one core with two
delivery vehicles: a standalone C ABI DLL that draws an overlay, and a native OBS
source that renders the same scene through libobs.

Status: start a song and either run `lyr-host` (the DLL overlay) or add the
`Lyric Overlay` source in OBS. Both find the lyrics, follow the playhead and draw
the same scene; only the presentation differs.

## Layout

| Crate | Responsibility | Deps |
| --- | --- | --- |
| `lyr-model` | Line/syllable model, timeline cursor, validation | none |
| `lyr-parse` | Format detection, LRC, enhanced LRC, Lyricify Syllable/Lines | `lyr-model` |
| `lyr-clock` | Media clock: extrapolation, drift slew, seek detection | none |
| `lyr-scene` | Layout and a backend-neutral draw list | `lyr-model` |
| `lyr-resolve` | Local files, cache, LRCLIB lookup and matching | `serde_json`, `windows` |
| `lyr-smtc` | Session manager watcher, event stream, filetime age | `windows` |
| `lyr-render` | Glyph rasteriser, font lookup, PNG writer, layered window | `ab_glyph`, `image`, `windows` |
| `lyr-abi` | C ABI, engine lifecycle and the `lyric_overlay.dll` cdylib | all |
| `lyr-cli` | Preview tool: dump, seek, digest, playback, live follow | all |
| `lyr-demo` | Frame to PNG, or a live overlay window | all |
| `lyr-obs` | OBS Studio source plugin, `lyric_obs.dll` | all + libobs |
| `lyr-host` | Black-box C-style host that loads the DLL at run time | `windows` only |

The model, parsers, matcher and clock are pure `std`.

## Quick start

```powershell
cargo test --workspace                            # 160 tests
cargo run -p lyr-host -- --seconds 30              # DLL overlay through the C ABI
cargo build -p lyr-abi                            # produces lyric_overlay.dll
cargo run -p lyr-host -- --seconds 30              # drives the DLL through the C ABI

# start something playing, then:
cargo run -p lyr-demo -- --window --follow

# with a specific lyric file instead of lookup
cargo run -p lyr-demo -- fixtures/demo.lrc --window --follow

# one frame to a PNG
cargo run -p lyr-demo -- fixtures/demo.lrc --at 9800 --out frame.png

# text-only preview of the same session
cargo run -p lyr-cli -- fixtures/demo.lrc --follow
```

`--window` creates a borderless, click-through, always-on-top strip at 55 % of the
screen height; Escape closes it. Without a lyric file, the demo asks LRCLIB for
whatever is playing.

Options worth knowing: `--cache DIR` and `--library DIR` (a folder of
`Artist - Title.lrc` files), `--backdrop light|dark|none`, `--shadow none`,
`--seconds N`.

## How a track gets lyrics

1. **Local library.** Each `--library` directory is walked once per track and file
   names are scored against the track, so `Taylor Swift - Cruel Summer.lrc` wins
   over anything fuzzy.
2. **Cache.** `%LOCALAPPDATA%\lyric-overlay\lyrics\<hash>.lrc`, falling back to
   `%APPDATA%` and `%TEMP%` when the profile is locked down. Writes go through a
   temporary file so a crash cannot leave a truncated lyric.
3. **LRCLIB.** `/api/get` for an exact match, then `/api/search` scored locally.
   Only synced records are accepted; a plain-text lyric is useless to an overlay.

Matching normalizes both sides first: brackets dropped, punctuation removed,
casing folded, CJK kept. Title dominates the score, artist next, duration breaks
ties, and a candidate under 0.55 is rejected rather than shown wrong.

Resolution runs on its own thread, so a network round trip never stalls a frame.

## Verifying without a media player

`fake-player` publishes a muted MediaPlayer session, and can impersonate a track
so the lookup path is exercised end to end:

```powershell
# terminal 1: any audio file, but a session that looks like a real track
cargo run -p lyr-smtc --bin fake-player -- "C:\path\track.flac" --seconds 60 --title "Cruel Summer" --artist "Taylor Swift"

# terminal 2
cargo run -p lyr-demo -- --window --follow --seconds 60
cargo run -p lyr-smtc --bin smtc-probe -- --seconds 20
```

Measured on this machine: MediaPlayer refreshes its timeline roughly every six
seconds, `LastUpdatedTime` is accurate to within 200 ms, and the clock tracked
every report after the first with zero millisecond error. VLC 3.x publishes no
session at all, which is why the fixture exists.

## What works

- LRC dialects, enhanced LRC word timing, Lyricify Syllable and Lyricify Lines.
- SMTC discovery: metadata, duration, playback state, rate, timeline.
- Several players at once: every session is enumerated, and the one that is
  playing wins, then the one Windows calls current.
Players that publish no timeline (NetEase and KuGou do this) are read from
  the player's own process memory when the build is known, and fall back to
  a wall-clock estimate otherwise; see [docs/player-memory.md](docs/player-memory.md).
  `smtc-probe --solo cloudmusic` pauses the others and plays that one, and
  `LYR_SMTC_APP=cloudmusic` pins the watcher to it. `--play`, `--pause`,
  `--toggle`, `--next`, `--prev` and `--seek <ms>` address one player too.
- A clock that survives sparse, sometimes stale reports, with seek detection and
  a decaying correction that never jumps.
- Karaoke layout for syllable-synced and line-synced files, drawn as one
  boundary with a soft leading edge rather than per-character steps.
- Duet lines align to the singer's side; backing vocals stay centred and dim.
- Bilingual documents collapse into a line plus its translation: a same-timestamp
  pair in LRC or Lyricify Lines, and a text-only line after a timed one in
  Lyricify Syllable.
- Japanese furigana: `東京《とうきょう》`, `東京(とうきょう)` and `{東京|とうきょう}`
  become readings drawn above the active line. The parenthesised form only
  counts when the contents are kana and a kanji precedes it, so `(yeah)` stays.
- Rasterisation with real system fonts, per-character advances from the same font
  that draws, a halo so text survives a bright desktop.
- A layered window with per-pixel alpha, click-through, always on top, placed
  on any monitor by index.
- Lyric lookup: local files, cache, LRCLIB, then NetEase, with
  duration-weighted matching. A filename is scored as "Artist - Title" and as
  "Title - Artist". NetEase brings a translation when the record has one, and
  its search results carry a length, so the same duration rule applies.
- Matching rejects a candidate whose duration is more than ten seconds off,
  compares multi-artist strings one artist at a time, and retries a bracketed
  title without its suffix.
- Album art from the media session or a file, composed into a blurred,
  desaturated backdrop once per track and drifting slowly behind the text.
- The sung colour can come from the cover: the most vivid hue becomes the
  karaoke colour, lifted until it reads on a dark backdrop.
- An optional glow around the active line: two rings of copies in the sung
  colour, drawn under the shadow. Off by default, because it roughly doubles
  the frame time and a real blur pass would be cheaper.
- A notice when there is nothing to show: waiting, looking up, or no match.

## Performance

`lyr-demo --bench N` renders N frames and reports the cost. Release build,
400 frames, 12900KS:

| canvas | solid panel | artwork backdrop |
| --- | --- | --- |
| 1280x300 | 0.21 ms | 0.26 ms |
| 1920x1080 | 1.79 ms | 2.77 ms |
| 3840x2160 | 5.54 ms | 7.65 ms |

The first frame is slower while the glyph cache fills; the numbers above are
steady state. `fill_rect` computes its colour once and writes whole rows, and
the renderer writes a rect premultiplied rather than blended while the canvas is
still empty. Those two paths keep a 4K panel under six milliseconds.

## What does not work yet

- A GPU backend. Presentation is CPU rasterisation into a DIB: fine at 1280x300,
  not at 4K with a blurred background.
- TTML is detected and rejected with an explicit error rather than misparsed.

## Design notes

**The clock owns the truth.** SMTC reports a position together with the instant
it was valid, then stays quiet for seconds. The clock anchors on that pair,
extrapolates with the playback rate, and applies corrections as a decaying
offset so the displayed position is continuous at the sample instant.
`observe_age` projects forward rather than backdating, because a report's age can
exceed the clock's own uptime.

**A soak test found the clock bug.** Forty-five simulated minutes with jittered
reports, a seek, a pause and two rate changes. The first run drifted 142 seconds:
`raw_us` scales the whole segment by the current rate, so a rate change swapped
the multiplier without moving the anchor and rewrote the elapsed time. The fix
re-anchors at the current instant before adopting a new rate.

**Scenes are flat command lists.** `lyr-scene` never touches a device, so the same
output goes to the CPU rasteriser, to a text digest in a test, and later to a
`gs_*` backend inside OBS.

**CPU first.** A layered window plus `ab_glyph` produced a working overlay in one
afternoon and makes every frame diffable as a PNG. The GPU path is a performance
change behind the same `Scene`.

**No HTTP crate.** rustls needs a C compiler, and this MSVC install cannot run
one, so the resolver talks to WinHTTP directly: TLS, proxy detection and timeouts
come from the OS.

## Lyric effects

[docs/lyric-effects.md](docs/lyric-effects.md) surveys six lyric tools: YY 开播,
Folia, LMP34, dsh-netease-lyrics, and the MoeKoe plugin set. Each idea lands in a
table against this scene and renderer. The feathered wipe, the gradient fill
and the glow are built; glow costs about a doubled frame time because it is a
ring of copies rather than a blur. Glass cards need rounded rects, and particles
or a spectrum are subsystems of their own.

Vertical (縦書き) layout is planned for Chinese and Japanese text. It accepts
Han, kana, CJK punctuation and digits; a document containing Latin or Hangul
renders horizontally, because Latin in a column needs a rotation the renderer
does not have.

## The C ABI

`cargo build -p lyr-abi` produces `target/<profile>/lyric_overlay.dll` and its
import library. The header is [lyric_overlay.h](crates/lyr-abi/include/lyric_overlay.h).

```c
LyrOptions options = { .struct_size = sizeof(LyrOptions), .width = 1280, .height = 300,
                       .top_fraction = 0.55f,
                       .flags = LYR_FLAG_FOLLOW | LYR_FLAG_RESOLVE | LYR_FLAG_WINDOW };
LyrEngine *engine = lyr_create(&options);
lyr_set_event_callback(engine, state, on_event);
lyr_start(engine);
/* ... */
lyr_destroy(engine);   /* stops the runtime thread first */
```

Ten exports, unmangled:

```text
lyr_abi_version  lyr_create  lyr_destroy  lyr_start  lyr_stop
lyr_is_running   lyr_set_event_callback  lyr_set_lyrics_text
lyr_set_offset_ms  lyr_last_error
```

Contract details worth knowing:

- Every entry point is wrapped in `catch_unwind`; a panic becomes
  `LYR_E_INTERNAL` instead of unwinding into the host.
- `struct_size` is checked on create. The fields after `library_dir` are optional:
  a caller built against the shorter header passes that size and gets the
  defaults, while a full struct carries the font family, size and colours.
- A family name is resolved through the Windows font registry, so `font_family`
  takes `Segoe UI` rather than a path; `font_path` still wins when both are set.
  One registry value can name several families, as in `Microsoft YaHei &
  Microsoft YaHei UI`, and either name reaches the same file.
- `font_style` is a bit set: 1 bold, 2 italic. A family without the requested
  cut falls back to the closest one it ships. Lookup reads the per-user font key
  first, then the machine key.
- `art_path` points at a PNG or JPEG for the backdrop. Without it the overlay
  waits for the media session thumbnail.
- `monitor` picks the display for the overlay window; `0` is the primary, and
  an index past the end falls back to it.
- `LYR_FLAG_KEEP_TRANSLATION_LINES` (8) keeps bilingual pairs on the timeline
  instead of merging them, for files where the same timestamp means two singers
  rather than two languages.
- Errors are negative codes plus a thread-local message from `lyr_last_error`.
- Events are JSON on the runtime thread: `READY`, `TRACK`, `LYRICS`, `LINE`,
  `CLOSED`, `ERROR`, `STOPPED`. A host that wants to draw its own UI can set no
  window flag and consume `LINE` events instead.
- `lyr_destroy` joins the runtime thread, so a host never tears down while a frame
  is in flight.

`lyr-host` is a 250-line host that resolves every symbol with `GetProcAddress`;
`crates/lyr-abi/tests/abi_load.rs` does the same inside `cargo test`. Neither
links against the workspace, which is the point: the layout, the calling
convention and the lifecycle are exercised across the DLL boundary.

## The OBS plugin

`lyr-obs` builds `lyric_obs.dll`, an OBS 30 source that renders the same
`Scene` the overlay does.

```powershell
./scripts/make-obs-lib.ps1      # import library from the installed obs.dll
cargo build -p lyr-obs --release
# OBS 33 and later: copy lyric_obs.dll into
#   <obs>/plugins/lyric-obs/            (portable) or
#   C:\ProgramData\obs-studio\plugins\lyric-obs\
# OBS 32 and earlier: copy it into <obs>/obs-plugins/64bit/
# then add a "Lyric Overlay" source to a scene
```

Four things had to be right, and each was wrong at least once:

- **The import library.** OBS ships `obs.dll` but not `obs.lib`. The script
  generates one from the export table (`dumpbin` + `lib`), which also pins the
  plugin to the runtime that will load it. No C compiler is involved, because
  this machine's MSVC cannot run `cl.exe`.
- **`obs_module_set_pointer`.** `OBS_DECLARE_MODULE()` defines it, and libobs
  refuses any module that does not export it. The failure is logged at debug
  level only, so it looks like the DLL was never scanned.
- **A truncated `obs_source_info`.** The struct is declared up to `video_render`
  and registered with `obs_register_source_s(&info, 128)`. OBS memcpy's exactly
  that many bytes, so the plugin only has to match the common prefix of the
  running libobs, which is the compatibility mechanism OBS provides.
- **`obs_source_draw` needs an active effect.** With `OBS_SOURCE_CUSTOM_DRAW`
  no effect is bound and every frame logs "no active effect!". The source now
  declares plain `OBS_SOURCE_VIDEO`, binds its texture to the default effect's
  `image` parameter and calls `gs_draw_sprite`.

Properties: width, height, font family, weight, style, font size, sung, unsung
and idle colours (OBS colour values are `0xBBGGRR`), a lyric offset in
milliseconds, an artwork file used when the player publishes none, and a local
lyric folder searched before the network. The offset goes straight to the
clock, so it shifts the timeline rather than the text. A family name resolves
through the Windows font registry, so `Segoe UI` or `Impact` work without a
file path.

The same DLL registers a second source, `Lyric Spectrum`. It reads the final
audio mix through `obs_add_raw_audio_callback`, runs the 64-band analyser in
`lyr-spectrum`, and draws bars in the low-to-high colours. Its properties are
width, height, style (bars or mirrored), band count, sensitivity, the two
colours and a background toggle. `LYR_SPECTRUM_DEBUG=1` logs the peak band
twice a second to stderr.

`lyr-demo --frame <png> --frame-at <seconds>` writes the live frame once the
lyrics have arrived, which is how each player is checked on its own.

The frame is uploaded as one `GS_DYNAMIC` BGRA texture. libobs blends straight
alpha, so the premultiplied canvas is un-premultiplied on the way in.

## Releasing

`scripts/release.ps1` builds the workspace and writes two archives to `dist/`:

- `lyric-overlay-<version>.zip`: `lyric_overlay.dll`, `lyric_overlay.lib`,
  `include/lyric_overlay.h`, the README and both licence files.
- `lyric-obs-<version>.zip`: `lyric_obs.dll` in both layouts OBS accepts — the
  `plugins/lyric-obs/` folder OBS 33 reads first, and the legacy
  `obs-plugins/64bit/` one older versions read — with the same documents.

The OBS plugin is built against the 30.0.0 libobs ABI and loads unchanged on
later versions: the source struct is registered with its size, so a newer host
reads only the fields it knows. On OBS 33.0.3 the log shows
`obs_init_module(lyric_obs.dll)` succeeding, with an informational line naming
both versions.
## Next

1. A D3D11 backend once the visuals need more than text at 4K.
2. Tags inside the OBS source: per-line translation styling, a duet split.
3. Artwork animation: a slow drift and zoom instead of a still backdrop.

## License

MIT OR Apache-2.0. `ab_glyph`, `serde_json` and `windows` are MIT/Apache-2.0.
