//! OBS colour values, which are stored as `0xBBGGRR`.
//!
//! The property widget, the settings data and this conversion all agree on that
//! order, while `lyra_scene::Color` is RGB. Reading a colour without swapping
//! gives a plausible but wrong hue, so the conversion lives in one place.

use lyra_scene::Color;

pub(crate) fn to_bgr(color: Color) -> i64 {
    let byte = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as i64;
    byte(color.r) | (byte(color.g) << 8) | (byte(color.b) << 16)
}

pub(crate) fn from_bgr(value: i64) -> Color {
    let raw = value as u32;
    Color::rgb(
        (raw & 0xFF) as f32 / 255.0,
        ((raw >> 8) & 0xFF) as f32 / 255.0,
        ((raw >> 16) & 0xFF) as f32 / 255.0,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_blue_green_red_pairs() {
        // 0x00FF00 is pure green in this order, not blue.
        let green = from_bgr(0x00_FF00);
        assert!((green.r - 0.0).abs() < 1e-6);
        assert!((green.g - 1.0).abs() < 1e-6);
        assert!((green.b - 0.0).abs() < 1e-6);

        // 0x0000FF is red.
        let red = from_bgr(0x00_00FF);
        assert!((red.r - 1.0).abs() < 1e-6);
        assert!((red.b - 0.0).abs() < 1e-6);
    }

    #[test]
    fn a_negative_value_does_not_panic() {
        let colour = from_bgr(-1);
        assert!((colour.r - 1.0).abs() < 1e-6, "all bits set reads as white");
    }
}
