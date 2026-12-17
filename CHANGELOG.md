# Changelog

## 1.5.0

Lyra 1.5.0 brings transparent overlays to every shipped style, six new Minimal
packages, and OBS dialog defaults that follow the selected package.

### Transparent overlays in OBS

- The dialog defaults for font, palette, outline and background come from the
  selected style package. Manual edits take priority over those defaults and
  survive a change of package.
- *Reset font, colours, outline and background* restores the current package's
  appearance while keeping the selected style, dimensions, lyric offset and
  writing direction. OBS's *Defaults* resets the whole source.
- *Transparent background* hides the panel, its border and artwork for every
  package while keeping decoration slots, particles, flight, transforms, audio
  response and spectrum meters.
- Packages can supply a `transparent` block with outline and secondary text
  colours for contrast over video. `transparent_size_px` on a decoration sets
  its size while the panel is hidden. Manual colour and outline edits override
  these package values.

### Styles and gallery

- Clear Voice, Inkstone, Sunprint, Star Thread, Petal Post and Mint Signal join
  the gallery as six Minimal packages designed for overlays on footage.
- The gallery previews 30 styles with music, including transparent native
  renders for every style and 22 vertical layouts.
- **Transparent background** (**T**) compares any style over a grid, dark or
  light surface. **Your image** or a dropped picture previews the overlay on a
  local picture for both the player and thumbnails; reloading clears it.

## 1.4.0

Lyra 1.4.0 contains vertical Japanese and Chinese layout, animated and
audio-reactive decorations, seasonal style packages, and an offline style
gallery.

### Vertical CJK writing

- Adds opt-in vertical (縦書き) layout for Chinese and Japanese lyrics. Columns
  read top to bottom and run right to left: the active line is rightmost, with
  its translation, romanisation and preview lines to its left and ruby in a
  small column on its right.
- Karaoke wipes and gradients travel down a vertical column, and shadows,
  outlines, glow, emphasis, line transitions, per-line sizes and fitting work
  in vertical writing as they do in horizontal writing.
- Vertical typesetting is available only for Japanese, Chinese or mixed
  Japanese and Chinese lyrics. Every displayed character (translations and
  readings included) must be Han, kana, CJK punctuation, a digit or
  whitespace, with at least one Han or kana letter; digits, punctuation or
  whitespace alone stay horizontal, as does any document containing Latin
  letters, Hangul, another language or other symbols. Translations and
  romanisations hidden by the style with size zero are not displayed and do
  not count, while ruby readings always do. Brackets, dashes, ellipses, wave
  dashes and the long vowel mark turn clockwise, commas and full stops move to
  the upper-right of their cell, and digits stay upright.
- Duet lines keep their singer's physical left or right side in vertical
  columns, with translations and preview columns continuing inward; vertical
  inline alignment follows the theme's `layout.align` instead of turning duet
  sides into top or bottom alignment.
- Select it with `layout.writing_mode: "vertical"` (or `vertical-rl`) in a
  style package, `--vertical` or `--writing-mode vertical` in `lyra-demo`,
  `--vertical` in `lyra-cli`, `LYRA_FLAG_VERTICAL` in the C ABI, or the new
  localized *Vertical text* switch in the OBS source. An explicit host choice
  wins over the package.
- Adds vertical Chinese and Japanese sample lyrics under `fixtures`.

### Animated decorations

- Decorations support straight-line flights, timed rotation, swing, float and
  pulse. In OBS they also react to the mix with changes in scale and
  brightness.
- `text.beat_glow` boosts glow on bass hits, and sized decorations can show
  live segmented spectrum bars in OBS.
- The Side A style draws a live audio meter.

### Styles and gallery

- The release includes fifteen seasonal and festival style packages, and Rose
  Garden uses animated decorations.
- The offline gallery offers video and image previews for all 24 shipped
  styles, including portrait vertical previews.

## 1.3.0

Lyra 1.3.0 adds an optional OBS installer, localized OBS source names,
version-specific OBS archives, GitHub Actions release publishing, and rendering
improvements for outlines, fonts, and long lines.

### OBS plugin

- Adds *Outline the text* with its own width and colour, like OBS's text source.
  With a style package, a changed width or colour restyles the package's stroke,
  and the switch adds or removes it.
- Bold from OBS's font dialog takes effect. The plugin finds a family under the
  name the dialog shows, which on a Chinese desktop is `微软雅黑` rather than
  `Microsoft YaHei`. A family without a bold face, such as SimHei or KaiTi, is
  drawn with thicker strokes, also in the overlay and the demo.
- Removes the *Artwork file* field. Artwork comes from the cover the player
  publishes, and a file path in older settings has no effect. *Take the sung
  colour from the artwork* moves under *Sung colour*.
- A new *Lyra Overlay* source is 600 pixels wide instead of 1280, with the height
  staying at 300. OBS saves only values that differ from the defaults, so a
  source left at its default width also becomes 600 pixels wide once this version
  is installed.
- A line wider than the space between the margins is drawn smaller until it fits,
  instead of running past the frame edges. It keeps the height of its full size,
  so surrounding lines stay where they are. Translations and following lines fit
  the same way.
- A style package can declare the frame its pictures were sized for with
  `layout.frame_px`. In a smaller frame the pictures and their offsets shrink; a
  larger frame keeps their size. Rose Garden declares 1200 by 300, so in a new
  600 by 300 source its garland and corsage are half as large and stay in the
  corners.

### Installing and releasing

- Adds an optional OBS installer, `Lyra-OBS-Setup-<version>.exe`. It detects an
  installed OBS or accepts a portable folder, reads the version from `obs64.exe`,
  and installs the matching layout. It registers an uninstaller in Windows
  Settings, refuses to run while OBS is open, removes an older legacy DLL when
  migrating OBS 33 to the new layout, and leaves user-added styles and the lyric
  cache in place. Installed OBS 33 uses
  `%ProgramData%\obs-studio\plugins\lyra_obs\`; installed OBS 30 to 32 keeps the
  DLL and data under `%ProgramFiles%\obs-studio\`. The wizard is available in
  English and Simplified Chinese, follows the Windows display language, accepts
  `/LANG` to override it, and `/OBSROOT=` to preselect a folder for unattended
  installs.
- OBS shows the two sources in the plugin's interface language: `Lyra Overlay`
  and `Lyra Spectrum` in English, `Lyra 歌词叠加` and `Lyra 频谱` in Simplified
  Chinese. The language follows Windows and `LYRA_OBS_LANG` overrides it. The
  internal source IDs do not change, so existing scenes keep their sources.
- Splits the OBS release into two archives:
  `lyra-obs-<version>-obs33.zip` for OBS 33 and later (`plugins/lyra_obs/`), and
  `lyra-obs-<version>-obs32.zip` for OBS 32 and earlier (`obs-plugins/64bit/`
  with its data under `data/obs-plugins/lyra_obs/`). Each holds only its own
  layout, labels, styles, and documents. The combined
  `lyra-obs-<version>.zip` is removed.
- Adds a Simplified Chinese README, `README.zh-CN.md`. Every archive and the OBS
  installer include it.
- Adds GitHub Actions release publishing. A `v*` version tag or a manual Release
  run builds and tests on `windows-latest` against the official OBS Studio
  33.0.3 runtime and Inno Setup 7.1.0. It publishes both raw DLLs, the three
  archives, the OBS installer, and a checksum manifest as workflow artifacts and
  GitHub Release assets. The tag must match the version in `Cargo.toml`.

## 1.2.0

A broad correction release covering song matching, caching, parsers, timing,
rendering, the OBS plugin, and the DLL.

### Resolution and caching

- Answers rank by whether title and artist agree, then by quality, so a cover
  cannot beat the song itself. KuGou now applies the same threshold as the other
  sources.
- *Forget* persists. It refuses the service a lyric came from even when the lyric
  was read back from disk, and it keeps earlier refusals. Only the winner of a
  lookup is cached. A wrong lyric cached by an earlier version still has to be
  forgotten once.
- Programs that share a cache folder keep each other's songs and refusals. Each
  earlier version wrote back the list it had read at startup. Lyra 1.1.0 still
  does.
- Translations survive a source with better timing. Only NetEase translates, so
  the translation was lost whenever QQ, KuGou, LRCLIB, or NetEase's own
  word-level lyric won. It now goes under the lines with the same words and is
  stored beside the lyric. Songs cached by an earlier version stay as they are.
- A failing route to a service leaves the next one available: the plain lyric of
  NetEase and QQ when the word-level request fails, and LRCLIB's search when its
  exact lookup fails. When QQ reports no song, the lookup ends without a second
  request; it waits only when QQ reports rate limiting.
- KuGou finds more songs. Its search uses `artist - title` with `、` between two
  artists, while Lyra had asked for `title artist` and then the title alone.
  Among equally good lyrics the first wins, as KuGou recommends, rather than the
  last.
- A local file that names another artist is refused, so `Adele - Hello.lrc` does
  not serve Lionel Richie's "Hello". A track number, the album, another spelling,
  or another script does not count as another artist. Network answers follow the
  same rules, so "Beyonce" matches "Beyoncé" and 張國榮 matches 张国荣, while a
  family name in common is not enough.
- Only "feat.", "ft.", and "featuring" mark a featured artist. "The Fray" stays
  one name, and The Weeknd's "Heartless" does not pass for theirs.
- The local library reads `.krc`, `.qrc`, and `.yrc` too, along with the
  encrypted files of the KuGou player and text in GBK and UTF-16. When a song has
  several files, the one with word timing is used.

### Lyrics and formats

- QRC: a line starting with a bracketed word stays a QRC document, and brackets
  that are not timing stay in the words. A title in 《》 remains text.
- TTML: spaces between words survive, and `&#8217;` and other numeric entities
  are decoded. A translation or romanisation inside a line gets its own row
  instead of entering the lyric, and backing vocals inside a line become a line
  of their own. A document without any timing is an error, as documented.
- LRC: a closing word tag ends the line instead of letting it run to the next
  one. Several lines at one timestamp become one line with its translation and
  romanisation, also in the Lyricify formats, so the lyric keeps its place. A
  blank line in a NetEase translation leaves its line in place.
- These changes alter the line count of affected documents, so line numbers used
  by a style's `overrides` and reported in the `LINE` event shift accordingly.
- YRC keeps words such as `(yeah)`, and KRC and enhanced LRC keep `<3`. QRC keeps
  lines containing a colon, and a quotation mark in the words does not cut the
  document off. A QQ lyric that an earlier version cached truncated has to be
  forgotten once.
- `[offset:]` applies in KRC, QRC, and the Lyricify formats as well as LRC.
  `lyra-cli` honours it, and its `--offset` works for every format.
- Lyricify Lines is recognised without its header line instead of showing blank
  lines.
- The parser clamps absurd numeric values in a lyric so debug builds finish, and
  a line full of brackets parses in milliseconds. A KRC or QRC that unpacks to
  more than 8 MB is refused.

### Timing and playback

- A song already playing starts at the right position, even when its player
  reports a position only on certain events.
- The clock stays on the player's position. A report arriving while a correction
  is running is counted once, so a 300 ms error settles in about four seconds
  without passing the player's position. A new playback speed during a correction
  moves the lyrics with the audio.
- A length or album published late by the player keeps the words on screen while
  the song is looked up again. A player that closes also takes its text with it,
  in the DLL or in OBS, including when it closes right after a song begins.
- The next song's position arrives together with its title, and a position of
  zero is valid. Late song details keep an estimated position running. A hanging
  player does not hold up the others.
- A lookup that finishes after the song changed is dropped by the DLL, the demo,
  and the OBS source instead of appearing under the next song.

### Rendering and styles

- Outlines extend past the glyph's own box instead of being clipped at it.
- A style image that points outside the package folder is dropped with a warning.
- A misspelled key inside an object and a value of the wrong kind produce
  warnings.
- Glyphs missing from a style's font come from its `fallback_family` or from a
  Windows font, so Hangul, Thai, `♪`, and emoji draw. For a `.ttc` file, the face
  named in the style is used.
- Translations and romanisations are smaller than the lyric in every style, as
  `parts` specifies or by default, and scale with the text size in the DLL, the
  OBS source, and the demo. Size 0 hides them. A line with its own size makes
  room for its translation.
- Backing vocals are dim as documented, and one that starts later keeps the line
  it accompanies in place.
- Travelling emphasis rests on the last word in a gap instead of lighting up the
  whole line. A gradient fades with its line, and smaller text gets a thinner
  outline. Interlude dots also appear in gaps marked by a blank LRC line, and
  pictures pinned to the frame or panel stay visible while nothing is sung.
- The glow covers only the sung portion, so dim upcoming words stay clean and the
  small characters beside a travelling emphasis keep a narrow glow.
- Pictures are sharper: copied pixel by pixel at their own size, averaged when
  drawn smaller, and free of dark edges. A picture without `size_px` anchors
  correctly, including at the top left. Demo PNGs have correct colours where
  translucent, and the glyph cache has a size limit.
- `styles/rose-garden` has new artwork: a garland of roses, a corsage with a
  butterfly, and petals. The words sit higher between the two, and the petals are
  larger, fewer, and slower. The translation in `styles/pink-outline` is pink
  instead of white with a white outline.

### OBS plugin

- The lyric source is transparent unless configured otherwise and is centred, as
  documented. Properties left untouched do not override the style package, the
  artwork sits above the background colour, and a cover leaves with its track.
- The spectrum source keeps its settings across restarts, a second source
  animates with the audio as well, band counts other than 64 show the whole range,
  and an untouched source keeps its 64 bars and colours. Waterfall and Ridgeline
  keep 48 frames instead of two, and Ridgeline draws the newest frame in front.
- The style package and spectrum style lists contain entries. Both had been built
  with enum values libobs does not recognise. A package is stored by folder name,
  so adding a folder keeps the style of a saved scene.
- A style, font, or picture that cannot be used is recorded in the OBS log. The
  current track is logged only when OBS starts with `--verbose`. A panic during a
  lookup leaves the next lookup running, also in the DLL.
- A steady tone stands still in the spectrum instead of flickering, bars fall
  equally fast at every frame rate, and no audio is lost while a frame is
  analysed. The background is painted once, *Dots* sit at their level, and the
  blocks of *Segmented* keep their places with dark lines of one width between
  them.

### DLL, demo, and tools

- DLL: sprites set before start, or together with a style, survive. An engine
  that ended by itself can be started again, and a panic inside it becomes an
  `ERROR` event. Every export catches panics as documented, and the DLL can be
  unloaded while a lookup still waits for a server.
- DLL: a package's font is used, its warnings are `ERROR` events, and
  `lyra_set_style` accepts the folder too. Options take precedence over the
  package: a sung colour beats its gradient too, and `art_path` beats the player's
  thumbnail. Words a host sets in response to `TRACK` stay. `lyra_overlay.h`
  defines `LYRA_FLAG_KEEP_TRANSLATION_LINES`.
- `lyra-demo --window` shows a package's pictures, drops the cover of the previous
  song, and keeps the picture from `--art`. `--watch` starts from the demo's own
  look each time.
- `smtc-probe --seek` seeks to the right position and in the named player instead
  of all players. Every command now requires a player name, or `all`.
- Escape closes the overlay of `lyra-demo` and `lyra-host` in the console that
  runs it and leaves every other overlay alone.

### Packaging and tools

- The programs use the names the documents describe: `lyra-cli` for `lyr` and
  `lyra-cache` for `cache_tool`. `lyra-players` builds a library without a DLL.
- Release archives carry the notices of the ported code and the licences of the
  crates linked into each DLL. `release.ps1 -Output` writes to a folder other than
  `dist/`.
- A fresh clone builds without OBS installed, and generating `obs.lib` afterwards
  triggers a rebuild.

## 1.1.0

- Golden digests for individual style fields: one pinned scene digest each for
  the panel, stroke, gradient, emphasis, transition, interlude, and per-line
  override, so a change to what a field draws fails a test named after it. The
  gradient is part of the glyph digest, so a ramp change fails a golden test too.
- Rounded panels are about eight times faster. The interior of each scanline uses
  a bulk integer fill instead of a per-pixel blend, and the border is drawn as a
  ring rather than an outer fill followed by an inner one. A 4K frame with a
  full-frame panel, two sprites, and 28 particles went from 158 ms to 18.8 ms;
  1080p with the same style takes 5.4 ms.
- A 4K frame with effects and no panel takes 3.5 ms, and 200 particles add 0.3 ms.
  A full-frame translucent panel is the main cost.

## 1.0.0

The project is renamed Lyra. The new name covers the folder, the crate prefixes
(`lyra-model` through `lyra-players`), the binaries (`lyra-demo`, `lyra-cli`,
`lyra-host`, `lyra-style`), the DLLs (`lyra_overlay.dll`, `lyra_obs.dll`), the ABI
(`lyra_create`, `LYRA_EVENT_LINE`, `LyraOptions`), the OBS module and its plugin
folder, the release archives, and the cache directory (`%LOCALAPPDATA%\lyra`).

Two changes matter before upgrading:

- **The ABI symbols changed.** A host built against `lyr_*` must be rebuilt.
  There is no compatibility shim, and `lyra_abi_version()` still reports `1`
  because the shape of the API is unchanged; only the names changed.
- **The cache moved.** Lyrics cached under `lyric-overlay` are not read, so the
  first play of each song fetches again.

## 0.21.0

- Per-line overrides. `"overrides": [{ "line": 1, "sung": …, "unsung": …, "size_px": … }]`
  styles one line differently from the rest by its index in the document.

## 0.20.0

- `line_out` fades a line out over `ms` after it ends. `Cursor::active` keeps the
  finished line on screen by design, so a long instrumental gap held the last line
  at full strength until the next one replaced it.
- `lyra-demo --watch` re-renders a frame whenever the style package changes,
  including images, so tuning a colour takes one save instead of retyping the
  command.

## 0.19.0

- Romanisation appears under the translation, smaller and fainter, sized and
  faded by `parts.romanization`; `parts.translation.opacity` applies too. TTML
  `x-roman` paragraphs fold into the line above instead of becoming a line of
  their own, matching how a Japanese song with a romanised subtitle arrives.
- `fixtures/romanized.ttml` shows the arrangement.

## 0.18.0

- Line transitions. `Theme::transition` fades a line in over `fade_ms` and slides
  it up `slide_px`, with every layer fading together: fill, stroke, shadow, glow,
  and the wipe's sung colour. The timeline does not move, so a transition only
  dims a line and never delays it.
- A style's `effects.line_in` with `kind: "fade"` or `"fade-slide"` reaches the
  theme. `scale-in`, `blur-in`, and `line_out` still warn.
- Fixed: interlude dots appeared under every long line because the gap test
  checked whether the next line was far away rather than whether a line was still
  being sung. A regression test pins the behaviour.

## 0.17.0

- Adds `lyra-style`, a validator for style packages. `check <path>` reports
  missing images, unknown anchors, oversized sprites, and fields this build parses
  but does not draw, with exit codes `0`, `1`, and `2` for use in scripts.
  `list <directory>` shows what a directory holds. A test validates every shipped
  package.
- Adds `docs/style-authoring.md`, covering every field, decorations, particles,
  the validator, and the fields that are not implemented.

## 0.16.0

- Particles. `Theme::emit` throws `count` sprites from random points along a line,
  each a closed-form function of its age with velocity, gravity, fade, and
  shrink. Nothing is simulated, so the burst is deterministic and a dropped frame
  costs nothing. A scene test pins that the same time gives the same digest.
- A style's `effects.emit` reaches the theme, and `Style::image_files()` returns
  the package's image order so the emit sprite shares the sprite table with the
  decorations. Both hosts load that list.
- `styles/rose-garden` sheds petals on each line, meeting the particle floor
  through enough particles, opacity, and speed to read.

## 0.15.0

- Interlude dots. `Theme::interlude` draws three pulsing dots in a gap of at
  least 1.2 s. They replace the next-line preview so two indicators do not compete
  in one place. A style's `effects.interlude` reaches the theme instead of a
  warning.
- `fixtures/interlude.syl` has a seven-second gap so the behaviour can be
  previewed.

## 0.14.0

- Travelling emphasis. `Theme::emphasis` scales the character under the playhead
  and shrinks and fades its neighbours. Advances follow the scaled glyphs so the
  line re-centres as the focus moves, and the stroke, glow, and shadow passes
  scale with it. A style's `effects.emphasis.kind = "travelling"` reaches the
  theme instead of a warning.
- `styles/focus-emphasis` reproduces the recording it came from and ships with
  `fixtures/emphasis.syl`, so the effect can be previewed without a
  syllable-synced song.

## 0.13.0

- The OBS source has a **Style** list. Packages are discovered under
  `plugins/lyra_obs/data/styles/<name>/style.json` and the legacy
  `data/obs-plugins/lyra_obs/styles`, listed by folder name with `None` first. A
  saved index that is gone falls back to `None` rather than to whichever package
  moved into its place.
- Selecting a package applies it under the property values: colours, font size,
  and panel switches still win. Its decoration images load into the renderer, with
  a log line for each image that fails.
- The plugin logs how many packages it found and their names at load, so an empty
  list is diagnosable without opening the dialog.
- `release.ps1` ships `styles/` inside the plugin archive in both layouts.

## 0.12.0

- Two-stop gradients on lyric text. `Gradient { from, to, x0, x1 }` carries the
  line's span rather than a per-glyph span, so colour runs continuously through
  the words, and `Canvas::blit_gradient` samples it per pixel while the karaoke
  wipe still takes the elapsed side. A style's `palette.sung` stops or its
  `text.gradient` feed it.
- `pink-outline` shows the recording's treatment: a pink ramp inside a white
  stroke.

## 0.11.0

- Decorations. `Theme::decorations` places sprites against the frame, the panel,
  the active line, or the text block, by the fraction of that box from which the
  sprite hangs. `Cmd::Sprite` carries the backend's slot index, and
  `Canvas::blit_sprite` draws it bilinearly with an opacity, at the image's
  own size when the style asks for one.
- `lyra_set_sprite(engine, index, bytes, len)` uploads an image for a package
  decoration. Bytes are decoded on the runtime thread, and loading a style clears
  the table so a reload starts clean.
- `styles/rose-garden` ships a vine and a rose badge anchored to the panel's
  corners. The preview tool resolves package-relative image paths, so the
  decoration path works end to end from JSON to pixels.

## 0.10.0

- Text can be stroked. `Theme::outline` draws a `Cmd::Glyph` with `stroke_px`, and
  the renderer dilates the cached glyph mask instead of drawing a ring of copies.
  At 1200×300 with 513 glyph commands, the stroke costs 6% per frame where a ring
  of sixteen copies cost 76%. The mask cache is keyed by stroke width, so an
  outlined line pays for dilation once per glyph, not once per frame.
- A style package's `text.outline` reaches the theme. `pink-outline` in `styles/`
  shows the result, with its white stroke around the pink fill matching the
  recording it came from.

## 0.9.0

- `LYRA_FLAG_OFFSCREEN` and `lyra_render_frame`: an engine can run with no window
  and hand frames to a host as premultiplied BGRA. The engine renders on its own
  tick, and the caller copies the newest frame. A 1920×300 frame takes 1.16 ms
  mean to copy in release, and a 1920×1080 frame takes 2.89 ms, measured by
  `lyra-host --offscreen`.
- The renderer is created in every mode. The window is one consumer of the
  canvas, and frame export is the other.
- `lyra-host` has an `--offscreen` mode that pulls frames, reports the copy cost,
  and can dump the last frame, so a foreign caller exercises the export.

## 0.8.0

- A `lyra-style` crate owns the style package schema. Palettes, text, panel,
  layout, parts, and decorations parse into typed values; every field this build
  cannot draw produces a warning rather than being dropped; and the supported
  subset converts to a scene theme. A test parses every package in `styles/`, so
  the samples cannot drift from the schema.
- Adds `lyra_set_style`, `lyra_reload_style`, and `lyra_style_json`. Loading
  parses on the calling thread and fails with `LYRA_E_INVALID` and a reason.
  Unsupported fields arrive as `LYRA_EVENT_ERROR` messages instead of failing the
  load. The runtime thread applies the package on its next frame, and an explicit
  `LyraOptions` colour still wins over the package.
- The preview tool uses the same parser, replacing its own earlier
  implementation.

## 0.7.0

- `LYRA_EVENT_LINE` carries the whole line: per-word timing in `words`, `ruby`
  (character offsets), `romanization`, and `role` (`lead`, `background`,
  `duet-left`, `duet-right`). A host can draw per-character effects from the
  event alone, and background vocals arrive as their own lines with a role.
- TTML `ttm:role="x-roman"` and `x-romanization` parse into
  `Line::romanization` instead of being dropped.
- The scene can draw a rounded panel: `Cmd::Panel` with radius, fill, border, and
  border width, rendered by `Canvas::panel`. The preview tool applies
  `panel.radius_px` and `panel.border` from a style package, so the samples in
  `styles/` show real rounded corners.

## 0.6.0

- The preview tool reads a style package. `lyra-demo --style styles/folia-night`
  applies palette, size, family and weight, glow, shadow, panel fill, layout, and
  the translation ratio, and warns once for every field the renderer cannot draw.
- Adds four sample packages in `styles/`: the default look, an Apple-Music-like
  page, a gradient night theme, and the travelling emphasis from the stream
  samples.
- Adds `--style` and `--spectrum-style` to `lyra-demo`.

## 0.5.1

- Fixes the karaoke wipe direction. Every glyph to the right of the boundary had
  taken the sung colour, so the elapsed part stayed pale and the tail lit up,
  leaving a line almost entirely unsung at its end. The elapsed side is now the
  sung side, and the test pins that direction.

## 0.5.0

- Adds three spectrum styles based on the families catalogued in the
  [Visualisation Atlas](https://github.com/kieransimkin/FrameRudiments/blob/main/docs/visualisation-atlas.md):
  **Radial** (annular spokes, after the classic circular visualisers),
  **Waterfall** (a scrolling time-frequency display, like an RF analyser), and
  **Ridgeline** (offset stacked traces, the joy-plot look). There are nine styles
  in total.
- Two styles look back in time, so the painter takes a `History` owned and fed by
  the caller through [`draw`]. The OBS source and the demo each keep one, and
  `draw_bars` still exists for a single frame.

## 0.4.1

- Skipping to another song clears the lyric instead of leaving the previous words
  on screen while the new track is looked up. The OBS source, the C ABI engine,
  and the demo all do this, and only for a genuinely different track. Players
  republish metadata while the same song plays, and clearing then would make the
  words vanish mid-line.
- The artwork backdrop is a switch of its own: **Show the artwork as
  background**. The OBS source has three looks from two controls: transparent,
  the cover, or the colour. A track whose player publishes no cover falls back to
  the colour instead of having no background.

## 0.3.1

- Both sources draw through `obs_source_draw` instead of calling
  `gs_draw_sprite` themselves. Drawing without a bound effect left no vertex
  shader, and OBS logged `device_draw (D3D11): No vertex shader specified`
  together with `effect_setval_inline: invalid param` every frame the source was
  visible.

## 0.3.0

- Six spectrum styles chosen from a drop-down instead of a number: **bars**,
  **mirrored**, **segmented** (LED blocks), **caps** (a peak mark on each bar),
  **line** (a curve with the area beneath it shaded), and **dots**. The stored
  value remains an integer, so existing scenes keep their look.

## 0.2.2

- The spectrum source reads its **low** and **high** colour properties. `update`
  applied width, height, style, sensitivity, and band count but never the two
  colours, so picking one changed nothing and the bars kept their default
  blue-to-pink ramp.

## 0.2.1

- The OBS source's **Transparent background** switch hides the artwork backdrop
  as well as the panel. Earlier versions affected only the panel, so any track
  whose player published a cover still drew an opaque blurred image and the
  checkbox appeared to do nothing.
- The OBS source centres the lyric block in its rectangle. Earlier versions
  anchored the layout at 62% of the height, which placed the active line and
  following lines well below the middle.
- Removes the OBS source's **Local lyric folder** property. It was a bare path
  box with no picker for a library most users do not have, and the plugin's job
  is the track that is playing. The standalone overlay and the C ABI still accept
  a library directory through `--library` and `library_dir`.

## 0.2.0

Word-level lyrics, a five-source resolver, caches that survive a restart, and an
OBS plugin that fits OBS 33.

### Lyrics

- **QRC** (QQ Music): decrypted and parsed, with per-character timing.
- **KRC** (KuGou): XOR and zlib decode, with per-character timing.
- **YRC** (NetEase): reached through eapi anonymously, with per-character timing
  when the song has it.
- **TTML** (Apple): parsed; the transport needs a subscriber token.
- Five sources are queried in parallel and ranked word-level first and exact
  before searched, so a slow service costs the slowest source instead of the sum
  of all five.

### Caching

- A 1000-track LRU cache in memory and the same bound on disk, with eviction of
  the track used longest ago, one file per track, and an index.
- A wrong match can be forgotten: `lyra-cache --forget` removes it and refuses
  that exact document, and `--allow` trusts the track again.
- Refusals are keyed by document digest, so a lyric the provider later fixes is
  accepted without anyone clearing a flag.
- The OBS plugin keeps its own cache, separate from the standalone overlay's.

### OBS plugin

- Ships in the OBS 33 plugin layout and the legacy one; OBS reads the first and
  skips the second.
- Font is chosen through OBS's own font dialog.
- Transparent background by default, with an optional solid colour.
- Buttons to forget and re-allow the playing track.
- Labels and on-frame notices are translated (en-US, zh-CN), with the language
  following Windows and `LYRA_OBS_LANG` as an override.

### Player time

- Playheads are read from KuGou and NetEase process memory when the build is
  known, by code signature rather than a fixed address, falling back to the media
  session and then a wall-clock estimate.

### Fixed

- The vendored QQ DES came from a GPL-3.0 project while the tree is MIT OR
  Apache-2.0. It is now a port of the MIT reference, checked against it.
- OBS 33 had been loading the legacy plugin copy because the plugin folder name
  did not match the module.
- Three diagnostic exports remain out of the shipped DLLs.

## 0.1.0

The first release: LRC and enhanced LRC parsing, SMTC discovery, a clock that
survives sparse reports, a layered click-through overlay, karaoke wipe, duet and
bilingual layout, furigana, artwork backdrop, the C ABI (`lyra_overlay.dll`), and
the first OBS source (`lyra_obs.dll`).
