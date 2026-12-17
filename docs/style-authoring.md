# Authoring a lyric style

A style package is a folder with a `style.json` and the images it names. You do
not compile anything. Every field is optional, an unknown or misspelled field
produces a warning rather than a failure, and a package that fails to parse
leaves the previous look in place.

```text
rosalinda/
  style.json
  vine.png
  rose.png
  petal.png
```

Drop the folder in the location that matches your OBS version and installation.
It appears in the OBS source's **Style** list under the folder name:

```text
%ProgramData%\obs-studio\plugins\lyra_obs\data\styles\rosalinda\           OBS 33+, installed
<obs>\plugins\lyra_obs\data\styles\rosalinda\                             OBS 33+, portable
%ProgramFiles%\obs-studio\data\obs-plugins\lyra_obs\styles\rosalinda\     OBS 30 to 32, installed
<obs>\data\obs-plugins\lyra_obs\styles\rosalinda\                         OBS 30 to 32, portable
```

A host program loads a package with `lyra_set_style`, which takes the folder or
the `style.json` inside it.

In OBS, a property changed by hand wins over the package. The text block is
always centred in the source, so `layout.anchor` has no effect there; in
vertical writing it is centred across the source width instead of the height.

## The shortest useful package

```json
{
  "version": 1,
  "name": "Rosalinda",
  "palette": { "sung": "#E5536B", "unsung": "#F7EFE1E0", "idle": "#9FA8C88C" },
  "text": { "family": "Yu Mincho", "size_px": 46 },
  "panel": { "fill": "#141019F0", "radius_px": 32 }
}
```

That is a complete package: a crimson-to-champagne palette, a serif at 46 px, and
a rounded dark panel. Every other field keeps its default.

## Fields

Every field is optional. Colours are `#RRGGBB` or `#RRGGBBAA`; a two-element
array is a gradient.

| Field | Meaning |
| --- | --- |
| `version` | schema version; must be `1` |
| `name` | what the validator and `lyra_style_json` call it; the Style list shows the folder |
| `palette.sung` | sung colour, or a two-stop gradient |
| `palette.unsung` | colour of the not-yet-sung part; its alpha is the reveal strength |
| `palette.idle` | the following lines |
| `palette.translation` | the translation line |
| `palette.accent` | reserved; not drawn |
| `text.family` | font family name; without one, the system font that covers CJK |
| `text.fallback_family` | tried first for glyphs missing from `text.family`, before the system fonts |
| `text.size_px` | 8..400 |
| `text.bold` / `text.italic` | cut of the face, with or without a `family` |
| `text.shadow` | `true`, `false`, or `{dx, dy, blur, color}` |
| `text.outline` | `{px, color}`: a stroke around the glyphs, thinner around smaller text |
| `text.gradient` | two stops; wins over `palette.sung` |
| `text.glow` | `0.0..=1.0` strength of a halo in the sung colour around the portion already sung |
| `text.beat_glow` | Extra halo strength on bass hits in OBS, from 0 to 1. The combined glow is capped at 1. |
| `text.letter_spacing_px` | parsed, not applied |
| `panel.fill` | Panel colour across the overlay or source. Omit to inherit the host setting, or use `"#00000000"` for a transparent panel. |
| `panel.radius_px` | corner radius, half the shorter side at most |
| `panel.border` | `{px, color}` |
| `panel.padding` | parsed, not applied |
| `layout.writing_mode` | `horizontal` (default) or `vertical` for right-to-left CJK columns; `horizontal-tb` and `vertical-rl` are accepted aliases |
| `layout.anchor` | where the active line sits along the flow: its top as `0.0` top to `1.0` bottom in horizontal writing, its right edge as `0.0` left to `1.0` right in vertical writing |
| `layout.margin_px` | margin on the sides of the text flow: left and right in horizontal writing, top and bottom in vertical writing. A line longer than the room is drawn smaller until it fits, and the lines around it stay where they were |
| `layout.lines_ahead` | how many following lines to preview (`0..=8`) |
| `layout.align` | `left`, `center`, or `right`; in a vertical column these align the run to the top, middle, or bottom |
| `layout.frame_px` | `[width, height]` of the frame the decorations were sized for; see below |
| `layout.max_width_pct` / `layout.overflow` | parsed, not applied |
| `parts.translation` | `{size_pct, opacity}`: size as a percentage of the text, 57 by default, and `0.0..=1.0` on top of `palette.translation`, 1 by default. Size 0 hides it |
| `parts.romanization` | the same, 43 and 0.6 by default |
| `parts.interlude` / `bottom_line` | parsed, not drawn |
| `decorations` | pictures; see below |
| `effects.emphasis` | `{kind: "travelling", scale, neighbour_scale, neighbour_opacity}`; needs word timing, and rests on the last word in a gap |
| `effects.interlude` | `{kind: "dots", count, period_ms}`, in gaps of 1.2 s and more, including those marked by a blank LRC line |
| `effects.emit` | particles; see below |
| `effects.line_in` | `{kind: "fade" or "fade-slide", ms, from_px}` |
| `effects.line_out` | `{kind: "fade", ms}` |
| `behaviour` / `filters` | host concerns; reported and ignored |

## Transparent overlays

Use `"panel": {"fill": "#00000000"}` to clear a host's default panel.
In OBS, **Transparent background** hides the panel, border and cover for
any package. All sprites, flights, transforms, meters and particles keep
their slots. An outline helps the glyphs stand out over footage.

Use the optional top-level `transparent` object to provide alternate text
settings for this mode. For example, a pale lyric can use a dark stroke and
more opaque upcoming words.

```json
"transparent": {
  "outline": {"px": 2.6, "color": "#11172F"},
  "unsung": "#C9D6FFA6",
  "idle": "#ADBBECAA",
  "translation": "#DFE6FFED"
}
```

Omit any field to inherit its regular value. A dark lyric usually needs a
pale outline. OBS applies manual overrides after these settings. Check the
result against both light and dark footage, including the smaller translation.

For edge art that could cover a short source, set `transparent_size_px`
on the decoration. This optional width and height replace `size_px` in OBS
when transparency is active, with the same design-frame scaling. For example,
Perseid uses `"transparent_size_px": [1420, 83]` for its sky so the faded
ends stay outside the preview. Omit the field
to keep the original size. The artwork itself retains its own alpha.

Expand **Transparent versions** in the [style gallery](demo/README.md)
or open the [local player with transparency on](demo/index.html#transparent).
Use **Transparent background** (**T**) to compare any style with its original
preview. Choose **Your image** or drop a picture onto the player to change the
background for the player and thumbnails together. The picture stays local
and reloading the page clears it. The six **Minimal** styles use sample
gradients when transparency is off.

| Style folder | What appears over your scene |
| --- | --- |
| `clear-voice` | White and yellow captions with a dark outline for detailed footage |
| `inkstone` | Dark brush lettering with an ivory outline for pale artwork |
| `sunprint` | Bold italic lettering with a coral shadow |
| `star-thread` | Three gold stars above the lyric and a few sparks on each new line |
| `petal-post` | A small blossom branch beside the lyric and drifting petals |
| `mint-signal` | A compact OBS spectrum above the lyric, with a static image in other hosts |

These packages keep the frame edges free. Their decorations use `line`
anchors so they disappear when there is no active lyric. All six also
include vertical settings for Chinese and Japanese.

## Vertical writing

Chinese and Japanese lyrics can be set in vertical columns (縦書き) from the
layout section of a package:

```json
"layout": { "writing_mode": "vertical", "anchor": 0.78, "margin_px": 48, "align": "center" }
```

Columns read from top to bottom and are placed from right to left. The active
line is the rightmost column; its translation, romanisation and the preview
lines follow as columns to its left, and ruby readings sit in a smaller column
to the right of the characters they annotate. The karaoke wipe and gradient run
down the column, and shadows, outlines, glow, per-line sizes, emphasis and line
transitions work as they do in horizontal writing. A long column shrinks to fit
between the top and bottom margins instead of running off the frame. Duet lines
keep their singer's physical side: a duet-left block sits at the left margin
with its translations and preview columns continuing inward to the right, and
a duet-right block sits at the right margin with them continuing to the left.
Along a column, duet text still follows `layout.align` like every other line.

Vertical writing is available only for Japanese, Chinese or lyrics mixing the
two. Every displayed character in the document must be Han, kana, a CJK
punctuation mark, a digit, or whitespace, and at least one must be a Han or
kana letter. Translations, romanisations and ruby readings count too, except
that a translation or romanisation the style hides with a size of zero is not
displayed and does not count; ruby readings are always displayed. Digits,
punctuation or whitespace alone therefore stay horizontal, as does a document
whose displayed text contains a Latin letter, Hangul, a letter from another
language, an emoji or another symbol, so one style can stay on mixed
playlists.

Glyphs stand upright down the column. Brackets, dashes, the long vowel mark,
wave dashes and ellipses turn a quarter clockwise; commas and full stops move
from the lower-left to the upper-right of their cell; fullwidth and ASCII digits
stay upright in full em cells. Digits are not grouped sideways into one cell
(tate-chu-yoko).

Besides the package field, vertical writing can be selected with the OBS
*Vertical text (Chinese and Japanese)* switch, `lyra-demo --vertical` (or
`--writing-mode vertical`), `lyra-cli --vertical`, and `LYRA_FLAG_VERTICAL` in
the C ABI. A host switch wins over the package when it is set explicitly; in
OBS, leaving the switch untouched keeps the package's choice.

### One package for both directions

The holiday and seasonal packages keep their horizontal layout by default.
For a portrait source, try 360 × 760 with **Vertical text** enabled. The same
package switches back to its horizontal settings for mixed-language lyrics.

```json
"layout": {
  "margin_px": 139, "frame_px": [960, 300], "lines_ahead": 0,
  "vertical": {
    "margin_pct": 15, "lines_ahead": 1, "frame_px": [500, 600], "fit_flights": true
  }
}
```

Adding `layout.vertical` centres the column block across the frame. It does
not enable vertical writing by itself. Each omitted field inherits its usual
layout setting. `margin_pct` sets each top and bottom margin as a percentage
of source height (0 to 49). `lines_ahead` counts preview columns to the left.
`frame_px` sizes the decorations for the vertical design. With `fit_flights`
enabled, flying sprites keep their proportions while their offsets and travel
scale independently by width and height from the original `layout.frame_px`.
Leave it off for shooting stars that need to keep a fixed angle.

## Per-line overrides

```json
"overrides": [
  { "line": 1, "sung": "#E8D3A3", "unsung": "#F7EFE1C0", "size_px": 52 }
]
```

`line` is the zero-based index in the document, which is what the `LINE` event
reports. Use it for a chorus, a duet line, or a bridge that needs a different
look. A line with no override keeps the theme.

## Decorations

```json
"decorations": [
  { "image": "vine.png", "anchor": "panel.top-left", "offset_px": [14, -40],
    "size_px": [190, 133], "layer": "over-text", "opacity": 1.0 }
]
```

`anchor` is a box (`frame`, `panel`, `line`, `block`) and a compass point:
`top-left`, `top`, `top-right`, `left`, `center`, `right`, `bottom-left`,
`bottom`, `bottom-right`. The same point of the picture hangs there, so a rose
pinned to `panel.top-right` fills that corner at 720p and at 4K. Anything an
offset moves past the edge of the frame is cut off.

Pictures on `frame` and `panel` are always visible. Those on `line` and `block`
appear and disappear with the words.

`size_px` is in pixels. Leave it out (`[0, 0]`) to draw the image at its own size,
where it is copied pixel by pixel. Prepare a picture at the size it is drawn at,
or larger: shrinking keeps thin lines, while enlarging makes them soft. `layer`
is `under-text` or `over-text`.

A sized picture keeps its size in every frame, and in a small frame it can cover
the words. Name the frame the pictures were sized for, and they shrink with a
smaller one:

```json
"layout": { "frame_px": [1200, 300] }
```

The scale is the smaller of the two ratios, and the offsets follow it, so a
source of 600 by 300 draws these pictures at half their `size_px`. A larger frame
keeps them at their size, and a picture drawn at its own size never changes.

`image` names a file inside the package folder; a subfolder such as `art/vine.png`
is fine. Since packages are shared, any image path that uses a drive, a leading
slash, or `..` is dropped with a warning. The same applies to the particle
`sprite` below.

### Shooting stars and other moving pictures

Perseid sends small shooting stars across the sky. A decoration can fly in a
straight line from its normal anchor and offset, then disappear until the next
pass. For example:

```json
{
  "image": "meteor.png", "anchor": "panel.top-right", "layer": "under-text",
  "offset_px": [-32, -18], "size_px": [128, 40],
  "animation": {
    "kind": "flight", "travel_px": [-436, 84],
    "delay_ms": 300, "duration_ms": 1100, "period_ms": 6000
  }
}
```

The first flight starts at `delay_ms` in the song (default zero). The picture
fades in and out over the flight, moving by `travel_px` in `duration_ms`.
The next flight starts one `period_ms` after the first. Both times must be
positive and the period must be at least the duration. Travel scales with
the decoration. Pausing and seeking the song also pauses and seeks the flight.

### Native motion and audio response

Add `transform` to a decoration to animate a single image. For example, this
carp swings from its hanging loop and brightens with the midrange in OBS.

```json
{
  "image": "carp.png", "anchor": "panel.top-left", "layer": "under-text",
  "offset_px": [8, 6], "size_px": [138, 138],
  "transform": {
    "pivot": [0.54, 0.08], "swing_deg": 5.5, "period_ms": 2800,
    "audio": {"band": "mid", "brightness": 0.42}
  }
}
```

| Field inside `transform` | Effect |
| --- | --- |
| `pivot` | Centre of rotation and scaling as fractions of image width and height, measured from the top left. Defaults to `[0.5, 0.5]`. |
| `spin_rpm` | Revolutions per minute. Positive values turn clockwise. |
| `swing_deg` | Maximum angle to either side of the resting angle, in degrees. |
| `float_px` | Vertical travel to either side of the resting position, in design pixels. |
| `pulse` | Scale variation. A value of 0.05 cycles between 95% and 105% of the original size. |
| `period_ms` | Cycle length for swing, float and pulse. Defaults to 3000 ms, with a minimum of 100 ms. |
| `audio.band` | One of `bass`, `mid`, `treble` or `beat` (default). A beat is a short pulse triggered by a sudden increase in bass. |
| `audio.scale`, `audio.brightness` | Fractional changes at full signal, from −1 to 2. For example, 0.04 adds up to 4% and −0.2 takes away up to 20%. |

Timed transforms follow playback and can run alongside `animation.kind: "flight"`.
Give each its own period to make a falling leaf turn several times on the way
down. Spectrum bars replace the image and ignore its transform.

Both `transform.audio` and `text.beat_glow` listen to OBS mix 1 without a
separate spectrum source. They follow live sound even when the song clock
is paused. In silence or in an offline preview, the audio contribution falls
to zero and the timed effects still follow the song position.

### Live spectrum in OBS

Add `spectrum` to a sized decoration to replace its picture in Lyra Overlay
with mirrored, segmented bars. Each colour is one band, from bass on the left
to treble on the right (up to 128). For example, Side A uses ten bands:

```json
{
  "image": "meter.png", "anchor": "panel.right", "offset_px": [-12, 0],
  "size_px": [93, 240], "layer": "under-text",
  "spectrum": ["#EA4823", "#EA4823", "#F89521", "#F89521", "#EFC24D", "#EFC24D", "#10837D", "#10837D", "#182834", "#182834"]
}
```

The bars listen to OBS mix 1, just like Lyra Spectrum, so you do not need a
second source. In silence the centre row stays lit. The image is required for
previews and other hosts without access to the OBS mix.

## Particles

```json
"effects": { "emit": {
  "sprite": "petal.png", "count": 28,
  "lifetime_ms": [900, 2200],
  "velocity_px_s": [[-90, 90], [-170, -60]],
  "gravity_px_s2": 120,
  "size_px": [5, 12], "opacity": 0.85
} }
```

The burst starts with the line and is deterministic: the same song position
always gives the same picture. The particles are square, fade out over their
lifetime, and do not rotate. The values above start from a visible floor: fewer
than about twenty particles at under a third opacity disappear on real footage.

## Checking before you share

```bash
cargo run -p lyra-style -- check styles/rosalinda
```

```text
checking styles/rosalinda/style.json
  Rosalinda — 2 decoration(s), 3 image file(s), 2 effect(s) drawn
ok
```

It reports:

- **errors** for a missing image, an anchor the scene does not know, a text size
  outside 8..400, or a file over 8 MB;
- **warnings** for a key it does not know, a value of the wrong kind, a field this
  build parses but does not draw, an image outside the package folder, an
  oversized sprite, and an emit count above 512.

Exit code `0` is clean, `1` warnings only, and `2` errors. `lyra-style list styles`
lists what a directory holds.

## Previewing

```bash
cargo run -p lyra-demo -- fixtures/bilingual.lrc --at 2200 \
    --out preview.png --width 1200 --height 360 --style styles/rosalinda
```

Add `--watch` to write the frame again whenever the package changes, including
its images. This is the fastest way to tune a colour:

```bash
cargo run -p lyra-demo -- fixtures/bilingual.lrc --at 2200 --out preview.png \
    --width 1200 --height 360 --style styles/rosalinda --watch --seconds 600
```

The preview applies the same fields as the overlay and prints the same
"not drawn yet" warnings as the engine, so it cannot promise more than the
renderer delivers. Two things a preview can hide: a gradient inside a stroke
looks the same at 1200 px as at 4K, and a focus that doubles a glyph needs
vertical room. Render at the size you intend to use. A new OBS source is 600 by
300.

## Limitations

- Nothing is shaped or reordered: Arabic, Hebrew, and Indic scripts render
  incorrectly.
- Vertical writing is only for Japanese, Chinese or mixed Japanese and Chinese
  lyrics, with at least one Han or kana letter, and accepts Han, kana, CJK
  punctuation, digits and whitespace only. Digits, punctuation or whitespace
  alone stay horizontal, as do documents with Latin letters, Hangul, another
  language or other symbols; hidden translations and romanisations do not
  count, digits are not grouped as tate-chu-yoko.
- The renderer does not wrap a long line. It draws it smaller to fit between the
  margins, but not below 8 px.
- `parts.bottom_line` and `parts.interlude` are parsed and not drawn.
- `layout.max_width_pct`, `layout.overflow`, `layout.fade_range_px`,
  `text.letter_spacing_px`, and `panel.padding` are parsed and not applied.
- Live audio input is available in OBS. The only supported `animation.kind` is
  `flight`. Use `transform` for rotation, floating, pulsing and audio response.
- `effects.line_in` accepts only `fade` and `fade-slide`.
