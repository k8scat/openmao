pub mod model;
pub mod paths;
pub mod rpc;
pub mod theme;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use super::theme::{contrast_ratio, parse_hex_rgb, readable_ink_on, SatinRoomColors, MAO_SWATCHES};

    #[test]
    fn satin_rooms_meet_wcag_aa_contrast_floor() {
        let dark = SatinRoomColors::satin_dark();
        let light = SatinRoomColors::satin_light();
        assert!(contrast_ratio(dark.ink_primary, dark.surface_node) >= 12.0);
        assert!(contrast_ratio(dark.primary_ink, dark.primary_fill) >= 14.0);
        assert!(contrast_ratio(light.ink_primary, light.surface_node) >= 12.0);
        assert_eq!(MAO_SWATCHES.len(), 19);
        for (_, hex) in MAO_SWATCHES {
            let rgb = parse_hex_rgb(hex).expect("valid hex swatch");
            let ink = readable_ink_on(rgb);
            assert!(contrast_ratio(rgb, ink) >= 4.5);
        }
    }
}
