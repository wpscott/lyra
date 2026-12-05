//! The fonts one renderer draws with: the one it was given, and the ones that
//! stand in for it.
//!
//! No family has every character a playlist needs. Microsoft YaHei, the default,
//! has no Hangul and not even a `♪`; a Latin family has no kanji. What the main
//! font lacks comes from a family Windows ships for that script, read from disk
//! the first time a song needs it.
//!
//! Nothing is shaped, so Arabic and the Indic scripts show their letters one by
//! one. That is readable where a row of boxes is not.

use std::sync::OnceLock;

use ab_glyph::{Font, FontVec, GlyphId};

use crate::FontSource;

/// The stand-ins. Windows 10 and 11 install all of them, whatever the language.
const FAMILIES: [&str; 11] = [
    "Segoe UI",
    "Segoe UI Symbol",
    "Segoe UI Emoji",
    "Microsoft YaHei",
    "Yu Gothic",
    "Malgun Gothic",
    "Leelawadee UI",
    "Nirmala UI",
    "Myanmar Text",
    "Ebrima",
    "SimSun-ExtB",
];

const LATIN: usize = 0;
const SYMBOL: usize = 1;
const EMOJI: usize = 2;
const CHINESE: usize = 3;
const JAPANESE: usize = 4;
const KOREAN: usize = 5;
const THAI: usize = 6;
const INDIC: usize = 7;
const BURMESE: usize = 8;
const ETHIOPIC: usize = 9;
const RARE_HAN: usize = 10;

/// Which stand-ins may have `ch`, best first.
fn stand_ins(ch: char) -> &'static [usize] {
    match ch as u32 {
        // Hangul, its letters and their halfwidth forms.
        0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xAC00..=0xD7FF | 0xFFA0..=0xFFDC => {
            &[KOREAN]
        }
        // Devanagari up to Sinhala.
        0x0900..=0x0DFF => &[INDIC],
        // Thai and Lao; Khmer and its symbols.
        0x0E00..=0x0EFF | 0x1780..=0x17FF | 0x19E0..=0x19FF => &[THAI],
        0x1000..=0x109F => &[BURMESE],
        0x1200..=0x139F | 0x2D30..=0x2DDF => &[ETHIOPIC],
        // Han, kana, CJK punctuation and the fullwidth forms. One family first
        // for all of them, so a Japanese line does not change its face between
        // kana and kanji.
        0x2E80..=0xA4CF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFFEF => {
            &[CHINESE, JAPANESE, KOREAN]
        }
        0x20000..=0x3FFFF => &[JAPANESE, RARE_HAN],
        // One colour is all a lyric has, and the symbol font is made for that.
        0x1F000..=0x1FAFF => &[SYMBOL, EMOJI],
        // Private use: only the font it was written for knows what it means.
        0xE000..=0xF8FF | 0xF0000..=0x10FFFF => &[],
        _ => &[LATIN, SYMBOL, CHINESE, JAPANESE],
    }
}

/// Characters that only steer how others are drawn, and controls.
///
/// They have no shape, and a font without them would draw a box: one for the
/// variation selector after a heart, one for the byte order mark some lyric
/// files carry in the middle.
fn is_invisible(ch: char) -> bool {
    matches!(ch as u32,
        0x00AD
        | 0x034F
        | 0x061C
        | 0x180B..=0x180E
        | 0x200B..=0x200F
        | 0x2028..=0x202E
        | 0x2060..=0x206F
        | 0xFE00..=0xFE0F
        | 0xFEFF
        | 0xE0000..=0xE0FFF
    ) || (ch.is_control() && !ch.is_whitespace())
}

/// A font read from its file.
pub(crate) struct Loaded {
    pub font: FontVec,
    /// The caller asked for bold and this face has none, so the renderer thickens
    /// its strokes.
    pub embolden: bool,
}

/// One character in the font that has it.
pub(crate) struct Face<'a> {
    pub font: &'a FontVec,
    pub id: GlyphId,
    /// What to multiply a text size by for this font.
    ///
    /// `ab_glyph` sizes a font by the height of its line, and that differs: Yu
    /// Gothic at the size of Microsoft YaHei would draw its characters a fifth
    /// larger. With this factor both have the same em.
    pub scale: f32,
    /// Draw it bolder than the font does: see [`Loaded::embolden`].
    pub embolden: bool,
}

/// The main font and its stand-ins.
pub(crate) struct Faces {
    main: Loaded,
    source: FontSource,
    /// The family the caller wants before the built-in ones.
    wanted: OnceLock<Option<Loaded>>,
    families: [OnceLock<Option<Loaded>>; FAMILIES.len()],
}

impl Faces {
    pub(crate) fn load(source: &FontSource) -> Result<Self, String> {
        Ok(Self {
            main: source.load()?,
            source: source.clone(),
            wanted: OnceLock::new(),
            families: std::array::from_fn(|_| OnceLock::new()),
        })
    }

    /// The font that decides the baseline and the height of a line.
    pub(crate) fn main(&self) -> &FontVec {
        &self.main.font
    }

    /// Where `ch` is drawn from, or `None` when there is nothing to draw and no
    /// room to leave.
    pub(crate) fn face_for(&self, ch: char) -> Option<Face<'_>> {
        if is_invisible(ch) {
            return None;
        }
        let of_main = |id: GlyphId| {
            Some(Face {
                font: &self.main.font,
                id,
                scale: 1.0,
                embolden: self.main.embolden,
            })
        };
        let id = self.main.font.glyph_id(ch);
        if id.0 != 0 {
            return of_main(id);
        }
        let wanted = self.source.fallback.iter().map(|family| {
            let slot = &self.wanted;
            (slot, family.as_str())
        });
        let shipped = stand_ins(ch)
            .iter()
            .map(|index| (&self.families[*index], FAMILIES[*index]));
        for (slot, family) in wanted.chain(shipped) {
            let Some(loaded) = slot.get_or_init(|| self.stand_in(family)).as_ref() else {
                continue;
            };
            let font = &loaded.font;
            let id = font.glyph_id(ch);
            if id.0 != 0 {
                let scale = line_per_em(font) / line_per_em(&self.main.font);
                let embolden = loaded.embolden;
                return Some(Face {
                    font,
                    id,
                    scale,
                    embolden,
                });
            }
        }
        // Nobody has it. A space is still a space; for the rest the box the main
        // font draws says that something is missing.
        if ch.is_whitespace() {
            return of_main(self.main.font.glyph_id(' '));
        }
        of_main(id)
    }

    /// Load a family in the style of the main font. `None` when it is not
    /// installed, and for the main font itself, which has been asked already.
    fn stand_in(&self, family: &str) -> Option<Loaded> {
        let source = FontSource::styled(family, self.source.bold, self.source.italic)?;
        if source.is_same_face(&self.source) {
            return None;
        }
        source.load().ok()
    }
}

/// Height of a line as a multiple of the em; `1.0` for a font that does not say.
fn line_per_em(font: &FontVec) -> f32 {
    let units = font.units_per_em().unwrap_or(0.0);
    let ratio = font.height_unscaled() / units;
    if ratio.is_finite() && ratio > 0.0 {
        ratio
    } else {
        1.0
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::{rasterise, FontMetrics, GlyphMask};
    use ab_glyph::{PxScale, ScaleFont};
    use lyra_scene::TextMetrics;
    use std::sync::Arc;

    /// A family, or `None` on a machine that lacks it.
    fn faces(family: &str, bold: bool) -> Option<Faces> {
        let source = FontSource::styled(family, bold, false);
        if source.is_none() {
            eprintln!("{family} is not installed, skipping");
        }
        Faces::load(&source?).ok()
    }

    fn mask(faces: &Faces, ch: char, size_px: f32) -> Option<Vec<u8>> {
        rasterise(faces, ch, size_px).map(|mask: GlyphMask| mask.coverage)
    }

    /// The same character drawn by its own family, at the same em.
    fn alone(family: &str, ch: char, main: &Faces, size_px: f32) -> Option<Vec<u8>> {
        let own = faces(family, main.source.bold)?;
        assert_ne!(own.main().glyph_id(ch).0, 0, "{family} has {ch}");
        let size = size_px * line_per_em(own.main()) / line_per_em(main.main());
        mask(&own, ch, size)
    }

    #[test]
    fn a_missing_character_comes_from_the_family_that_has_it() {
        for (main, samples) in [
            (
                "Microsoft YaHei",
                &[
                    ('안', "Malgun Gothic"),
                    ('ㅋ', "Malgun Gothic"),
                    ('♪', "Segoe UI Symbol"),
                    ('❤', "Segoe UI Symbol"),
                    ('ạ', "Segoe UI"),
                    ('ש', "Segoe UI"),
                    ('م', "Segoe UI"),
                    ('ส', "Leelawadee UI"),
                    ('ន', "Leelawadee UI"),
                    ('न', "Nirmala UI"),
                    ('အ', "Myanmar Text"),
                    ('አ', "Ebrima"),
                    ('𠮷', "Yu Gothic"),
                    ('😀', "Segoe UI Symbol"),
                    ('🥰', "Segoe UI Emoji"),
                ][..],
            ),
            (
                "Arial",
                &[
                    ('漢', "Microsoft YaHei"),
                    ('あ', "Microsoft YaHei"),
                    ('。', "Microsoft YaHei"),
                    ('한', "Malgun Gothic"),
                ][..],
            ),
        ] {
            let Some(main) = faces(main, false) else {
                continue;
            };
            let missing = mask(&main, '\u{E000}', 40.0);
            for (ch, family) in samples {
                assert_eq!(main.main().glyph_id(*ch).0, 0, "{ch} is missing");
                let Some(expected) = alone(family, *ch, &main, 40.0) else {
                    continue;
                };
                let drawn = mask(&main, *ch, 40.0);
                assert_ne!(drawn, missing, "{ch} is a box");
                assert!(drawn == Some(expected), "{ch} is drawn with {family}");
            }
        }
    }

    #[test]
    fn a_character_the_font_has_never_leaves_it() {
        let Some(main) = faces("Yu Gothic", false) else {
            return;
        };
        for ch in ['あ', '漢', 'a', '♪', ' '] {
            let face = main.face_for(ch).expect("it is drawn");
            assert!(std::ptr::eq(face.font, main.main()), "{ch}");
            assert_eq!(face.scale, 1.0, "{ch}");
        }
        let loaded = main.families.iter().filter(|slot| slot.get().is_some());
        assert_eq!(loaded.count(), 0, "no other font was read");
    }

    #[test]
    fn a_stand_in_has_the_size_of_the_text_around_it() {
        // Arial and Yu Gothic have line heights of 1.12 and 1.10 em, Microsoft
        // YaHei one of 1.32. A kanji is one em wide in all of them.
        let Some(main) = faces("Arial", false) else {
            return;
        };
        let em = 100.0 / line_per_em(main.main());
        let metrics = FontMetrics {
            faces: Arc::new(main),
        };
        for ch in ['漢', 'あ', '們'] {
            let advance = metrics.advance_px(ch, 100.0);
            assert!((advance - em).abs() < em * 0.01, "{ch}: {advance} for {em}");
        }
    }

    #[test]
    fn a_bold_font_gets_bold_stand_ins() {
        let ink = |faces: &Faces, ch: char| -> u64 {
            let mask = mask(faces, ch, 60.0).expect("it is drawn");
            mask.iter().map(|value| u64::from(*value)).sum()
        };
        let (Some(regular), Some(bold)) = (faces("Arial", false), faces("Arial", true)) else {
            return;
        };
        // Microsoft YaHei has a file per weight, Nirmala UI one file for all.
        for ch in ['漢', '한', 'न'] {
            let (regular, bold) = (ink(&regular, ch), ink(&bold, ch));
            assert!(bold * 10 > regular * 11, "{ch}: {bold} against {regular}");
        }
    }

    #[test]
    fn a_family_without_a_bold_face_is_drawn_bold_all_the_same() {
        let ink = |faces: &Faces| -> u64 {
            let mask = mask(faces, '漢', 60.0).expect("it is drawn");
            mask.iter().map(|value| u64::from(*value)).sum()
        };
        let advance = |faces: Faces| {
            let metrics = FontMetrics {
                faces: Arc::new(faces),
            };
            metrics.advance_px('漢', 60.0)
        };
        // SimHei and KaiTi ship one face each.
        for family in ["SimHei", "KaiTi"] {
            let (Some(regular), Some(bold)) = (faces(family, false), faces(family, true)) else {
                continue;
            };
            assert!(!regular.main.embolden, "{family} as it is");
            assert!(bold.main.embolden, "{family} has no bold face");
            let (thin, thick) = (ink(&regular), ink(&bold));
            assert!(thick * 10 > thin * 11, "{family}: {thick} against {thin}");
            // The strokes reach 1.25 px further at 60 px, and so does the pen.
            let (narrow, wide) = (advance(regular), advance(bold));
            assert!(
                (wide - narrow - 1.25).abs() < 0.01,
                "{family}: {wide} against {narrow}"
            );
        }
    }

    #[test]
    fn a_bold_face_is_not_thickened_again() {
        for family in ["Arial", "Microsoft YaHei"] {
            let Some(bold) = faces(family, true) else {
                continue;
            };
            assert!(!bold.main.embolden, "{family} has a bold face");
            let file = FontSource {
                bold: false,
                ..bold.source.clone()
            };
            let file = Faces::load(&file).expect("the same file");
            assert!(mask(&bold, 'a', 60.0) == mask(&file, 'a', 60.0), "{family}");
        }
    }

    #[test]
    fn the_wanted_family_is_asked_first() {
        let Some(source) = FontSource::named("Arial") else {
            return;
        };
        let with = |family: &str| {
            let source = source.clone().with_fallback(Some(family));
            Faces::load(&source).expect("Arial loads")
        };
        let plain = Faces::load(&source).expect("Arial loads");
        let Some(gothic) = alone("Yu Gothic", '漢', &plain, 40.0) else {
            return;
        };
        assert!(mask(&plain, '漢', 40.0) != Some(gothic.clone()));
        assert!(mask(&with("Yu Gothic"), '漢', 40.0) == Some(gothic));
        // It lacks this one, or is not installed at all: the others still help.
        let hangul = mask(&plain, '한', 40.0);
        assert!(mask(&with("Yu Gothic"), '한', 40.0) == hangul);
        assert!(mask(&with("Definitely Not A Font 12345"), '한', 40.0) == hangul);
    }

    #[test]
    fn steering_characters_take_no_room_and_draw_nothing() {
        let Some(main) = faces("Microsoft YaHei", false) else {
            return;
        };
        let metrics = FontMetrics {
            faces: Arc::new(main),
        };
        for ch in [
            '\u{AD}',
            '\u{200B}',
            '\u{200D}',
            '\u{202E}',
            '\u{2060}',
            '\u{FE0F}',
            '\u{FEFF}',
            '\u{E0020}',
            '\u{0}',
            '\u{7}',
            '\u{1B}',
        ] {
            assert_eq!(metrics.advance_px(ch, 50.0), 0.0, "{ch:?}");
            assert!(mask(&metrics.faces, ch, 50.0).is_none(), "{ch:?}");
        }
        // A combining mark sits on the letter before it.
        if FontSource::named("Leelawadee UI").is_some() {
            assert_eq!(metrics.advance_px('\u{E34}', 50.0), 0.0);
            assert!(mask(&metrics.faces, '\u{E34}', 50.0).is_some());
        }
    }

    #[test]
    fn a_space_is_never_a_box() {
        for family in ["Microsoft YaHei", "Arial"] {
            let Some(main) = faces(family, false) else {
                continue;
            };
            let metrics = FontMetrics {
                faces: Arc::new(main),
            };
            for ch in [
                ' ', '\t', '\u{A0}', '\u{1680}', '\u{2003}', '\u{2009}', '\u{202F}', '\u{205F}',
                '\u{3000}',
            ] {
                assert!(
                    mask(&metrics.faces, ch, 50.0).is_none(),
                    "{ch:?} in {family}"
                );
                assert!(metrics.advance_px(ch, 50.0) > 0.0, "{ch:?} in {family}");
            }
            // Some that no font has are among these.
            for ch in ('\0'..='\u{3000}').filter(|ch| ch.is_whitespace()) {
                let face = metrics.faces.face_for(ch);
                assert!(
                    face.map_or(true, |face| face.id.0 != 0),
                    "{ch:?} in {family}"
                );
            }
        }
    }

    #[test]
    fn a_character_nobody_has_is_a_box() {
        let Some(main) = faces("Microsoft YaHei", false) else {
            return;
        };
        // Private use, and a code point that is not assigned.
        for ch in ['\u{E123}', '\u{F0001}', '\u{0378}'] {
            let face = main.face_for(ch).expect("a box is drawn");
            assert_eq!(face.id.0, 0, "{ch:?}");
            assert!(std::ptr::eq(face.font, main.main()), "{ch:?}");
            assert!(mask(&main, ch, 50.0).is_some(), "{ch:?}");
        }
        // It takes the room the font gives it.
        let own = main.main().as_scaled(PxScale::from(50.0));
        let own = own.h_advance(GlyphId(0));
        assert!(own > 0.0 && (own - 25.0).abs() > 1.0, "{own}");
        let faces = Arc::new(main);
        let metrics = FontMetrics { faces };
        assert_eq!(metrics.advance_px('\u{E123}', 50.0), own);
    }
}
