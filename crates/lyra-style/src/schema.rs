//! The keys a package may have, and what each of them holds.
//!
//! Parsing takes what it understands and goes on with the defaults for the rest, so
//! a typo never costs a package its look. It would cost the author an evening,
//! though: this is what tells them.

use serde_json::{Map, Value};

use crate::{color, number};

pub(crate) type Key = (&'static str, Kind);

pub(crate) enum Kind {
    Number,
    Whole,
    Flag,
    Text,
    /// `#RRGGBB` or `#RRGGBBAA`.
    Colour,
    /// One colour, or a list of them.
    Colours,
    /// A list of exactly two.
    Pair(&'static Kind),
    Section(&'static [Key]),
    /// `true`, `false` or a section.
    FlagOr(&'static [Key]),
    /// A list of sections.
    List(&'static [Key]),
    /// A key the renderer ignores, and the warning it earns.
    Unused(&'static str),
}

use Kind::{Colour, Colours, Flag, FlagOr, List, Number, Pair, Section, Text, Unused, Whole};

const EDGE: &[Key] = &[("px", Number), ("color", Colour)];
const PART: &[Key] = &[("size_pct", Number), ("opacity", Number)];

const EFFECTS: &[Key] = &[
    (
        "emphasis",
        Section(&[
            ("kind", Text),
            ("scale", Number),
            ("neighbour_scale", Number),
            ("neighbour_opacity", Number),
        ]),
    ),
    (
        "interlude",
        Section(&[("kind", Text), ("count", Whole), ("period_ms", Whole)]),
    ),
    (
        "line_in",
        Section(&[("kind", Text), ("ms", Whole), ("from_px", Number)]),
    ),
    ("line_out", Section(&[("kind", Text), ("ms", Whole)])),
    (
        "emit",
        Section(&[
            ("sprite", Text),
            ("trigger", Text),
            ("count", Whole),
            ("lifetime_ms", Pair(&Whole)),
            ("velocity_px_s", Pair(&Pair(&Number))),
            ("gravity_px_s2", Number),
            ("size_px", Pair(&Number)),
            ("opacity", Number),
        ]),
    ),
];

pub(crate) const PACKAGE: &[Key] = &[
    ("version", Whole),
    ("name", Text),
    (
        "transparent",
        Section(&[
            ("outline", Section(EDGE)),
            ("unsung", Colour),
            ("idle", Colour),
            ("translation", Colour),
        ]),
    ),
    (
        "palette",
        Section(&[
            ("sung", Colours),
            ("unsung", Colour),
            ("idle", Colour),
            ("translation", Colour),
            ("accent", Unused("is not drawn yet")),
        ]),
    ),
    (
        "text",
        Section(&[
            ("family", Text),
            ("fallback_family", Text),
            ("size_px", Number),
            ("bold", Flag),
            ("italic", Flag),
            ("glow", Number),
            ("beat_glow", Number),
            ("gradient", Colours),
            (
                "shadow",
                FlagOr(&[
                    ("dx", Number),
                    ("dy", Number),
                    ("blur", Number),
                    ("color", Colour),
                ]),
            ),
            ("outline", Section(EDGE)),
            ("letter_spacing_px", Unused("is not applied yet")),
        ]),
    ),
    (
        "panel",
        Section(&[
            ("fill", Colour),
            ("radius_px", Number),
            ("border", Section(EDGE)),
            ("padding", Unused("is not applied yet")),
        ]),
    ),
    (
        "layout",
        Section(&[
            ("lines_ahead", Whole),
            ("anchor", Number),
            ("margin_px", Number),
            ("align", Text),
            ("writing_mode", Text),
            (
                "vertical",
                Section(&[
                    ("margin_pct", Number),
                    ("fit_flights", Flag),
                    ("lines_ahead", Whole),
                    ("frame_px", Pair(&Number)),
                ]),
            ),
            ("frame_px", Pair(&Number)),
            ("max_width_pct", Unused("is not applied yet")),
            (
                "overflow",
                Unused("is not applied yet; a long line is drawn smaller to fit"),
            ),
            ("fade_range_px", Unused("is not applied yet")),
        ]),
    ),
    (
        "parts",
        Section(&[
            ("translation", Section(PART)),
            ("romanization", Section(PART)),
            ("interlude", Unused("is not drawn yet")),
            ("bottom_line", Unused("is not drawn yet")),
        ]),
    ),
    (
        "overrides",
        List(&[
            ("line", Whole),
            ("sung", Colour),
            ("unsung", Colour),
            ("size_px", Number),
        ]),
    ),
    (
        "decorations",
        List(&[
            ("image", Text),
            ("anchor", Text),
            ("offset_px", Pair(&Number)),
            ("size_px", Pair(&Number)),
            ("transparent_size_px", Pair(&Number)),
            ("layer", Text),
            ("opacity", Number),
            ("spectrum", Colours),
            (
                "transform",
                Section(&[
                    ("pivot", Pair(&Number)),
                    ("spin_rpm", Number),
                    ("swing_deg", Number),
                    ("float_px", Number),
                    ("period_ms", Whole),
                    ("pulse", Number),
                    (
                        "audio",
                        Section(&[("band", Text), ("scale", Number), ("brightness", Number)]),
                    ),
                ]),
            ),
            (
                "animation",
                Section(&[
                    ("kind", Text),
                    ("travel_px", Pair(&Number)),
                    ("delay_ms", Whole),
                    ("duration_ms", Whole),
                    ("period_ms", Whole),
                ]),
            ),
        ]),
    ),
    ("effects", Section(EFFECTS)),
    (
        "behaviour",
        Unused("is handled by the host, not the renderer"),
    ),
    ("filters", Unused("is not applied yet")),
];

/// Report the keys in `object` that have no effect: unknown keys, values of the
/// wrong kind, and keys the renderer ignores.
pub(crate) fn check(
    object: &Map<String, Value>,
    keys: &[Key],
    place: &str,
    warnings: &mut Vec<String>,
) {
    for (key, value) in object {
        let name = format!("{place}{key}");
        match keys.iter().find(|(known, _)| known == key) {
            // A null value means the key is absent.
            _ if value.is_null() => {}
            Some((_, kind)) => kind.check(value, &name, warnings),
            None => warnings.push(format!("unknown key {name:?}")),
        }
    }
}

impl Kind {
    fn check(&self, value: &Value, name: &str, warnings: &mut Vec<String>) {
        match (self, value) {
            (Unused(what), _) => warnings.push(format!("{name} {what}")),
            (Section(keys) | FlagOr(keys), Value::Object(object)) => {
                check(object, keys, &format!("{name}."), warnings);
            }
            (List(keys), Value::Array(items)) => {
                for (index, item) in items.iter().enumerate() {
                    Section(keys).check(item, &format!("{name}[{index}]"), warnings);
                }
            }
            _ if self.holds(value) => {}
            _ => warnings.push(format!("{name} is not {}", self.called())),
        }
    }

    /// Whether this is such a value, where one look is enough to tell.
    fn holds(&self, value: &Value) -> bool {
        match self {
            Number => number(value).is_some(),
            Whole => value.is_u64(),
            Flag | FlagOr(_) => value.is_boolean(),
            Text => value.is_string(),
            Colour => color(value).is_some(),
            Colours => match value {
                Value::Array(items) => {
                    !items.is_empty() && items.iter().all(|item| Colour.holds(item))
                }
                _ => Colour.holds(value),
            },
            Pair(kind) => match value {
                Value::Array(items) => {
                    items.len() == 2 && items.iter().all(|item| kind.holds(item))
                }
                _ => false,
            },
            Section(_) | List(_) | Unused(_) => false,
        }
    }

    fn called(&self) -> String {
        match self {
            Number => "a number".into(),
            Whole => "a whole number".into(),
            Flag => "true or false".into(),
            Text => "a text".into(),
            Colour => "a colour".into(),
            Colours => "a colour or a list of colours".into(),
            Pair(kind) => format!("a list of two, each {}", kind.called()),
            Section(_) => "an object".into(),
            FlagOr(_) => "true, false or an object".into(),
            List(_) => "a list".into(),
            Unused(_) => "used".into(),
        }
    }
}
