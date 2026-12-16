# Authoring a lyric style

A style package is a folder with a `style.json` and the images it names. You do
not compile anything, and you cannot break the overlay: every field is optional,
an unknown or misspelt field is a warning rather than a failure, and a package that
fails to parse leaves the look in place that was there before.

```text
rosalinda/
  style.json
  vine.png
  rose.png
  petal.png
```

Drop the folder in the place that matches your OBS version and installation, and
it appears in the OBS source's **Style** list under the name of the folder:

```text
%ProgramData%\obs-studio\plugins\lyra_obs\data\styles\rosalinda\           OBS 33+, installed
<obs>\plugins\lyra_obs\data\styles\rosalinda\                             OBS 33+, portable
%ProgramFiles%\obs-studio\data\obs-plugins\lyra_obs\styles\rosalinda\     OBS 30 to 32, installed
<obs>\data\obs-plugins\lyra_obs\styles\rosalinda\                         OBS 30 to 32, portable
```

A host program loads it with `lyra_set_style` instead, which takes the folder or the
`style.json` in it.

In OBS a property the user changed wins over the package, and the text block is
always centred in the source's height, so `layout.anchor` has no effect there.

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
a rounded dark panel. Everything else keeps its default.

## Fields

Every field is optional. Colours are `#RRGGBB` or `#RRGGBBAA`; a two-element array
is a gradient.

| Field | Meaning |
| --- | --- |
| `version` | schema version; must be `1` |
| `name` | what the validator and `lyra_style_json` call it; the Style list shows the folder |
| `palette.sung` | sung colour, or a two-stop gradient |
| `palette.unsung` | colour of the not-yet-sung part; its alpha is the reveal strength |
| `palette.idle` | the following lines |
| `palette.translation` | the translation line |
| `palette.accent` | reserved; not drawn yet |
| `text.family` | font family name; without one, the system font that covers CJK |
| `text.fallback_family` | asked first for what `text.family` has no glyph for, before the system's fonts |
| `text.size_px` | 8..400 |
| `text.bold` / `text.italic` | cut of the face, with or without a `family` |
| `text.shadow` | `true`, `false`, or `{dx, dy, blur, color}` |
| `text.outline` | `{px, color}`: a stroke around the glyphs, thinner around smaller text |
| `text.gradient` | two stops; wins over `palette.sung` |
| `text.glow` | `0.0..=1.0` strength of a halo in the sung colour, around what has been sung |
| `text.letter_spacing_px` | parsed, not applied yet |
| `panel.fill` | panel colour; omit for no panel. The panel is as large as the overlay or the source |
| `panel.radius_px` | corner radius, half the shorter side at most |
| `panel.border` | `{px, color}` |
| `panel.padding` | parsed, not applied yet |
| `layout.anchor` | vertical anchor, `0.0` top to `1.0` bottom |
| `layout.margin_px` | horizontal margin. A line wider than the room between the margins is drawn smaller until it fits, and the lines around it stay where they were |
| `layout.lines_ahead` | how many following lines to preview (`0..=8`) |
| `layout.align` | `left`, `center` or `right` |
| `layout.frame_px` | `[width, height]` of the frame the decorations were sized for; see below |
| `layout.max_width_pct` / `layout.overflow` | parsed, not applied yet |
| `parts.translation` | `{size_pct, opacity}`: size as a percentage of the text, 57 by default, and `0.0..=1.0` on top of `palette.translation`, 1 by default. Size 0 hides it |
| `parts.romanization` | the same, 43 and 0.6 by default |
| `parts.interlude` / `bottom_line` | parsed, not drawn yet |
| `decorations` | pictures; see below |
| `effects.emphasis` | `{kind: "travelling", scale, neighbour_scale, neighbour_opacity}`; needs word timing, and rests on the last word in a gap |
| `effects.interlude` | `{kind: "dots", count, period_ms}`, in gaps of 1.2 s and more, the ones a blank LRC line marks included |
| `effects.emit` | particles; see below |
| `effects.line_in` | `{kind: "fade" or "fade-slide", ms, from_px}` |
| `effects.line_out` | `{kind: "fade", ms}` |
| `behaviour` / `filters` | host concerns; reported and ignored |

## Per-line overrides

```json
"overrides": [
  { "line": 1, "sung": "#E8D3A3", "unsung": "#F7EFE1C0", "size_px": 52 }
]
```

`line` is the zero-based index in the document, which is what the `LINE` event
reports. Use it for a chorus, a duet line, or a bridge that wants to look
different; a line with no override keeps the theme.

## Decorations

```json
"decorations": [
  { "image": "vine.png", "anchor": "panel.top-left", "offset_px": [14, -40],
    "size_px": [190, 133], "layer": "over-text", "opacity": 1.0 }
]
```

`anchor` is a box (`frame`, `panel`, `line`, `block`) and a compass point:
`top-left`, `top`, `top-right`, `left`, `center`, `right`, `bottom-left`,
`bottom`, `bottom-right`. The same point of the picture hangs there, so a rose pinned
to `panel.top-right` fills that corner at 720p and at 4K. What an offset moves past
the edge of the frame is cut off.

Pictures on `frame` and `panel` are always there. The ones on `line` and `block` come
and go with the words.

`size_px` is in pixels; leave it out (`[0, 0]`) to draw the image at its own size,
where it is copied pixel by pixel. Prepare a picture at the size it is drawn at, or
larger: shrinking it keeps the thin lines, enlarging it makes it soft.
`layer` is `under-text` or `over-text`.

A sized picture keeps its size in every frame, and in a small one it can cover the
words. Name the frame you sized the pictures for, and they shrink with a smaller one:

```json
"layout": { "frame_px": [1200, 300] }
```

The scale is the smaller of the two ratios, and the offsets follow it, so a source
of 600 by 300 draws these pictures at half their `size_px`. A larger frame keeps
them at their size, and a picture drawn at its own size never changes.

`image` names a file inside the package folder; a subfolder is fine, as in
`art/vine.png`. A package is something people download, so a picture named by a
drive, a leading slash or a `..` is dropped with a warning. The same goes for the
particle `sprite` below.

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

The burst starts with the line and is deterministic: the same song position always
gives the same picture. The particles are square, fade out over their lifetime and do
not turn. The values above start from a visible floor: fewer than about twenty
particles at under a third opacity disappear on real footage.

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
  build parses but does not draw, an image outside the package folder, an oversized
  sprite, and an emit count above 512.

Exit code `0` is clean, `1` warnings only, `2` errors. `lyra-style list styles`
lists what a directory holds.

## Previewing

```bash
cargo run -p lyra-demo -- fixtures/bilingual.lrc --at 2200 \
    --out preview.png --width 1200 --height 360 --style styles/rosalinda
```

Add `--watch` to write the frame once more whenever the package changes, which is the
fastest way to tune a colour:

```bash
cargo run -p lyra-demo -- fixtures/bilingual.lrc --at 2200 --out preview.png \
    --width 1200 --height 360 --style styles/rosalinda --watch --seconds 600
```

The preview applies the same fields the overlay does, and it prints the same
"not drawn yet" warnings the engine would, so a preview cannot promise more than
the renderer delivers. Two things previews will not show: a gradient inside a
stroke looks the same at 1200 px as at 4K, and a focus that doubles a glyph needs
vertical room. Render at the size you intend to use; a new OBS source is 600 by 300.

## What is not there yet

Stated plainly, because a style author will hit these:

- nothing is shaped or reordered: Arabic, Hebrew and the Indic scripts come out wrong;
- the renderer does not wrap a long line: it draws it smaller to fit between the
  margins, but not below 8 px;
- `parts.bottom_line` and `parts.interlude` are parsed and not drawn;
- `layout.max_width_pct`, `layout.overflow`, `layout.fade_range_px`,
  `text.letter_spacing_px` and `panel.padding` are parsed and not applied;
- decorations do not animate (the `animation` field is ignored), and
  `effects.line_in` accepts only `fade` and `fade-slide`.
