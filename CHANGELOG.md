# Changelog

## 1.3.0

The OBS plugin gains an installer and translated source names. The release
archives now match the layout of each supported OBS version, and GitHub Actions
publishes every release.

- The README in simplified Chinese, as `README.zh-CN.md`. Every archive and the OBS installer carry it.
- OBS: an outline around the text, as OBS's own text source has one: *Outline the
  text*, its width and its colour. Over a style package a width or colour you
  changed restyles the package's stroke, and the switch adds one or removes it.
- Bold from OBS's font dialog takes effect. The plugin finds a family under the
  name the dialog shows, which on a Chinese desktop is `微软雅黑` rather than
  `Microsoft YaHei`. A family without a bold face, such as SimHei or KaiTi, is
  drawn with thicker strokes, in the overlay and the demo as well.
- OBS: the *Artwork file* field is gone. The artwork is the cover the player
  publishes; a file path in older settings has no effect. *Take the sung colour
  from the artwork* sits under *Sung colour*.
- OBS: a new *Lyra Overlay* source is 600 pixels wide instead of 1280; the height
  stays 300. OBS saves only the values that were changed, so a source left at the
  default width is 600 wide too once this version is installed.
- A line wider than the room between the margins is drawn smaller until it fits,
  instead of running past the edges of the frame. It keeps the height of its full
  size, so the lines around it stay where they were. Translations and the lines
  ahead fit the same way.
- Styles: `layout.frame_px` names the frame a package's pictures were sized for. In
  a smaller frame they shrink with it, offsets included; a larger one keeps them at
  their size. Rose Garden names 1200 by 300, so in a new 600 by 300 source its
  garland and corsage are half as large and stay in the corners.
- The OBS release is split into two archives: `lyra-obs-<version>-obs33.zip` for
  OBS 33 and later (`plugins/lyra_obs/`), and `lyra-obs-<version>-obs32.zip` for
  OBS 32 and earlier (`obs-plugins/64bit/` with its data under
  `data/obs-plugins/lyra_obs/`). Each holds only its own layout, labels, styles
  and documents; the old combined `lyra-obs-<version>.zip` is gone.
- The finished plans and research notes are gone from `docs/`, along with the
  images only they used. The style authoring guide and the technical notes for
  resolution, caching and player memory remain.
- An optional OBS installer, `Lyra-OBS-Setup-<version>.exe`, detects an installed
  OBS or accepts a portable folder, reads the version from `obs64.exe` and
  installs the matching layout. It registers an uninstaller for Windows Settings,
  refuses to run while OBS is open, removes an older legacy DLL when migrating
  OBS 33 to the new layout, and leaves user-added styles and the lyric cache in
  place. Installed OBS 33 uses `%ProgramData%\obs-studio\plugins\lyra_obs\`;
  installed OBS 30 to 32 keeps the DLL and data under
  `%ProgramFiles%\obs-studio\`. The wizard is localized in English and Simplified
  Chinese and follows the Windows display language; `/LANG` overrides it and
  `/OBSROOT=` preselects a folder for unattended installs.
- OBS shows the two sources in the plugin's interface language: `Lyra Overlay`
  and `Lyra Spectrum` in English, `Lyra 歌词叠加` and `Lyra 频谱` in Simplified
  Chinese. The language follows Windows and `LYRA_OBS_LANG` overrides it. The
  internal source IDs do not change, so existing scenes keep their sources.
- GitHub Actions releases: a `v*` version tag or a manual Release run builds and
  tests on `windows-latest` against the official OBS Studio 33.0.3 runtime and
  Inno Setup 7.1.0. It publishes both raw DLLs, the three archives, the OBS
  installer and a checksum manifest as workflow artifacts and GitHub Release
  assets. The tag must match the version in `Cargo.toml`.
- 657 tests pass; 9 tests that contact live services stay ignored.

## 1.2.0

Fixes for what a review of 1.1.0 found.

- The right song wins. Answers rank by whether title and artist agree and by quality
  second, so a cover cannot beat the song itself, and KuGou gets the threshold the
  others have.
- *Forget* sticks: it refuses the service a lyric came from even when the lyric was
  read back from disk, it keeps earlier refusals, and only the winner of a lookup is
  cached. A wrong lyric cached by an earlier version still has to be forgotten once.
- A lookup that finishes after the song changed is dropped, in the DLL, the demo and
  the OBS source, instead of showing under the next song.
- A song that was already playing starts at the right place, even when its player
  reports its position only when something happens.
- The clock stays on the player's position. A report that arrives while a correction is
  running is counted once, so a 300 ms error settles in about four seconds and does not
  cross the player. A new playback speed during a correction moves the lyrics with the
  audio.
- QRC: one line starting with a bracketed word keeps the document QRC, and brackets
  that are not timing stay in the words. A title in 《》 stays text.
- TTML: the spaces between the words stay, and `&#8217;` and other numeric entities are
  decoded. A translation or romanisation inside a line goes to its own row instead of
  into the lyric, and backing vocals inside a line are a line of their own. A document
  without any timing is an error, as documented.
- LRC: a closing word tag ends the line, which otherwise runs on until the next one.
  Several lines at one time become one line with its translation and romanisation, in
  the Lyricify formats too, so the lyric keeps its place. A blank line in a NetEase
  translation leaves the line it belongs to in place.
- Both change how many lines such a document has, so the line numbers in a style's
  `overrides` and in the `LINE` event shift there.
- YRC keeps words such as `(yeah)`, KRC and enhanced LRC keep `<3`. QRC keeps lines with
  a colon, and a quote in the words does not cut the document off. A lyric from QQ that
  an earlier version cached cut off has to be forgotten once.
- `[offset:]` counts in KRC, QRC and the Lyricify formats as well as LRC.
  `lyra-cli` honours it, and its `--offset` works for every format.
- Lyricify Lines without its header line is recognised instead of showing blank lines.
- The parser clamps absurd numbers in a lyric, so a debug build runs through, and a
  line full of brackets reads in milliseconds. A KRC or QRC that unpacks to more than
  8 MB is refused.
- A translation survives a source with better timing. Only NetEase translates, so the
  translation was lost whenever QQ, KuGou, LRCLIB or NetEase's own word-level lyric won.
  It now goes under the lines with the same words, and is stored beside the lyric. Songs
  that an earlier version cached stay as they are.
- An error on one route of a service leaves the next one: the plain lyric of NetEase and
  QQ when the word-level request fails, and LRCLIB's search when its exact lookup does.
- A local file that names another artist is refused, so "Adele - Hello.lrc" does not
  serve Lionel Richie's "Hello". A track number, the album, another spelling or
  another script is not another artist. Answers from the network follow the same rules,
  so "Beyonce" is "Beyoncé" and 張國榮 is 张国荣, but a family name in common is not enough.
- KuGou finds more songs, in a trial thirteen of thirteen instead of eight. Its search
  wants "artist - title" in its own spelling, with `、` between two artists, and Lyra
  asked for "title artist" and then for the title alone. Of equal lyrics it takes the
  first, which KuGou recommends, rather than the last.
- Only "feat.", "ft." and "featuring" mark a featured artist, so "The Fray" stays one
  name and The Weeknd's "Heartless" does not pass for theirs.
- The local library reads `.krc`, `.qrc` and `.yrc` too, with the encrypted files of the
  KuGou player, and text in GBK and UTF-16. Of several files for one song, the one with
  word timing is used.
- Programs that share a cache folder keep each other's songs and refusals. Each wrote
  back the list it had read when it started. Lyra 1.1.0 still does.
- When QQ says that it does not have a song, the lookup ends without a second request.
  It still waits when QQ says that it was asked too often.
- Outlines grow past the glyph's own box instead of being cut off at it.
- Style packages: an image that points outside the package folder is dropped, with a
  warning.
- OBS lyric source: transparent unless told otherwise and centred, as documented.
  Properties nobody touched leave the style package alone, the artwork sits above the
  background colour, and a cover leaves with its track.
- OBS spectrum source: settings survive a restart, a second source moves too, band
  counts other than 64 show the whole range, an untouched source has its 64 bars and
  its colours, and Waterfall and Ridgeline keep 48 frames instead of two. Ridgeline
  draws the newest frame in front.
- OBS: the lists for the style package and for the spectrum style were empty. They were
  built with numbers that libobs does not know. A package is stored by the name of its
  folder, so adding a folder keeps the style of a saved scene.
- OBS: a style, a font or a picture that cannot be used is in the OBS log, which is the
  only place anybody can look. What you listen to is there only when OBS was started
  with `--verbose`. A lookup that panics leaves the next one running, also in the DLL.
- OBS spectrum: a steady tone stands still instead of flickering, bars fall equally fast
  at every frame rate, and no audio is lost while a frame is analysed. The background is
  painted once, *Dots* sit at their level, and the blocks of *Segmented* keep their
  places, with dark lines of one width between them.
- DLL: sprites set before the start, or together with a style, survive. An
  engine that ended by itself can be started again, and a panic in it is an `ERROR`
  event. Every export catches a panic, as documented, and the DLL can be unloaded while
  a lookup still waits for a server.
- DLL: the font of a package counts, its warnings are `ERROR` events, and
  `lyra_set_style` takes the folder too. What the options name wins over the package: a
  sung colour goes before its gradient as well, and `art_path` before the thumbnail of
  the player. Words that a host sets in answer to `TRACK` stay. `lyra_overlay.h` has
  `LYRA_FLAG_KEEP_TRANSLATION_LINES`.
- A length or an album that the player publishes late keeps the words on screen while
  the song is looked up again. A player that closes does, in the DLL too,
  and in OBS also when it closes right after a song began.
- The position of the next song comes together with its title, and one of 0 counts. Late
  details of a song keep an estimated position running. A player that hangs holds
  nobody up.
- `smtc-probe --seek` goes to the right place, and in the player you name instead of in
  all of them. Every command needs the name of a player now, or `all`.
- Escape closes the overlay of `lyra-demo` and `lyra-host` in the console they run in
  and leaves every other overlay alone.
- What the font of a style lacks comes from its `fallback_family` or from a font of
  Windows, so Hangul, Thai, `♪` and 😀 draw. Of the faces in a `.ttc` file
  it is the one that was named.
- Translations and romanisations are smaller than the lyric in every style, as `parts`
  says or by default, and go with the size of the text in the DLL, the OBS source and the
  demo. Size 0 hides them. A line with a size of its own makes room for its translation.
- Backing vocals are drawn dim, as documented, and one that starts later keeps the line
  it is sung into in place.
- The travelling emphasis rests on the last word in a gap instead of lighting up the
  whole line, a gradient fades with its line, and smaller text has a thinner outline.
  The interlude dots also show in the gaps that a blank LRC line marks, and pictures
  pinned to the frame or the panel stay while nothing is sung.
- The glow is around what has been sung, so the dim words still to come stay clean and
  the small characters beside a travelling emphasis keep a narrow glow.
- Pictures are sharper: copied pixel by pixel at their own size, averaged when drawn
  smaller, and without dark edges. One without `size_px` hangs at every anchor, the top
  left included. The PNG files of the demo have the right colours where they are
  translucent, and the cache of glyphs has a limit.
- `lyra-demo --window` shows the pictures of a package, drops the cover of the song
  before, and keeps the picture from `--art`. `--watch` starts from the demo's own look
  every time.
- Style packages: a misspelt key inside an object and a value of the wrong kind are
  warnings as well.
- `styles/rose-garden` has new pictures: a garland of roses, a corsage with a butterfly,
  and petals. They were painted by Codex after reference pictures. The words sit higher,
  between the two, and the petals are larger, fewer and slower. The translation in
  `styles/pink-outline` is pink, not white with a white outline.
- The digest of a scene covers the wipe and the gradient. A change of the sung colour
  fails a golden test.
- The programs have the names the documents use: `lyra-cli` for `lyr` and `lyra-cache`
  for `cache_tool`. `lyra-players` builds a library without a DLL.
- The release archives carry the notices of the ported code and the licences of the
  crates in their DLL. `release.ps1 -Output` writes somewhere else than `dist/`.
- The README, the documents and their pictures show what the code does.
- A fresh clone builds without OBS installed, and generating `obs.lib` afterwards is
  noticed.
- 641 tests.

## 1.1.0

- Golden digests per style field: one pinned scene digest each for the panel,
  stroke, gradient, emphasis, transition, interlude and per-line override, so a
  change to what any field draws fails a test named after it. The gradient is now
  part of the glyph digest, without which a ramp change was invisible.
- Drawing a rounded panel got 8× cheaper: the interior of each scanline is a bulk
  integer fill instead of a per-pixel blend, and a border is drawn as a ring rather
  than an outer fill followed by an inner one. A 4K frame with a full-frame panel,
  two sprites and 28 particles went from 158 ms to 18.8 ms; 1080p with the same
  style is 5.4 ms.
- Measured the S4 budget: 4K with the effects and no panel is 3.5 ms, and 200
  particles cost 0.3 ms more, so the particles were never the expense.
  A full-frame translucent panel is.
- 383 tests.

## 1.0.0

The project is Lyra. Every name follows: the folder, the crate prefixes
(`lyra-model` … `lyra-players`), the binaries (`lyra-demo`, `lyra-cli`,
`lyra-host`, `lyra-style`), the DLLs (`lyra_overlay.dll`, `lyra_obs.dll`), the ABI
(`lyra_create`, `LYRA_EVENT_LINE`, `LyraOptions`), the OBS module and its plugin
folder, the release archives, and the cache directory (`%LOCALAPPDATA%\lyra`).

Two consequences worth knowing before upgrading:

- **The ABI symbols changed.** A host built against `lyr_*` must be rebuilt; there
  is no compat shim, and `lyra_abi_version()` still reports `1` because the shape
  of the API did not change, only its names.
- **The cache moved.** Lyrics cached under `lyric-overlay` are not read; the first
  play of each song fetches again.

## 0.21.0

- Per-line overrides: `"overrides": [{ "line": 1, "sung": …, "unsung": …,
  "size_px": … }]` styles one line differently from the rest, by its index in the
  document. The last item of the style plan's S2 row.
- 382 tests.

## 0.20.0

- `line_out`: a line fades out over `ms` after it ends. `Cursor::active` keeps the
  finished line on screen by design, so a long instrumental gap showed
  the last line at full strength until the next one replaced it.
- `lyra-demo --watch` re-renders a frame whenever the style package changes, images
  included, so tuning a colour takes one save instead of a retyped command.
- 379 tests.

## 0.19.0

- Romanisation. A line's `romanization` is drawn under the translation, smaller
  and fainter, sized and faded by `parts.romanization`; `parts.translation.opacity`
  now applies too. TTML `x-roman` paragraphs fold into the line above instead of
  becoming a line of their own, which is how a Japanese song with a romanised
  subtitle arrives.
- `fixtures/romanized.ttml` shows the arrangement, and the gallery grew a strip.
- 378 tests.

## 0.18.0

- Line transitions. `Theme::transition` fades a line in over `fade_ms` and slides
  it up `slide_px`, with every layer fading together: fill, stroke, shadow, glow
  and the wipe's sung colour. The timeline does not move, so a transition can only
  dim a line, never delay it.
- A style's `effects.line_in` with `kind: "fade"` or `"fade-slide"` reaches the
  theme; `scale-in`, `blur-in` and `line_out` still warn.
- Fixed: the interlude dots appeared under *every* long line, because the gap test
  asked whether the next line was far away and not whether one was still singing.
  A regression test pins it.
- 376 tests.

## 0.17.0

- `lyra-style`, a validator for style packages: `check <path>` reports missing
  images, unknown anchors, oversized sprites and fields this build parses but does
  not draw, with exit codes `0` / `1` / `2` so it can run in a script;
  `list <directory>` shows what a directory holds. Every shipped package is
  validated by a test.
- `docs/style-authoring.md`: every field with what it does, decorations, particles,
  the validator, and an honest list of what is still missing.
- 375 tests.

## 0.16.0

- Particles. `Theme::emit` throws `count` sprites from random points along a line,
  each a closed form of its age with velocity, gravity, fade and shrink. Nothing is
  simulated, so the burst is deterministic and a dropped frame costs nothing; the
  scene test pins that the same time gives the same digest.
- A style's `effects.emit` reaches the theme, and `Style::image_files()` gives the
  package's image order so the emit sprite shares the sprite table with the
  decorations. Both hosts load that list.
- `styles/rose-garden` sheds petals on each line, meeting the particle floor:
  enough particles, enough opacity, enough speed to read.
- 372 tests.

## 0.15.0

- Interlude dots. `Theme::interlude` draws three pulsing dots in a gap of at least
  1.2 s; they replace the next-line preview, because two "something is coming"
  signals in one place read as clutter. A style's `effects.interlude` reaches the
  theme instead of a warning.
- `fixtures/interlude.syl` has a seven-second gap so the behaviour can be
  previewed, and the gallery grew a strip for it.
- 371 tests.

## 0.14.0

- Travelling emphasis. `Theme::emphasis` scales the character under the playhead
  and shrinks and fades its neighbours; the advances follow the scaled glyphs so
  the line re-centres as the focus moves, and the stroke, glow and shadow passes
  scale with it. A style's `effects.emphasis.kind = "travelling"` reaches the
  theme instead of a warning.
- `styles/focus-emphasis` now reproduces the recording it came from, and ships a
  `fixtures/emphasis.syl` fixture so the effect can be previewed without a
  syllable-synced song.
- The gallery grew a strip showing it.
- 370 tests.

## 0.13.0

- The OBS source has a **Style** combo. Packages are discovered under
  `plugins/lyra_obs/data/styles/<name>/style.json` (and the legacy
  `data/obs-plugins/lyra_obs/styles`), listed by folder name with `None` first,
  and a saved index that is gone falls back to `None` rather than to
  whichever package moved into its place.
- Selecting a package applies it under the property values (colours, font size
  and the panel switches still win) and loads its decoration images into the
  renderer, with a log line per image that fails.
- The plugin logs how many packages it found and their names at load, so an empty
  list is diagnosable without opening the dialog.
- `release.ps1` ships `styles/` inside the plugin archive, in both layouts.
- 369 tests.

## 0.12.0

- Two-stop gradients on the lyric text. `Gradient { from, to, x0, x1 }` carries
  the line's span rather than a per-glyph one, so the colour runs continuously
  through the words, and `Canvas::blit_gradient` samples it per pixel with the
  karaoke wipe still taking the elapsed side. A style's `palette.sung` stops or
  its `text.gradient` feed it, and the "gradients are not drawn yet" warning is
  gone.
- `pink-outline` now shows the recording's actual treatment: a pink ramp inside a
  white stroke.
- 364 tests.

## 0.11.0

- Decorations: `Theme::decorations` places sprites against the frame, the panel,
  the active line or the text block, by the fraction of that box the sprite hangs
  from. `Cmd::Sprite` carries the backend's slot index, and `Canvas::blit_sprite`
  draws it bilinearly with an opacity, at the image's own size when the style
  asks for one.
- `lyra_set_sprite(engine, index, bytes, len)` uploads an image for a package
  decoration. Bytes are decoded on the runtime thread; loading a style clears the
  table so a reload starts clean.
- `styles/rose-garden` ships a vine and a rose badge anchored to the panel's
  corners, and the preview tool resolves package-relative image paths, so the
  decoration path works end to end from JSON to pixels.
- 362 tests.

## 0.10.0

- Text can be stroked. `Theme::outline` draws a `Cmd::Glyph` with `stroke_px`, and
  the renderer dilates the cached glyph mask instead of drawing a ring of copies:
  measured at 1200×300 with 513 glyph commands, the stroke costs 6 % per frame
  where a ring of sixteen copies cost 76 %. The mask cache is keyed by stroke
  width, so an outlined line pays the dilation once per glyph, not per frame.
- A style package's `text.outline` now reaches the theme instead of producing a
  warning; `pink-outline` in `styles/` shows the result, its white stroke around
  the pink fill matching the recording it was taken from.
- 361 tests.

## 0.9.0

- `LYRA_FLAG_OFFSCREEN` and `lyra_render_frame`: an engine can run with no window
  and hand its frames to a host as premultiplied BGRA. The engine still renders
  on its own tick, so the caller copies the newest frame; a 1920×300 frame costs
  1.16 ms mean to copy in release (2.89 ms at 1920×1080), measured by
  `lyra-host --offscreen`.
- The renderer is created in every mode, whether or not a window exists:
  the window is one consumer of the canvas and the frame export is the other.
- `lyra-host` grew an `--offscreen` mode that pulls frames, reports the copy cost
  and can dump the last frame, so the export is exercised by a foreign caller
  rather than only by unit tests.
- 358 tests.

## 0.8.0

- A `lyra-style` crate owns the style package schema: palettes, text, panel,
  layout, parts and decorations parse into typed values, every field this build
  cannot draw is reported as a warning rather than dropped, and the supported
  subset converts to a scene theme. Every package in `styles/` is parsed by a
  test, so the samples cannot drift from the schema.
- `lyra_set_style`, `lyra_reload_style` and `lyra_style_json` are exported. Loading
  parses on the calling thread and fails with `LYRA_E_INVALID` and a reason;
  unsupported fields arrive as `LYRA_EVENT_ERROR` messages instead of failing the
  load. The runtime thread applies the package on its next frame, and an explicit
  `LyraOptions` colour still wins over the package.
- The preview tool now uses the same parser instead of its own, which deletes the
  second implementation the 0.6.0 gallery needed.
- 357 tests.

## 0.7.0

- `LYRA_EVENT_LINE` carries the whole line: per-word timing in `words`, `ruby`
  (character offsets), `romanization`, and `role` (`lead`, `background`,
  `duet-left`, `duet-right`). A host can draw per-character effects from the
  event alone; background vocals arrive as their own lines with a role.
- TTML `ttm:role="x-roman"` and `x-romanization` now parse into
  `Line::romanization` instead of being dropped.
- The scene can draw a rounded panel: `Cmd::Panel` with radius, fill, border and
  border width, rendered by `Canvas::panel`. The preview tool applies
  `panel.radius_px` and `panel.border` from a style package, so the samples in
  `styles/` now show real rounded corners.
- 346 tests.

## 0.6.0

- The preview tool reads a style package: `lyra-demo --style styles/folia-night`
  applies palette, size, family and weight, glow, shadow, panel fill, layout and
  the translation ratio, and warns once for every field the renderer cannot draw
  yet. That makes the style schema testable without writing its real loader.
- Four sample packages in `styles/`: the default look, an Apple-Music-like page,
  a gradient night theme and the stream samples' travelling emphasis, with a
  rendered gallery in the style plan.
- `lyra-demo` gained `--spectrum-style` earlier in this cycle and now `--style`;
  342 tests.

## 0.5.1

- The karaoke wipe runs the right way. Every glyph right of the boundary took the
  sung colour, so the elapsed part of a line stayed pale and the tail lit up: a
  line ended almost entirely unsung. The elapsed side is now the sung side, and
  the test that pinned the old behaviour was rewritten to pin the new one.

## 0.5.0

- Three more spectrum styles, taken from the families catalogued in the
  [Visualisation Atlas](https://github.com/kieransimkin/FrameRudiments/blob/main/docs/visualisation-atlas.md):
  **Radial** (annular spokes, after the classic circular visualisers),
  **Waterfall** (a scrolling time-frequency display, like an RF analyser) and
  **Ridgeline** (offset stacked traces, the joy-plot look). Nine in total.
- Two styles look back in time, so the painter now has a `History` the caller
  owns and feeds through [`draw`]; the OBS source and the demo each keep one, and
  `draw_bars` still exists for a single frame.

## 0.4.1

- Skipping to another song clears the lyric instead of leaving the previous words
  on screen while the new track is looked up. The OBS source, the C ABI engine and
  the demo all do it, and only for a genuinely different track: players republish
  metadata while the same song plays, and clearing then would blink the words away
  mid-line.
- The artwork backdrop is a switch of its own: **Show the artwork as
  background**. The OBS source now has three looks from two controls -
  transparent, the cover, or the colour - and a track whose player publishes no
  cover falls back to the colour instead of having no background at all.

## 0.3.1

- Both sources draw through `obs_source_draw` instead of calling `gs_draw_sprite`
  themselves. Drawing without a bound effect leaves no vertex shader, and OBS logs
  `device_draw (D3D11): No vertex shader specified` together with
  `effect_setval_inline: invalid param` every frame the source is visible.

## 0.3.0

- Six spectrum styles, chosen from a drop-down instead of a number: **bars**,
  **mirrored**, **segmented** (LED blocks), **caps** (a peak mark on each bar),
  **line** (a curve with the area beneath it shaded) and **dots**. The stored
  value is still an integer, so an existing scene keeps its look.

## 0.2.2

- The spectrum source now reads its **low** and **high** colour properties.
  `update` applied width, height, style, sensitivity and band count but never the
  two colours, so picking one changed nothing and the bars kept their default
  blue-to-pink ramp.

## 0.2.1

- The OBS source's **Transparent background** switch now hides the artwork
  backdrop as well as the panel. It only switched off the panel, so any track
  whose player published a cover still drew an opaque blurred image and the
  checkbox appeared to do nothing.
- The OBS source now centres the lyric block in its rectangle. The layout hung
  from an anchor at 62 % of the height, so the active line and the lines under it
  sat well below the middle.
- The OBS source lost its **Local lyric folder** property. It was a bare path box
  with no picker, for a library most users do not have, and the plugin's job is
  the track that is playing. The standalone overlay and the C ABI still take a
  library directory (`--library`, `library_dir`).

## 0.2.0

Word-level lyrics, a five-source resolver, caches that survive a restart, and an
OBS plugin that fits OBS 33.

### Lyrics

- **QRC** (QQ Music): decrypted and parsed, per-character timing.
- **KRC** (KuGou): XOR and zlib decode, per-character timing.
- **YRC** (NetEase): reached through eapi anonymously, per-character timing when
  the song has it.
- **TTML** (Apple): parsed; the transport needs a subscriber token.
- Five sources are queried in parallel and ranked word-level first, exact before
  searched, so a slow service costs the slowest source instead of the sum.

### Caching

- A 1000-track LRU in memory and the same bound on disk, least-recently-used
  eviction, one file per track plus an index.
- A wrong match can be forgotten: `lyra-cache --forget` removes it and refuses
  that exact document, and `--allow` trusts the track again.
- Refusals are keyed by document digest, so a lyric the provider later fixes is
  accepted without anyone clearing a flag.
- The OBS plugin keeps its own cache, apart from the standalone overlay's.

### OBS plugin

- Ships in the OBS 33 plugin layout and the legacy one; OBS reads the first and
  skips the second.
- Font chosen through OBS's own font dialog.
- Transparent background by default, with an optional solid colour.
- Buttons to forget and re-allow the playing track.
- Labels and on-frame notices translated (en-US, zh-CN), language following
  Windows with `LYRA_OBS_LANG` as an override.

### Player time

- Playheads read from KuGou and NetEase process memory when the build is known,
  by code signature rather than a fixed address, falling back to the media
  session and then a wall-clock estimate.

### Fixed

- The vendored QQ DES came from a GPL-3.0 project while the tree is MIT OR
  Apache-2.0; it is now a port of the MIT reference, checked against it.
- Three diagnostic exports stay out of the shipped DLLs.
- The OBS plugin folder name must match the module, which is why OBS 33 had been
  loading the legacy copy.
- README credits the projects the algorithms come from, and every document is
  reachable from it.

### Internal

- `cargo fmt` and clippy clean.
- 326 tests.

## 0.1.0

The first release: LRC and enhanced LRC parsing, SMTC discovery and a clock that
survives sparse reports, a layered click-through overlay, karaoke wipe, duet and
bilingual layout, furigana, artwork backdrop, the C ABI (`lyra_overlay.dll`) and
the first OBS source (`lyra_obs.dll`).
