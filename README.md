# Lyra

English | [简体中文](README.zh-CN.md)

Open the [style gallery](docs/demo/index.html) locally to preview 30 lyric
styles with music. The gallery includes 22 vertical layouts and works offline.
Toggle **Transparent background** (**T**) for any style. Click **Your image**
or drop a picture onto the player to preview it behind the lyrics and thumbnails.
The picture stays in your browser until you remove it or reload the page.

Lyra renders time-synced lyrics on Windows. It reads playback state from the
system media session (SMTC) instead of from a player plugin. One core serves two
front ends: a standalone C ABI DLL that draws an overlay, and a native OBS source
that renders the same scene through libobs.

Start a song, then run `lyra-host` for the DLL overlay or add a `Lyra Overlay`
source in OBS. Both find the lyrics, follow the playhead, and draw the same
scene; only the presentation differs.

## Layout

| Crate | Responsibility | Deps |
| --- | --- | --- |
| `lyra-model` | Line/syllable model, timeline cursor, validation | none |
| `lyra-parse` | Format detection, LRC, enhanced LRC, Lyricify Syllable/Lines, QRC, KRC, YRC, TTML | `lyra-model`, `flate2` |
| `lyra-clock` | Media clock: extrapolation, drift slew, seek detection | none |
| `lyra-scene` | Layout and a backend-neutral draw list | `lyra-model` |
| `lyra-style` | Style packages: schema, parsing, conversion to a theme | `lyra-scene`, `serde_json` |
| `lyra-resolve` | Local files, LRU caches, five lyric sources, and matching | `serde_json`, `flate2`, `aes`, `md-5`, `windows` |
| `lyra-smtc` | Session manager watcher, event stream, filetime age | `windows` |
| `lyra-players` | Playhead from KuGou and NetEase process memory | `windows` |
| `lyra-spectrum` | 64-band FFT analyser for the spectrum source | none |
| `lyra-render` | Glyph rasteriser, font lookup, PNG writer, layered window | `ab_glyph`, `image`, `windows` |
| `lyra-abi` | C ABI, engine lifecycle, and the `lyra_overlay.dll` cdylib | all |
| `lyra-cli` | Preview tool: dump, seek, digest, playback, live follow | all |
| `lyra-demo` | Frame to PNG, or a live overlay window | all |
| `lyra-obs` | OBS Studio source plugin, `lyra_obs.dll` | all + libobs |
| `lyra-host` | Black-box C-style host that loads the DLL at run time | `windows` only |

The model, clock, scene, and spectrum analyser use only `std`.

## Quick start

```powershell
cargo test --workspace                            # run the test suite
cargo build -p lyra-abi                            # produces lyra_overlay.dll
cargo run -p lyra-host -- --seconds 30              # drives the DLL through the C ABI
cargo run -p lyra-resolve --bin lyra-cache -- --help  # inspect or repair the lyric cache

# start something playing, then:
cargo run -p lyra-demo -- --window --follow

# with a specific lyric file instead of lookup
cargo run -p lyra-demo -- fixtures/demo.lrc --window --follow

# one frame to a PNG
cargo run -p lyra-demo -- fixtures/demo.lrc --at 9800 --out frame.png

# with a style package instead of ad-hoc flags
cargo run -p lyra-demo -- fixtures/bilingual.lrc --at 2200 --out styled.png --style styles/folia-night

# validate a style package before sharing it
cargo run -p lyra-style -- check styles/rose-garden

# text-only preview of the same session
cargo run -p lyra-cli -- fixtures/demo.lrc --follow
```

`--window` creates a borderless, click-through, always-on-top strip at 55% of the
screen height. Press Escape in the console that started it to close it. Without
a lyric file, the demo looks up whatever is playing.

Useful options include `--cache DIR`, `--library DIR` (a folder of
`Artist - Title.lrc` files), `--backdrop light|dark|none`, `--shadow none`, and
`--seconds N`. `--frame PNG --frame-at SECONDS` writes a live frame once the
lyrics arrive. Run `--help` for the rest.

## How a track gets lyrics

Lyra resolves the same track again whenever playback pauses, seeks, or the track
is reselected, so it tries the cheaper sources first:

1. **Run cache.** The last 1000 tracks resolved in this session, in memory.
2. **Local library.** Each `--library` directory, scored by file name, so
   `Taylor Swift - Cruel Summer.lrc` wins over anything fuzzy, and a file that
   names somebody else is not used. Files can be `.ttml`, `.qrc`, `.krc`, `.yrc`,
   `.syl`, `.lrc`, `.lines`, or `.txt`, which is also the order when a song has
   several. Lyra reads UTF-8, UTF-16, and GBK.
3. **Disk cache.** The last 1000 tracks across runs, using LRU eviction: the
   track used longest ago goes first. It lives at `%LOCALAPPDATA%\lyra\lyrics`, falling back to
   `%APPDATA%` and `%TEMP%` when the profile is locked down. Its `index.json`
   holds the identity, source, and use count.
4. **Every network source at once**, one thread each:

   | Source | Format | Timing |
   | --- | --- | --- |
   | QQ Music | QRC | per character |
   | KuGou | KRC | per character |
   | NetEase | YRC, then LRC | per character when the song has it |
   | LRCLIB | LRC | per line |
   | Apple Music | TTML | gated on a subscriber token |

   Answers rank by song identity first: a result whose title and artist both
   agree with the track beats one that shares only the title. Among equals,
   quality decides rather than arrival time: word-level before line-level, exact
   before searched. A source that fails is ignored while another answers. Only
   NetEase translates, and when both it and the winning lyric have the song, its
   translation goes under the winner's lines.

Matching normalizes both sides first: brackets are dropped, punctuation removed,
casing folded, and CJK kept. Title dominates the score, artist comes next,
duration breaks ties, and Lyra rejects a candidate scoring under 0.55 rather than
show the wrong lyric.

If a match is still wrong, remove it and refuse it from being served again. See
[docs/lyric-caching.md](docs/lyric-caching.md):

```powershell
cargo run -p lyra-resolve --bin lyra-cache -- --list
cargo run -p lyra-resolve --bin lyra-cache -- --forget "稻香"
```

Resolution runs on its own thread, so five parallel network requests never stall
a frame.

## Testing without a media player

`fake-player` publishes a muted MediaPlayer session and can impersonate a track,
which exercises the lookup path end to end:

```powershell
# terminal 1: any audio file, but a session that looks like a real track
cargo run -p lyra-smtc --bin fake-player -- "C:\path\track.flac" --seconds 60 --title "Cruel Summer" --artist "Taylor Swift"

# terminal 2
cargo run -p lyra-demo -- --window --follow --seconds 60
cargo run -p lyra-smtc --bin smtc-probe -- --seconds 20
```

## Features

- LRC dialects, enhanced LRC word timing, Lyricify Syllable, and Lyricify Lines.
- SMTC discovery: metadata, duration, playback state, rate, and timeline.
- Multiple players: every session is enumerated, and the playing session wins,
  followed by the one Windows marks as current.
- Players that publish no timeline, such as NetEase and KuGou, are read from
  their own process memory when the build is recognised. Otherwise the playhead
  falls back to a wall-clock estimate. See
  [docs/player-memory.md](docs/player-memory.md). `smtc-probe --solo cloudmusic`
  pauses the other players and plays that one, and `LYRA_SMTC_APP=cloudmusic`
  pins the watcher to it. `--play`, `--pause`, `--toggle`, `--next`, `--prev`,
  and `--seek <ms>` also accept a player name, or `all`.
- A clock that survives sparse, sometimes stale reports, with seek detection and
  a decaying correction that never jumps.
- Karaoke layout for syllable-synced and line-synced files, drawn as one
  boundary with a soft leading edge rather than per-character steps.
- Vertical CJK layout for Chinese and Japanese when asked for with
  `layout.writing_mode: "vertical"`, `lyra-demo --vertical` (or
  `--writing-mode vertical`), `LYRA_FLAG_VERTICAL`, or the OBS *Vertical text*
  switch. Columns read top to bottom and run right to left: the active line is
  rightmost, its translation, romanisation and preview lines follow on its
  left, and ruby sits in a small column to its right. Karaoke wipes, gradients,
  shadows, outlines, glow, emphasis and line transitions follow the column
  instead of the row. It is available only for Japanese, Chinese or a mix of
  the two: every displayed character must be Han, kana, a digit, CJK
  punctuation or whitespace, and at least one must be a Han or kana letter.
  Digits, punctuation or whitespace alone stay horizontal, as does a document
  containing a Latin letter, Hangul, a letter from another language, an emoji
  or another symbol, translations and readings included. A translation or
  romanisation hidden by the style (a size of zero) is not displayed and does
  not count; ruby readings always count. Brackets, dashes, ellipses and the
  long vowel mark turn with the column, commas and full stops move to the
  upper-right of their cell, and digits stay upright in full em cells.
- Duet lines align to the singer's side in both writing modes. In vertical
  columns a duet-left block hugs the left margin and its translations and
  previews continue inward to the right; a duet-right block hugs the right
  margin and continues to the left. Backing vocals stay centred and dim, and
  give way to the line they are sung into.
- Bilingual documents collapse into a line plus its translation: a same-timestamp
  pair in LRC or Lyricify Lines, a text-only line after a timed one in Lyricify
  Syllable, and an `x-translation` span in TTML. Of several lines under one, the
  last in Latin letters is the romanisation.
- The `[offset:]` tag of every format that has one, with a positive value moving
  lyrics earlier.
- Japanese furigana: `東京《とうきょう》`, `東京(とうきょう)`, and
  `{東京|とうきょう}` become readings drawn above the active line. The first two
  only count when the contents are kana and a kanji precedes them, so `(yeah)`
  and a title such as 电影《不能说的秘密》 stay unchanged.
- Rasterisation with real system fonts and per-character advances from the same
  font that draws, plus a halo so text survives a bright desktop.
- A layered window with per-pixel alpha, click-through, always on top, and
  placement on any monitor by index.
- Lyric lookup: local files, two LRU caches, and five sources queried in
  parallel, with duration-aware matching. A filename is scored as
  "Artist - Title" and as "Title - Artist". NetEase supplies a translation when
  its record has one, and the translation stays when another source has better
  timing. Its search results carry a length, so the same duration rule applies.
- Word-level timing from QQ (QRC), KuGou (KRC), and NetEase (YRC), so the wipe
  advances per character rather than per line when the source provides it.
  Apple's TTML is parsed but only reachable with a subscriber token.
- Matching rejects a candidate whose duration is more than ten seconds off,
  compares multi-artist strings one artist at a time, and retries a bracketed
  title without its suffix.
- Album art from the media session or a file, composed into a blurred backdrop
  once per track and drifting slowly behind the text.
- Sung colour from the cover: the most vivid hue becomes the karaoke colour,
  lifted until it reads on a dark backdrop.
- An optional glow around the sung portion of the active line: two rings of
  copies in the sung colour, drawn under the shadow. It is off by default
  because it roughly doubles the frame time, and a real blur pass would be
  cheaper.
- A notice when there is nothing to show: waiting, looking up, or no match.

## Performance

`lyra-demo --bench N` renders N frames and reports the cost. Release build,
400 frames, on an i9-12900KS:

| canvas | solid panel | artwork backdrop |
| --- | --- | --- |
| 1280x300 | 0.21 ms | 0.26 ms |
| 1920x1080 | 1.79 ms | 2.77 ms |
| 3840x2160 | 5.54 ms | 7.65 ms |

The first frame is slower while the glyph cache fills; the numbers above are
steady state. `fill_rect` computes its colour once and writes whole rows, and the
renderer writes a rectangle premultiplied rather than blended while the canvas is
still empty. Those two paths keep a solid 4K panel under six milliseconds.

## Limitations

- Rendering uses CPU rasterisation into a DIB, with no GPU backend yet. It is
  fine at 1280x300, but not at 4K with a blurred background.
- Vertical layout is opt-in and only applies to Japanese, Chinese or mixed
  Japanese and Chinese lyrics whose displayed text uses Han, kana, CJK punctuation,
  digits and whitespace, with at least one Han or kana letter. Digits,
  punctuation and whitespace alone stay horizontal, as do documents containing
  Latin letters, Hangul, another language, emoji or other symbols. Digits
  stand one per cell rather than being grouped sideways (tate-chu-yoko), and
  there are no sideways Latin runs inside a column.
- Apple Music requires `LYRA_APPLE_MEDIA_TOKEN`; its lyrics are not available
  anonymously.
- The renderer does not wrap a long line. It draws the line smaller to fit
  between the margins.
- Text is drawn character by character without shaping or reordering, so Arabic,
  Hebrew, and Indic scripts render incorrectly.
- The C ABI cannot forget a cache entry or refuse a document; `lyra-cache` can.

## Design notes

**Clock.** SMTC reports a position together with the instant it was valid, then
may stay quiet for seconds. The clock anchors on that pair, extrapolates with the
playback rate, and applies corrections as a decaying offset, so the displayed
position stays continuous at the sample instant. `observe_age` projects forward
instead of backdating, because a report's age can exceed the clock's own uptime.

**Re-anchoring.** Every report re-anchors at the projected position and moves
the difference from the displayed position into a decaying correction. A rate
change then applies from that instant instead of rescaling time already elapsed.
A simulated soak of forty-five minutes with jittered reports, a seek, a pause,
and two rate changes exercises this path.

**Scene commands.** `lyra-scene` never touches a device, so the same
backend-neutral command list feeds the CPU rasteriser and the text digests used
by tests. The OBS plugin renders the same scene.

**CPU rasterisation.** A layered window and `ab_glyph` give the overlay
per-pixel alpha, and every frame can be compared as a PNG. A GPU backend is a
performance change behind the same `Scene`.

**WinHTTP.** The resolver talks to WinHTTP directly instead of using an HTTP
crate. TLS, proxy detection, and timeouts come from Windows.

## The C ABI

`cargo build -p lyra-abi` produces `target/<profile>/lyra_overlay.dll` and its
import library. The header is [lyra_overlay.h](crates/lyra-abi/include/lyra_overlay.h).

```c
LyraOptions options = { .struct_size = sizeof(LyraOptions), .width = 1280, .height = 300,
                       .top_fraction = 0.55f,
                       .flags = LYRA_FLAG_FOLLOW | LYRA_FLAG_RESOLVE | LYRA_FLAG_WINDOW };
LyraEngine *engine = lyra_create(&options);
lyra_set_event_callback(engine, state, on_event);
lyra_start(engine);
/* ... */
lyra_destroy(engine);   /* stops the runtime thread first */
```

Fifteen exports, unmangled:

```text
lyra_abi_version  lyra_create  lyra_destroy  lyra_start  lyra_stop
lyra_is_running   lyra_set_event_callback  lyra_set_lyrics_text
lyra_set_offset_ms  lyra_set_style  lyra_reload_style  lyra_style_json
lyra_set_sprite   lyra_render_frame  lyra_last_error
```

Contract details:

- Every entry point is wrapped in `catch_unwind`; a panic becomes
  `LYRA_E_INTERNAL` instead of unwinding into the host.
- `struct_size` is checked on create. The fields after `library_dir` are
  optional: a caller built against the shorter header passes that size and gets
  the defaults, while the full struct carries the font family, size, and colours.
- A family name is resolved through the Windows font registry, so `font_family`
  takes `Segoe UI` rather than a path. `font_path` wins when both are set. One
  registry value can name several families, such as
  `Microsoft YaHei & Microsoft YaHei UI`, and either name reaches the same file.
  For a name the registry does not use, such as `微软雅黑`, the resolver asks
  Windows, which also knows each family by its localized names.
- `font_style` is a bit set: 1 bold, 2 italic. A family without the requested
  cut falls back to the closest one it ships, and one without a bold face is
  drawn with thicker strokes. Lookup reads the per-user font key first, then the
  machine key.
- `art_path` points at a PNG or JPEG for the backdrop and replaces the media
  session's thumbnail.
- `lyra_set_style` takes a package folder or its `style.json`. The package brings
  its own font, sizes, and colours; values set in the options take precedence.
- `monitor` selects the display for the overlay window. `0` is the primary, and
  an index past the end falls back to it.
- `LYRA_FLAG_KEEP_TRANSLATION_LINES` (8) keeps bilingual pairs on the timeline
  instead of merging them, for files where the same timestamp marks two singers
  rather than two languages.
- `LYRA_FLAG_VERTICAL` (32) asks for vertical CJK columns. It wins over a style
  package's `layout.writing_mode`, and documents that are not eligible stay
  horizontal.
- Errors are negative codes, with a thread-local message available from
  `lyra_last_error`.
- Events are JSON on the runtime thread: `READY`, `TRACK`, `LYRICS`, `LINE`,
  `CLOSED`, `ERROR`, `STOPPED`. Style package warnings are `ERROR` events on the
  thread that loads the package. A host that draws its own UI can set no window
  flag and consume `LINE` events, or set `LYRA_FLAG_OFFSCREEN` and copy frames
  with `lyra_render_frame`.
- An engine that stopped by itself reports `STOPPED` and can be started again.
  Style, lyrics, and offset survive a stop.
- `lyra_destroy` joins the runtime thread, so a host never tears down while a
  frame is in flight. The DLL can be unloaded afterwards; while a lookup still
  waits for a server, it keeps itself in the process.

`lyra-host` resolves every symbol with `GetProcAddress`, and
`crates/lyra-abi/tests/abi_load.rs` does the same inside `cargo test`. Neither
links against the workspace crates, which exercises layout, calling convention,
and lifecycle across the DLL boundary.

## The OBS plugin

`lyra-obs` builds `lyra_obs.dll`, a native OBS Studio source that renders the
same `Scene` as the overlay. It targets the OBS 30.0.0 libobs ABI and loads
unchanged on later versions: the source struct is registered with its size, so a
newer host reads only the fields it knows. On OBS 33.0.3,
`obs_init_module(lyra_obs.dll)` succeeds and logs both versions.

OBS names the two sources in its interface language. English shows **Lyra
Overlay** and **Lyra Spectrum**; Simplified Chinese shows **Lyra 歌词叠加** and
**Lyra 频谱**. The language follows Windows, and `LYRA_OBS_LANG` overrides it.
The internal source IDs stay the same, so saved scenes keep their sources in
either language.

### Installing the plugin

For a normal installation, run `Lyra-OBS-Setup-<version>.exe` from the release
and follow the wizard. It finds an installed 64-bit OBS Studio automatically.
For a portable copy, or an installation in another folder, browse to the folder
that contains `bin\64bit\obs64.exe`. The installer reads the OBS version from
that executable and installs the layout it loads:

| OBS Studio | How to select it | Plugin files |
| --- | --- | --- |
| 33 or later, installed | automatic default | `%ProgramData%\obs-studio\plugins\lyra_obs\` |
| 33 or later, portable | browse to the OBS folder | `<obs>\plugins\lyra_obs\` |
| 30 to 32, installed | automatic detection or browse | `%ProgramFiles%\obs-studio\obs-plugins\64bit\lyra_obs.dll` and `%ProgramFiles%\obs-studio\data\obs-plugins\lyra_obs\` |
| 30 to 32, portable | browse to the OBS folder | `<obs>\obs-plugins\64bit\lyra_obs.dll` and `<obs>\data\obs-plugins\lyra_obs\` |

The installer requires administrator rights. Close OBS before installing,
upgrading, or uninstalling. To upgrade, run a newer installer over the older
one. To remove the plugin, uninstall **Lyra OBS Plugin** in Windows Settings under
Installed apps, or run `unins000.exe` in the plugin folder. The uninstaller
removes the files it installed. Custom style packages under `styles` and the
lyric cache at `%LOCALAPPDATA%\lyra\obs\lyrics` remain in place.

The wizard is available in English and Simplified Chinese and follows the
Windows display language. `/LANG=english` or `/LANG=chinesesimplified` selects
one explicitly. `/OBSROOT=<folder>` preselects an OBS folder for unattended
installations, for example:

```powershell
Lyra-OBS-Setup-1.5.0.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /OBSROOT="D:\OBS\obs-studio"
```

The installer is not Authenticode-signed, so Windows SmartScreen may ask for
confirmation. The release includes `SHA256SUMS.txt`, which lists the SHA-256 of
every asset.

### Building the plugin

```powershell
./scripts/make-obs-lib.ps1      # import library from the installed obs.dll
cargo build -p lyra-obs --release
# OBS 33 and later: copy lyra_obs.dll into
#   <obs>/plugins/lyra_obs/            (portable) or
#   C:\ProgramData\obs-studio\plugins\lyra_obs\
# OBS 32 and earlier: copy it into <obs>/obs-plugins/64bit/
# then add a "Lyra Overlay" source to a scene
```

Without the import library, `cargo` leaves the plugin out. With it, the tests run
against the real libobs, so `obs.dll` must be found: put OBS's `bin/64bit` folder
on `PATH` before `cargo test`.

### Implementation notes

- **Import library.** OBS ships `obs.dll` but not `obs.lib`. The script generates
  one from the export table with `dumpbin` and `lib`, which also ties the plugin
  to the runtime that will load it. No C compiler is involved.
- **Module entry point.** `OBS_DECLARE_MODULE()` defines
  `obs_module_set_pointer`, and libobs refuses any module that does not export
  it. The failure is logged only at debug level, so it resembles a DLL that was
  never scanned.
- **Truncated `obs_source_info`.** The struct is declared through `video_render`
  and registered with `obs_register_source_s(&info, 128)`. libobs copies exactly
  that many bytes, so the plugin only has to match the common prefix of the
  running libobs, which is the compatibility mechanism OBS provides.
- **Active effect.** With `OBS_SOURCE_CUSTOM_DRAW`, no effect is bound and every
  frame logs "no active effect!". The source declares plain `OBS_SOURCE_VIDEO`
  and calls `obs_source_draw`, which binds the default effect, its `image`
  parameter, and the vertex shader. Calling `gs_draw_sprite` alone leaves no
  shader bound.
- **Drop-down values.** `OBS_COMBO_TYPE_LIST` is 2 and the string format is 3.
  Zero is invalid in both, and libobs silently drops entries when it receives
  zero, leaving the list empty.

### Properties

The source exposes width and height (600 by 300 pixels for a new source), a lyric
offset in milliseconds, the font, the sung colour and whether the artwork
provides it instead, the unsung and idle colours (OBS colour values are
`0xBBGGRR`), an outline with its width and colour, whether the artwork shows as
the background, a transparent background or a background colour, and a style
package. It also has a *Vertical text (Chinese and Japanese)* switch for
vertical CJK columns. The offset goes straight to the clock, so it shifts the
timeline rather than the text.

The font is chosen with OBS's own font dialog rather than a text field. Its face,
style, and size count; its effects, strikeout, and underline do not. An empty
face keeps the system font that covers CJK, and a size of zero derives one from
the source height. The plugin finds the face under the name the dialog shows,
which on a Chinese desktop is `微软雅黑` rather than `Microsoft YaHei`. A bold
style takes the family's bold face; a family without one, such as SimHei or
KaiTi, is drawn with thicker strokes, as Windows draws it. Picking a font also
sets its size in pixels.

Choose a **Style package** from the folders under the plugin's `data/styles`.
The dialog shows the style's defaults. A manual edit overrides that setting
for this source, even after switching styles. The sung colour picker shows
the first gradient stop. Picking a colour replaces the gradient. Outline width
and colour are available when **Outline the text** is on.

**Transparent background** works with every package. It hides the panel,
its border and album artwork while keeping decorations, particles, motion and
audio effects. Styles can adjust the outline and secondary text colours for
contrast over video. Your manual overrides take priority over those package
values.
Turn it off to restore the style panel or choose a background
colour. **Show the artwork as background** uses the cover when available,
with the panel or colour as a fallback. A source without a style starts
transparent, as do styles with no fill or a fully transparent fill.

**Reset font, colours, outline and background** restores the current style's
appearance and keeps the selected package, dimensions, timing and writing
direction. OBS's **Defaults** resets the entire source. The **Vertical text**
switch overrides the package's `layout.writing_mode`. Lyra centres the text
block in the source: down the height in horizontal writing, across the width
in vertical writing.

The OBS cache lives at `%LOCALAPPDATA%\lyra\obs\lyrics`, separate from the
standalone overlay's cache because they are separate programs. The path needs no
configuration and is written to the OBS log at load. `lyra-cache --obs` reaches
it.

Labels and on-frame notices are translated. The language follows Windows,
`LYRA_OBS_LANG` overrides it, and an unsupported tag falls back to English. The
catalogue ships as `data/locale/<tag>.ini` beside the module:

```ini
Width="宽度"
NoticeMissing="没有找到带时间轴的歌词"
```

The plugin reads those files itself instead of calling libobs's
`obs_module_get_locale_text`, which is known to crash OBS 33.0.3.

The source properties include the same repair actions as `lyra-cache`: *Forget
the current lyric* refuses the document being shown and resolves the track
again, and *Trust this track again* clears those refusals.

The same DLL registers a second source, `Lyra Spectrum`. It reads the final audio
mix through `obs_add_raw_audio_callback`, runs the 64-band analyser in
`lyra-spectrum`, and draws the bands in the colours from low to high. Other band
counts show the same range: fewer bars take the loudest band of each group, and
more are filled in between neighbours. Nine styles are available: bars,
mirrored, segmented (LED blocks), caps (a peak mark on each bar), line (a curve
with the area beneath it shaded), dots, radial (spokes around a circle),
waterfall (time running down the frame), and ridgeline (a ridge per past frame).
Its properties are width, height, style, band count, sensitivity, the two
colours, and a background toggle. `LYRA_SPECTRUM_DEBUG=1` writes the peak and its
band to the OBS log twice a second.

The frame is uploaded as one `GS_DYNAMIC` BGRA texture. libobs blends straight
alpha, so the renderer removes premultiplication from the canvas on upload.

## Releasing

`scripts/release.ps1` builds the workspace and writes three archives and the OBS
installer to `dist/`:

- `lyra-<version>.zip`: `lyra_overlay.dll`, `lyra_overlay.lib`,
  `include/lyra_overlay.h`, and the documents.
- `lyra-obs-<version>-obs33.zip`: for OBS 33 and later. `lyra_obs.dll` sits in
  `plugins/lyra_obs/` with the labels under `data/locale/` and the style
  packages under `data/styles/`, beside the module. The folder must be named
  after the module: OBS looks for `plugins/<name>/<name>.dll`.
- `lyra-obs-<version>-obs32.zip`: for OBS 32 and earlier. `lyra_obs.dll` sits in
  `obs-plugins/64bit/` with the labels under
  `data/obs-plugins/lyra_obs/locale/` and the style packages under
  `data/obs-plugins/lyra_obs/styles/`.
- `Lyra-OBS-Setup-<version>.exe`: the optional wizard for x64 OBS Studio 30 or
  later. It carries both layouts, chooses between them from the selected OBS
  version, and can install to an installed or portable copy. It includes English
  and Simplified Chinese.

Each OBS archive carries the plugin once, in the layout its OBS versions read,
and the same documents as the overlay. For OBS 33 or later, the archive goes at
the OBS folder for a portable install, or at `%ProgramData%\obs-studio` for an
installed one. For OBS 30 to 32, the archive goes at the OBS folder in both
cases; an installed OBS 30 to 32 lives at `%ProgramFiles%\obs-studio`.

`scripts/build-installer.ps1` compiles the installer from the staged OBS trees
with [Inno Setup 7](https://www.innosetup.com/). `-Iscc <path>` selects a compiler
outside the default install locations; `-Dist` reads staging from another folder.
Inno Setup writes an unsigned executable, and maintainers can sign it afterward
with their code-signing tool.

The documents are the README in English and Chinese, the changelog, both licence
files, [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md), and a `licenses` folder
with the licences of the crates linked into the DLL. The script stops when a
crate has none. `-Output target/trial` writes somewhere other than `dist/`.

### GitHub Actions release

Pushing a version tag such as `v1.5.0` starts `.github/workflows/release.yml` on
a `windows-latest` runner and publishes a GitHub Release. To rebuild an existing
tag, open Actions, select **Release**, choose **Run workflow**, and enter that
tag. The workflow fails when the tag differs from `v<version>` in `Cargo.toml`.

The workflow installs Rust stable and Inno Setup 7.1.0, downloads the official
OBS Studio 33.0.3 Windows x64 archive, and checks both pinned SHA-256 hashes. It
generates `obs.lib`, runs `cargo test --release --workspace`, then calls
`scripts/release.ps1`. `scripts/collect-release.ps1` gathers the raw
`lyra_overlay.dll` and `lyra_obs.dll`, the three zips, the installer, and a
`SHA256SUMS.txt` that covers them. Use the zips or the installer for normal OBS
installation: the raw `lyra_obs.dll` carries no locale files or styles.

The same files form the workflow artifact `lyra-<version>-windows-x64`. On a tag
build or a manual run, the last step uses the built-in `GITHUB_TOKEN` to create
the release, or upload updated assets with `--clobber` when the release already
exists. The workflow needs no personal access token. The installer carries no
code signature.

## Roadmap

1. A D3D11 backend for heavier visuals at 4K.
2. Per-line translation styling and a duet split inside the OBS source.
3. Artwork animation: a slow zoom beside the drift.

Vertical (縦書き) rendering covers Chinese and Japanese lyrics. It does not
support sideways Latin runs inside a column, Hangul columns, or digits grouped
as tate-chu-yoko.

## Documents

| Document | Contents |
| --- | --- |
| [docs/lyric-resolution.md](docs/lyric-resolution.md) | How five existing tools find the right lyric, and how `lyra-resolve` differs |
| [docs/player-memory.md](docs/player-memory.md) | Reading a playhead from KuGou and NetEase, and how permanent an address can be |
| [docs/lyric-caching.md](docs/lyric-caching.md) | The two LRU caches, parallel lookup, and repairing a wrong match |
| [docs/style-authoring.md](docs/style-authoring.md) | Writing a style package: every field, decorations, particles, and the `lyra-style` validator |
| [CHANGELOG.md](CHANGELOG.md) | What each release contains |
| [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) | The licences of the ported code |

## Credits

Lyra uses algorithms and data from the projects below, and several parts exist
only because of them. Each keeps its upstream licence.

### Algorithms and data

| Project | Licence | What came from it |
| --- | --- | --- |
| [WXRIW/QQMusicDecoder](https://github.com/WXRIW/QQMusicDecoder) | MIT | QQ's DES variant (`qdec/des.rs`), ported and checked against its output |
| [Lyricify-Lyrics-Helper](https://github.com/WXRIW/Lyricify-Lyrics-Helper) | Apache-2.0 | The KRC decode (XOR and zlib), the QRC and YRC grammars, and the shape of the QRC payload |
| [af-desktop/AF-Media-Bar](https://github.com/af-desktop/AF-Media-Bar) | MIT | How KuGou and NetEase report a playhead: offsets, signatures, the DirectShow state check, and the fail-closed rules (`lyra-players`) |
| [Binaryify/NeteaseCloudMusicApi](https://github.com/Binaryify/NeteaseCloudMusicApi) | MIT | The eapi signing scheme (AES-128-ECB and the MD5 digest) used for YRC |
| [B-Con/crypto-algorithms](https://github.com/B-Con/crypto-algorithms) | public domain | `des.c`, the ancestor of the QQ variant |

### Projects studied

[163MusicLyrics](https://github.com/jitwxs/163MusicLyrics),
[VutronMusic](https://github.com/stark81/VutronMusic),
[xmcp/QRCD](https://github.com/xmcp/QRCD),
[MC-dusk/QRCD_M](https://github.com/MC-dusk/QRCD_M),
[tomakino/qrckit](https://github.com/tomakino/qrckit),
[NeteaseCloudMusicApiEnhanced](https://github.com/NeteaseCloudMusicApiEnhanced/api-enhanced),
and [UnblockNeteaseMusic](https://github.com/UnblockNeteaseMusic/server)
were studied to see how they reach word-level lyrics and where the gate is. No
code was taken.

### Standards

[JLReq](https://www.w3.org/TR/jlreq/) and [Clreq](https://www.w3.org/TR/clreq/)
are reference standards for CJK vertical typesetting.

## License

MIT OR Apache-2.0.

Dependencies: `ab_glyph` is Apache-2.0 only. `image`, `serde`, `serde_json`,
`flate2`, `aes`, `md-5`, and `windows` are MIT OR Apache-2.0. Ported parts keep
the notices in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md). No GPL code is
vendored.
