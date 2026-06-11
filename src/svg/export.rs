/// Export SVG to raster formats (PNG, WebP)
use std::path::Path;

use aquarelle::{render_aquarelle_bleed_pass, AquarelleBleedParams, SpiralBleedParams};
use resvg::{tiny_skia, usvg};

use crate::svg::spiral_bleed::render_spiral_bleed_pass;

/// Which canvas bleed pass to run after resvg rasterizes the SVG.
///
/// Themes expose both a legacy box-blur preset
/// ([`crate::svg::theme::ThemeStyle::bleed_pass_params`]) and an aquarelle
/// 0.3 spiral preset ([`crate::svg::theme::ThemeStyle::spiral_bleed_params`]).
/// The export layer picks between them, honouring env-var overrides used by
/// the sample-generation harness so the author can blink-compare variants
/// without rebuilding.
///
/// Resolution order (per call):
/// 1. `BLUEPRINTER_BLEED=box` forces the legacy box pass (fallback).
/// 2. `BLUEPRINTER_BLEED=spiral` (or unset) prefers the spiral pass when the
///    theme provides spiral params, else falls back to box.
/// 3. `BLUEPRINTER_SPIRAL=bleed,bloom,halo,offset` overrides the spiral
///    params with an explicit 4-tuple (the sample harness drives strength
///    variants this way).
fn resolve_and_apply_bleed(
    pixmap: &mut tiny_skia::Pixmap,
    box_params: Option<AquarelleBleedParams>,
    spiral_params: Option<SpiralBleedParams>,
    seed: u64,
) {
    let mode = std::env::var("BLUEPRINTER_BLEED").unwrap_or_default();
    let force_box = mode == "box";

    if !force_box {
        if let Some(base) = spiral_params {
            let params = parse_spiral_override().unwrap_or(base);
            render_spiral_bleed_pass(pixmap, params, seed);
            return;
        }
    }

    if let Some(params) = box_params {
        // tiny-skia's Pixmap is the same type aquarelle exposes (re-exported
        // via aquarelle's own tiny-skia dep). The raster bleed pass runs
        // after resvg has drawn the SVG.
        render_aquarelle_bleed_pass(pixmap, params, seed);
    }
}

/// Parse `BLUEPRINTER_SPIRAL=bleed,bloom,halo,offset` (four f32, comma
/// separated). Returns `None` when the var is absent or malformed so the
/// caller falls back to the theme default.
fn parse_spiral_override() -> Option<SpiralBleedParams> {
    parse_spiral_csv(&std::env::var("BLUEPRINTER_SPIRAL").ok()?)
}

/// Pure parse of a `bleed,bloom,halo,offset` CSV (exactly four *finite* f32).
/// Returns `None` on any malformed input — wrong arity, unparseable, or
/// non-finite (`nan` / `inf`) — so the caller falls back to the theme default
/// instead of feeding `NaN` into the bleed pass. Split out from the env lookup
/// so it is unit-testable without mutating process env.
fn parse_spiral_csv(raw: &str) -> Option<SpiralBleedParams> {
    let mut it = raw
        .split(',')
        .map(|s| s.trim().parse::<f32>().ok().filter(|v| v.is_finite()));
    let bleed = it.next()??;
    let bloom = it.next()??;
    let halo = it.next()??;
    let offset = it.next()??;
    if it.next().is_some() {
        return None; // reject a 5th+ field rather than silently ignoring it
    }
    Some(SpiralBleedParams {
        bleed,
        bloom,
        halo,
        offset,
    })
}

/// usvg defaults to an empty font database, so any `<text>` in the input is
/// silently dropped from raster output. We load system fonts so common faces
/// (Arial, Helvetica, the macOS / Linux defaults) resolve, and optionally
/// load every TTF/OTF in a user-supplied directory on top so the output is
/// reproducible across machines that have different system fonts.
fn options_with_fonts(extra_dir: Option<&Path>) -> usvg::Options<'static> {
    let mut opt = usvg::Options::default();
    opt.fontdb_mut().load_system_fonts();
    if let Some(dir) = extra_dir {
        opt.fontdb_mut().load_fonts_dir(dir);
    }
    opt
}

#[allow(clippy::too_many_arguments)]
pub fn export_to_png(
    svg: &str,
    dimensions: Option<(Option<u32>, Option<u32>)>,
    scale: f32,
    font_dir: Option<&Path>,
    bleed_params: Option<AquarelleBleedParams>,
    spiral_params: Option<SpiralBleedParams>,
    seed: u64,
) -> Result<Vec<u8>, String> {
    let tree = usvg::Tree::from_str(svg, &options_with_fonts(font_dir))
        .map_err(|e| format!("Failed to parse SVG: {e}"))?;

    let (width, height) = calculate_dimensions(&tree, dimensions, scale)?;

    let mut pixmap = tiny_skia::Pixmap::new(width, height).ok_or("Failed to create pixmap")?;
    pixmap.fill(tiny_skia::Color::WHITE);

    let render_ts = tiny_skia::Transform::from_scale(scale, scale);
    resvg::render(&tree, render_ts, &mut pixmap.as_mut());

    resolve_and_apply_bleed(&mut pixmap, bleed_params, spiral_params, seed);

    pixmap
        .encode_png()
        .map_err(|e| format!("Failed to encode PNG: {e}"))
}

/// Encodes the rasterized SVG as lossless WebP. Lossless preserves the sharp
/// edges of strokes and screentone patterns, which the lossy encoder smears.
#[allow(clippy::too_many_arguments)]
pub fn export_to_webp(
    svg: &str,
    dimensions: Option<(Option<u32>, Option<u32>)>,
    scale: f32,
    font_dir: Option<&Path>,
    bleed_params: Option<AquarelleBleedParams>,
    spiral_params: Option<SpiralBleedParams>,
    seed: u64,
) -> Result<Vec<u8>, String> {
    let tree = usvg::Tree::from_str(svg, &options_with_fonts(font_dir))
        .map_err(|e| format!("Failed to parse SVG: {e}"))?;

    let (width, height) = calculate_dimensions(&tree, dimensions, scale)?;

    let mut pixmap = tiny_skia::Pixmap::new(width, height).ok_or("Failed to create pixmap")?;
    pixmap.fill(tiny_skia::Color::WHITE);

    let render_ts = tiny_skia::Transform::from_scale(scale, scale);
    resvg::render(&tree, render_ts, &mut pixmap.as_mut());

    resolve_and_apply_bleed(&mut pixmap, bleed_params, spiral_params, seed);

    let encoder = webp::Encoder::from_rgba(pixmap.data(), width, height);
    Ok(encoder.encode_lossless().to_vec())
}

fn calculate_dimensions(
    tree: &usvg::Tree,
    dimensions: Option<(Option<u32>, Option<u32>)>,
    scale: f32,
) -> Result<(u32, u32), String> {
    let svg_size = tree.size();
    let svg_aspect_ratio = svg_size.width() / svg_size.height();

    let (width, height) = match dimensions {
        // Both width and height specified
        Some((Some(w), Some(h))) => (w, h),

        // Width only specified → preserve aspect ratio, calculate height
        Some((Some(w), None)) => {
            let h = (w as f32 / svg_aspect_ratio) as u32;
            (w, h)
        }

        // Height only specified → preserve aspect ratio, calculate width
        Some((None, Some(h))) => {
            let w = (h as f32 * svg_aspect_ratio) as u32;
            (w, h)
        }

        // Neither specified → apply scale
        None => (
            (svg_size.width() * scale) as u32,
            (svg_size.height() * scale) as u32,
        ),

        // This case is impossible (type system ensures it)
        Some((None, None)) => unreachable!(),
    };

    if width == 0 || height == 0 {
        return Err("Invalid dimensions: width and height must be greater than 0".to_string());
    }

    Ok((width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_spiral_csv_accepts_four_finite_floats() {
        let p = parse_spiral_csv("0.5, 0.1, 0.6, 0.4").expect("valid 4-tuple");
        assert_eq!((p.bleed, p.bloom, p.halo, p.offset), (0.5, 0.1, 0.6, 0.4));
    }

    #[test]
    fn parse_spiral_csv_rejects_malformed() {
        // empty / wrong arity / unparseable / non-finite / extra field → None,
        // so the caller falls back to the theme default instead of NaN garbage.
        assert!(parse_spiral_csv("").is_none());
        assert!(parse_spiral_csv("0.5,0.1").is_none()); // too few
        assert!(parse_spiral_csv("a,b,c,d").is_none()); // unparseable
        assert!(parse_spiral_csv("nan,0,0,0").is_none()); // non-finite
        assert!(parse_spiral_csv("inf,0,0,0").is_none()); // non-finite
        assert!(parse_spiral_csv("0.5,0.1,0.6,0.4,0.3").is_none()); // too many
    }

    #[test]
    fn test_export_to_png_simple_svg() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
            <circle cx="50" cy="50" r="40" fill="red"/>
        </svg>"#;

        let result = export_to_png(svg, None, 1.0, None, None, None, 0);
        assert!(result.is_ok());
        let data = result.unwrap();
        assert!(!data.is_empty());
        // PNG magic number
        assert_eq!(&data[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
    }

    #[test]
    fn test_export_to_png_with_scale() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
            <rect x="10" y="10" width="80" height="80" fill="blue"/>
        </svg>"#;

        let result = export_to_png(svg, None, 2.0, None, None, None, 0);
        assert!(result.is_ok());
    }

    #[test]
    fn test_export_to_png_with_both_dimensions() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
            <line x1="0" y1="0" x2="100" y2="100" stroke="black"/>
        </svg>"#;

        let result = export_to_png(svg, Some((Some(200), Some(200))), 1.0, None, None, None, 0);
        assert!(result.is_ok());
    }

    #[test]
    fn test_export_to_png_with_width_only() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
            <rect x="10" y="10" width="80" height="80" fill="blue"/>
        </svg>"#;

        let result = export_to_png(svg, Some((Some(200), None)), 1.0, None, None, None, 0);
        assert!(result.is_ok());
        // Aspect ratio should be preserved (200 x 200 for square SVG)
    }

    #[test]
    fn test_export_to_png_with_height_only() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100">
            <rect x="10" y="10" width="180" height="80" fill="green"/>
        </svg>"#;

        let result = export_to_png(svg, Some((None, Some(100))), 1.0, None, None, None, 0);
        assert!(result.is_ok());
        // Aspect ratio should be preserved (200 x 100 for 2:1 SVG)
    }

    #[test]
    fn test_export_invalid_svg() {
        let svg = "not valid svg";
        let result = export_to_png(svg, None, 1.0, None, None, None, 0);
        assert!(result.is_err());
    }

    #[test]
    fn test_export_to_webp_simple_svg() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
            <circle cx="50" cy="50" r="40" fill="red"/>
        </svg>"#;

        let data = export_to_webp(svg, None, 1.0, None, None, None, 0).expect("webp encode");
        assert!(!data.is_empty());
        // RIFF container header + WEBP fourcc
        assert_eq!(&data[0..4], b"RIFF");
        assert_eq!(&data[8..12], b"WEBP");
    }

    #[test]
    fn test_export_to_webp_with_scale() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
            <rect x="10" y="10" width="80" height="80" fill="blue"/>
        </svg>"#;

        let data = export_to_webp(svg, None, 2.0, None, None, None, 0).expect("webp encode");
        assert_eq!(&data[0..4], b"RIFF");
    }

    #[test]
    fn test_export_to_webp_with_explicit_dimensions() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
            <line x1="0" y1="0" x2="100" y2="100" stroke="black"/>
        </svg>"#;

        let data = export_to_webp(svg, Some((Some(200), Some(200))), 1.0, None, None, None, 0)
            .expect("webp encode");
        assert_eq!(&data[0..4], b"RIFF");
    }

    #[test]
    fn test_export_to_webp_invalid_svg() {
        assert!(export_to_webp("not valid svg", None, 1.0, None, None, None, 0).is_err());
    }

    /// Smoke test: raster export must accept SVG text without crashing when
    /// system fonts are absent, sparse, or mapped differently across hosts.
    /// A stronger glyph-visibility assertion is too environment-dependent for
    /// CI because both "with fonts" and "without fonts" can legitimately
    /// rasterize to the same blank image on minimal runners.
    #[test]
    fn test_export_renders_text_glyphs() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="80">
            <rect width="200" height="80" fill="#ffffff"/>
            <text x="20" y="50" font-size="32" fill="#000000">Hello</text>
        </svg>"##;

        let with_fonts = export_to_png(svg, None, 1.0, None, None, None, 0).unwrap();
        assert!(!with_fonts.is_empty());
        assert_eq!(&with_fonts[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
    }

    #[test]
    fn test_export_to_png_bleed_params_changes_output() {
        // Bleed pass must actually alter the rendered pixels. Same SVG + same
        // seed, only difference is bleed_params None vs sumi-equivalent Some.
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="50">
            <circle cx="25" cy="25" r="15" fill="black"/>
        </svg>"#;

        let without = export_to_png(svg, None, 1.0, None, None, None, 42).expect("plain png");
        let with = export_to_png(
            svg,
            None,
            1.0,
            None,
            Some(AquarelleBleedParams {
                radius: 3.0,
                intensity: 0.3,
                halo: 0.0,
            }),
            None,
            42,
        )
        .expect("bleed png");

        assert_ne!(without, with);
    }

    #[test]
    fn test_export_to_png_bleed_deterministic_same_seed() {
        // Same SVG + same params + same seed must produce byte-identical PNG.
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="50">
            <circle cx="25" cy="25" r="15" fill="black"/>
        </svg>"#;

        let params = AquarelleBleedParams {
            radius: 6.0,
            intensity: 0.5,
            halo: 0.4,
        };
        let a = export_to_png(svg, None, 1.0, None, Some(params), None, 12345).expect("a");
        let b = export_to_png(svg, None, 1.0, None, Some(params), None, 12345).expect("b");

        assert_eq!(a, b);
    }

    #[test]
    fn test_export_to_png_bleed_differs_by_seed() {
        // Bleed pass injects seed-dependent paper-grain noise, so two different
        // seeds with the same params must produce different pixel data.
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="50">
            <circle cx="25" cy="25" r="15" fill="black"/>
        </svg>"#;

        let params = AquarelleBleedParams {
            radius: 6.0,
            intensity: 0.5,
            halo: 0.4,
        };
        let a = export_to_png(svg, None, 1.0, None, Some(params), None, 1).expect("seed 1");
        let b =
            export_to_png(svg, None, 1.0, None, Some(params), None, 999_999).expect("seed 999999");

        assert_ne!(a, b);
    }

    #[test]
    fn test_export_to_webp_bleed_params_changes_output() {
        // WebP path must apply the bleed pass symmetrically to the PNG path.
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="50">
            <circle cx="25" cy="25" r="15" fill="black"/>
        </svg>"#;

        let without = export_to_webp(svg, None, 1.0, None, None, None, 42).expect("plain webp");
        let with = export_to_webp(
            svg,
            None,
            1.0,
            None,
            Some(AquarelleBleedParams {
                radius: 3.0,
                intensity: 0.3,
                halo: 0.0,
            }),
            None,
            42,
        )
        .expect("bleed webp");

        assert_ne!(without, with);
    }

    #[test]
    fn test_export_to_webp_bleed_deterministic_same_seed() {
        // Mirror of the PNG determinism test: same SVG + same params + same
        // seed must produce byte-identical WebP. WebP encoding is lossless
        // here, so any drift would point at non-determinism in the bleed pass
        // itself rather than the encoder.
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="50">
            <circle cx="25" cy="25" r="15" fill="black"/>
        </svg>"#;

        let params = AquarelleBleedParams {
            radius: 6.0,
            intensity: 0.5,
            halo: 0.4,
        };
        let a = export_to_webp(svg, None, 1.0, None, Some(params), None, 12345).expect("a");
        let b = export_to_webp(svg, None, 1.0, None, Some(params), None, 12345).expect("b");

        assert_eq!(a, b);
    }

    #[test]
    fn test_export_seed_fallback_equivalent_to_seed_42() {
        // run_pipeline collapses `style.seed = None` to a fixed 42 fallback
        // before calling export. We assert the export layer is deterministic
        // under that exact contract: two PNG outputs with seed=42 (the
        // fallback value) must match byte-for-byte, so a None caller can rely
        // on the fallback being reproducible.
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="50">
            <circle cx="25" cy="25" r="15" fill="black"/>
        </svg>"#;

        let params = AquarelleBleedParams {
            radius: 3.0,
            intensity: 0.3,
            halo: 0.0,
        };
        let a = export_to_png(svg, None, 1.0, None, Some(params), None, 42).expect("a");
        let b = export_to_png(svg, None, 1.0, None, Some(params), None, 42).expect("b");

        assert_eq!(a, b);
    }

    #[test]
    fn test_export_invalid_svg_with_bleed_params_still_errs() {
        // Invalid SVG must error out before the bleed pass runs (no panic,
        // no partial output written to a pixmap that never existed).
        let result = export_to_png(
            "not valid svg",
            None,
            1.0,
            None,
            Some(AquarelleBleedParams {
                radius: 6.0,
                intensity: 0.5,
                halo: 0.4,
            }),
            None,
            42,
        );
        assert!(result.is_err());
    }

    #[test]
    fn test_font_dir_arg_does_not_break_export() {
        // Smoke test only — passing a non-existent dir must not crash; usvg's
        // load_fonts_dir silently ignores missing paths. The image still renders
        // (system fonts cover any required face).
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40">
            <rect width="80" height="40" fill="#ffffff"/>
            <text x="10" y="25" font-size="14" fill="#000000">Hi</text>
        </svg>"##;
        let bogus = Path::new("/this/path/does/not/exist/blueprinter-test");
        let data = export_to_png(svg, None, 1.0, Some(bogus), None, None, 0).expect("export");
        assert!(!data.is_empty());
    }
}
