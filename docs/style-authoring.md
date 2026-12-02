# Authoring a lyric style

A style package is a folder with a `style.json` and the images it names. You do
not compile anything, and you cannot break the overlay: every field is optional,
an unknown field is a warning rather than a failure, and a package that fails to
parse leaves the built-in look in place.

```text
rosalinda/
  style.json
  vine.png
  rose.png
  petal.png
```

Drop the folder in one of two places and it appears in the OBS source's **Style**
list:

```text
<obs>/plugins/lyra_obs/data/styles/rosalinda/      OBS 33 and later
<obs>/data/obs-plugins/lyra_obs/styles/rosalinda/  OBS 32 and earlier
```

A host program loads it with `lyra_set_style("rosalinda")` instead.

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
| `name` | shown in the Style list and in the validator |
| `palette.sung` | sung colour, or a two-stop gradient |
| `palette.unsung` | colour of the not-yet-sung part; its alpha is the reveal strength |
| `palette.idle` | the following lines |
| `palette.translation` | the translation line |
| `palette.accent` | reserved; not drawn yet |
| `text.family` / `text.fallback_family` | font family names; the fallback is not chained yet |
| `text.size_px` | 8..400 |
| `text.bold` / `text.italic` | weight of the face |
| `text.shadow` | `true`, `false`, or `{dx, dy, blur, color}` |
| `text.outline` | `{px, color}` — a stroke around the glyphs |
| `text.gradient` | two stops; wins over `palette.sung` |
| `text.glow` | `0.0..=1.0` halo strength |
| `text.letter_spacing_px` | parsed, not applied yet |
| `panel.fill` | panel colour; omit for no panel |
| `panel.radius_px` | corner radius, half the shorter side at most |
| `panel.border` | `{px, color}` |
| `panel.padding` | parsed, not applied yet |
| `layout.anchor` | vertical anchor, `0.0` top to `1.0` bottom |
| `layout.margin_px` | horizontal margin |
| `layout.lines_ahead` | how many following lines to preview (`0..=8`) |
| `layout.align` | `left`, `center` or `right` |
| `layout.max_width_pct` / `layout.overflow` | parsed, not applied yet |
| `parts.translation.size_pct` | translation size as a percentage of the text |
| `parts.romanization` / `interlude` / `bottom_line` | parsed, not drawn yet |
| `decorations` | sprites; see below |
| `effects.emphasis` | `{kind: "travelling", scale, neighbour_scale, neighbour_opacity}` |
| `effects.interlude` | `{kind: "dots", count, period_ms}` |
| `effects.emit` | particles; see below |
| `effects.line_in` / `line_out` | parsed, not drawn yet |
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

`anchor` is a box — `frame`, `panel`, `line`, `block` — and a compass point:
`top-left`, `top`, `top-right`, `left`, `center`, `right`, `bottom-left`,
`bottom`, `bottom-right`. The sprite hangs from that point, so a rose pinned to
`panel.top-left` stays on the corner at 720p and at 4K.

`size_px` is in pixels; leave it out (`[0, 0]`) to draw the image at its own size.
`layer` is `under-text` or `over-text`.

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
gives the same picture. The plan's floor table is worth following — fewer than
about twenty particles at under a third opacity disappears on real footage.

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
- **warnings** for a field this build parses but does not draw, an oversized
  sprite, and an emit count above 512.

Exit code `0` is clean, `1` warnings only, `2` errors. `lyra-style list styles`
lists what a directory holds.

## Previewing

```bash
cargo run -p lyra-demo -- fixtures/bilingual.lrc --at 2200 \
    --out preview.png --width 1200 --height 360 --style styles/rosalinda/style.json
```

Add `--watch` to re-render whenever the package changes, which is the fastest way
to tune a colour:

```bash
cargo run -p lyra-demo -- fixtures/bilingual.lrc --at 2200 --out preview.png \
    --width 1200 --height 360 --style styles/rosalinda/style.json --watch --seconds 600
```

The preview applies the same fields the overlay does, and it prints the same
"not drawn yet" warnings the engine would, so a preview cannot promise more than
the renderer delivers. Two things previews will not show: a gradient inside a
stroke looks the same at 1200 px as at 4K, and a focus that doubles a glyph needs
vertical room — render at the height you intend to use.

## What is not there yet

Stated plainly, because a style author will hit these:

- no font fallback chain, so a Latin-only family leaves CJK translations blank;
- `parts.bottom_line` and `parts.interlude` are parsed and not drawn;
- `layout.max_width_pct`, `layout.overflow`, `layout.fade_range_px`,
  `text.letter_spacing_px` and `panel.padding` are parsed and not applied;
- decorations do not animate (the `animation` field is ignored), and
  `effects.line_in` accepts only `fade` and `fade-slide`.
