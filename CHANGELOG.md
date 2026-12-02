# Changelog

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
  particles cost 0.3 ms more, so the particles were never the expense — a
  full-frame translucent panel is.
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
  finished line on screen by design, so before this a long instrumental gap showed
  the last line at full strength until the next one replaced it.
- `lyra-demo --watch` re-renders a frame whenever the style package changes, images
  included, so tuning a colour no longer means retyping a command.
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
- `styles/rose-garden` sheds petals on each line, which is the effect the plan's
  floor table asked for: enough particles, enough opacity, enough speed to read.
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
  and a saved index that no longer exists falls back to `None` rather than to
  whichever package moved into its place.
- Selecting a package applies it under the property values — colours, font size
  and the panel switches still win — and loads its decoration images into the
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
  corners, and the preview tool resolves package-relative image paths — the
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
- The renderer is now created in every mode, not only when a window exists —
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
- Three diagnostic exports no longer reach the shipped DLLs.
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
