//! Canvas-level spiral bleed pass (aquarelle 0.3 "螺旋にじみ").
//!
//! blueprinter rasterizes the whole SVG into a single [`Pixmap`] via resvg
//! (see [`crate::svg::export`]); there is no per-element access, so the bleed
//! is applied at the whole-canvas level — exactly like the existing box pass
//! [`aquarelle::render_aquarelle_bleed_pass`], but using aquarelle 0.3's
//! golden-angle spiral sampler instead of a 3-pass box blur.
//!
//! Why spiral instead of box? The box pass is a separable Gaussian
//! approximation: it spreads ink uniformly in a square neighborhood, which
//! reads as a flat photographic blur. The spiral pass averages over a
//! 48-tap golden-angle disk (`aquarelle::AQUA_BLUR_TAPS`) whose tap angles
//! rotate per-pixel by a hash, so the spread is organic and slightly noisy
//! at the edges — the "ink wicking into paper fibres" look. On top of that
//! we run [`aquarelle::aqua_character_cpu`] for the watercolor *character*:
//! `halo` boosts saturation where coverage is low (pigment pools at the wet
//! edge) and `bloom` whitens the core.
//!
//! Crucially this is **にじみ (bleed), not ぼやけ (defocus)**: after building
//! the organic bleed layer we re-composite the original sharp pixmap on top,
//! weighted by the original (un-blurred) coverage, so strokes and text stay
//! crisp and readable. Only the paint *around* the strokes spreads.
//!
//! ## Coverage model
//!
//! blueprinter fills the canvas opaque white before resvg draws, so every
//! pixel has `alpha = 255` and "paintedness" cannot come from alpha. Instead
//! coverage = distance of the pixel's colour from the white background:
//! `coverage = 1 - min(r, g, b) / 255`. A black ink stroke → coverage 1.0;
//! untouched white paper → coverage 0.0; a pale watercolour fill → something
//! in between. If the background is *not* opaque white (alpha < 255 anywhere)
//! we fall back to straight alpha as the coverage channel.

use aquarelle::{
    aqua_blurred_coverage_cpu, aqua_character_cpu, aqua_hash21, aqua_seed_dir_cpu,
    SpiralBleedParams, AQUA_BLUR_TAPS, AQUA_GOLDEN_ANGLE, AQUA_OFFSET_BIAS, AQUA_TAU,
};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use tiny_skia::Pixmap;

/// How a [`SpiralBleedParams`] strength (0..=1) maps to a disk radius in
/// pixels. Tuned so `bleed = 1.0` spreads ink a visible-but-still-readable
/// distance on the standard `tests/fixtures/diagram.svg` (≈400 px wide at
/// scale 1.0). The sample-generation script renders at higher scale, where
/// a larger radius reads the same proportionally.
const MAX_BLUR_PX: f32 = 14.0;

/// Faint paper-grain amplitude (multiplicative, per RGB channel), scaled by
/// the bleed strength. Mirrors the box pass's `±0.1 * intensity` texture so
/// the spiral output also reads as paper rather than a flat gradient.
const GRAIN_AMP: f32 = 0.08;

/// Apply the spiral bleed pass to an entire `pixmap`, in place.
///
/// `params` are the four aquarelle 0.3 spiral axes (`bleed` / `bloom` /
/// `halo` / `offset`, each `0.0..=1.0`). `seed` makes the per-pixel tap
/// rotation and the paper grain deterministic.
///
/// Identical `(pixmap, params, seed)` produce byte-identical output.
pub fn render_spiral_bleed_pass(pixmap: &mut Pixmap, params: SpiralBleedParams, seed: u64) {
    let bleed = params.bleed.clamp(0.0, 1.0);
    if bleed <= 0.0 || bleed.is_nan() {
        return; // にじみ無し（0 / NaN）= 素のラスタ
    }
    let bloom = params.bloom.clamp(0.0, 1.0);
    let halo = params.halo.clamp(0.0, 1.0);
    let offset = params.offset.clamp(0.0, 1.0);

    let width = pixmap.width() as usize;
    let height = pixmap.height() as usize;
    if width == 0 || height == 0 {
        return;
    }

    let blur_px = MAX_BLUR_PX * bleed;
    // aquarelle's `aqua_blurred_coverage_cpu` takes a single f32 seed; derive
    // it from the u64 the same cheap, deterministic way for every channel so
    // the colour blur and the coverage blur share the *identical* tap angles.
    let seed_f = (seed % 1_000_000) as f32 * 0.001 + 1.0;

    // Snapshot the rasterized canvas as straight-alpha colour + coverage.
    let src = pixmap.data(); // premultiplied sRGB RGBA
    let opaque_white_bg = src.chunks_exact(4).all(|px| px[3] == 255);

    // Per-pixel straight colour (0..=1) and coverage (0..=1).
    let mut color = vec![0.0f32; width * height * 3];
    let mut cover = vec![0.0f32; width * height];
    for (i, px) in src.chunks_exact(4).enumerate() {
        let a = px[3] as f32 / 255.0;
        // Unpremultiply to straight RGB (a = 0 → treat as white paper).
        let (r, g, b) = if a > 0.0 {
            (
                (px[0] as f32 / 255.0 / a).min(1.0),
                (px[1] as f32 / 255.0 / a).min(1.0),
                (px[2] as f32 / 255.0 / a).min(1.0),
            )
        } else {
            (1.0, 1.0, 1.0)
        };
        color[i * 3] = r;
        color[i * 3 + 1] = g;
        color[i * 3 + 2] = b;
        cover[i] = if opaque_white_bg {
            // Paintedness = how far the colour is from white.
            1.0 - r.min(g).min(b)
        } else {
            a
        };
    }

    let offset_dir = aqua_seed_dir_cpu(seed_f);
    let bias_mag = AQUA_OFFSET_BIAS * blur_px * offset;
    let bias_px = (offset_dir.0 * bias_mag, offset_dir.1 * bias_mag);

    let sample = |x: f32, y: f32| -> f32 {
        let xi = x.round().clamp(0.0, (width - 1) as f32) as usize;
        let yi = y.round().clamp(0.0, (height - 1) as f32) as usize;
        cover[yi * width + xi]
    };

    let mut grain = StdRng::seed_from_u64(seed);
    let mut out = vec![0u8; src.len()];

    for y in 0..height {
        for x in 0..width {
            let sx = x as f32;
            let sy = y as f32;

            // Coverage channel via aquarelle's reference sampler (shares the
            // 48-tap golden-angle pattern). We carry colour ourselves, so the
            // rgb_scale return is unused; pass scale = 1.0 from the sampler.
            let (blurred_cov, _) = aqua_blurred_coverage_cpu(
                |px, py| (sample(px, py), 1.0),
                (sx, sy),
                blur_px,
                seed_f,
                bias_px,
            );

            // Colour channel: replicate the *exact* same tap pattern as
            // `aqua_blurred_coverage_cpu` (AQUA_BLUR_TAPS golden-angle taps,
            // same per-pixel angle hash) and average the tapped colour,
            // weighted by each tap's coverage so painted strokes dominate.
            let (br, bg, bb) = blurred_color(
                &color, &cover, width, height, sx, sy, blur_px, seed_f, bias_px,
            );

            // Watercolor character: halo (edge saturation) + bloom (white core).
            let charged = aqua_character_cpu([br, bg, bb], blurred_cov, bloom, halo);

            // Organic bleed layer composited over white paper by its coverage.
            let bleed_r = charged[0] * blurred_cov + (1.0 - blurred_cov);
            let bleed_g = charged[1] * blurred_cov + (1.0 - blurred_cov);
            let bleed_b = charged[2] * blurred_cov + (1.0 - blurred_cov);

            // Re-composite the ORIGINAL sharp pixel on top so lines / fills /
            // text stay crisp and at full pigment density — this is にじみ
            // (bleed off the edges), not ぼやけ (defocus of the foreground).
            //
            // The foreground weight is NOT the raw coverage: a pale pastel
            // fill has coverage ≈ 0.3, and weighting the sharp colour by only
            // 0.3 would let the diluted bleed layer wash the fill out. Instead
            // we boost any painted pixel toward full foreground via a soft
            // ramp, so even pale paint keeps its body; the bleed then only
            // fills the genuinely-empty white surroundings (coverage ≈ 0).
            let idx = y * width + x;
            let oc = cover[idx];
            let or = color[idx * 3];
            let og = color[idx * 3 + 1];
            let ob = color[idx * 3 + 2];

            let fg_w = foreground_weight(oc);
            let mut fr = or * fg_w + bleed_r * (1.0 - fg_w);
            let mut fg = og * fg_w + bleed_g * (1.0 - fg_w);
            let mut fb = ob * fg_w + bleed_b * (1.0 - fg_w);

            // Faint multiplicative paper grain on RGB only (keeps the page
            // alive, matches the box pass texture concept). Deterministic.
            let n = 1.0 + grain.gen_range(-1.0..=1.0_f32) * GRAIN_AMP * bleed;
            fr = (fr * n).clamp(0.0, 1.0);
            fg = (fg * n).clamp(0.0, 1.0);
            fb = (fb * n).clamp(0.0, 1.0);

            // Output stays opaque (blueprinter canvas is opaque white). For a
            // transparent-bg input we keep the original alpha so we don't
            // paint over genuinely empty regions.
            let oa = src[idx * 4 + 3];
            let a_out = if opaque_white_bg { 255 } else { oa };
            let af = a_out as f32 / 255.0;
            // Re-premultiply for storage.
            out[idx * 4] = (fr * af * 255.0).round().clamp(0.0, 255.0) as u8;
            out[idx * 4 + 1] = (fg * af * 255.0).round().clamp(0.0, 255.0) as u8;
            out[idx * 4 + 2] = (fb * af * 255.0).round().clamp(0.0, 255.0) as u8;
            out[idx * 4 + 3] = a_out;
        }
    }

    pixmap.data_mut().copy_from_slice(&out);
}

/// Map a pixel's original coverage to how strongly its *sharp* colour wins
/// over the bleed layer. A soft ramp that reaches ~1.0 well before full
/// coverage, so even pale pastel fills (coverage ≈ 0.3) read at near-full
/// foreground density while the bleed still owns the empty white paper
/// (coverage ≈ 0). `KNEE` is where the foreground takes over; below it the
/// bleed shows through (the にじみ gradient at stroke edges).
fn foreground_weight(coverage: f32) -> f32 {
    const KNEE: f32 = 0.32;
    let t = (coverage / KNEE).clamp(0.0, 1.0);
    // smoothstep for a soft, organic edge rather than a hard cutoff.
    t * t * (3.0 - 2.0 * t)
}

/// Spiral-blur the colour field over the same 48-tap golden-angle disk that
/// [`aqua_blurred_coverage_cpu`] uses, so the colour and coverage channels
/// share the identical tap pattern. Each tap's colour is weighted by that
/// tap's coverage (painted strokes contribute, white paper does not).
#[allow(clippy::too_many_arguments)]
fn blurred_color(
    color: &[f32],
    cover: &[f32],
    width: usize,
    height: usize,
    sample_x: f32,
    sample_y: f32,
    blur_px: f32,
    seed: f32,
    bias_px: (f32, f32),
) -> (f32, f32, f32) {
    let n = AQUA_BLUR_TAPS;
    let nf = n as f32;
    // Same per-pixel base angle as the reference sampler.
    let ang0 = seed * AQUA_GOLDEN_ANGLE * 7.0 + aqua_hash21(sample_x, sample_y) * AQUA_TAU;
    let cx = sample_x + bias_px.0;
    let cy = sample_y + bias_px.1;

    let mut sum_w = 0.0f32;
    let mut sum_r = 0.0f32;
    let mut sum_g = 0.0f32;
    let mut sum_b = 0.0f32;
    for k in 0..n {
        let kf = k as f32;
        let rr = blur_px * ((kf + 0.5) / nf).sqrt();
        let th = ang0 + kf * AQUA_GOLDEN_ANGLE;
        let px = cx + th.cos() * rr;
        let py = cy + th.sin() * rr;
        let xi = px.round().clamp(0.0, (width - 1) as f32) as usize;
        let yi = py.round().clamp(0.0, (height - 1) as f32) as usize;
        let idx = yi * width + xi;
        let w = cover[idx];
        sum_w += w;
        sum_r += w * color[idx * 3];
        sum_g += w * color[idx * 3 + 1];
        sum_b += w * color[idx * 3 + 2];
    }
    if sum_w > 0.0 {
        (sum_r / sum_w, sum_g / sum_w, sum_b / sum_w)
    } else {
        // No painted taps in the disk → it's white paper.
        (1.0, 1.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_skia::{Color, Pixmap};

    fn white_pixmap(w: u32, h: u32) -> Pixmap {
        let mut p = Pixmap::new(w, h).unwrap();
        p.fill(Color::from_rgba8(255, 255, 255, 255));
        p
    }

    fn set_px(p: &mut Pixmap, x: u32, y: u32, r: u8, g: u8, b: u8) {
        let w = p.width() as usize;
        let idx = (y as usize * w + x as usize) * 4;
        let d = p.data_mut();
        // opaque → premultiplied == straight
        d[idx] = r;
        d[idx + 1] = g;
        d[idx + 2] = b;
        d[idx + 3] = 255;
    }

    fn px(p: &Pixmap, x: u32, y: u32) -> [u8; 4] {
        let w = p.width() as usize;
        let idx = (y as usize * w + x as usize) * 4;
        let d = p.data();
        [d[idx], d[idx + 1], d[idx + 2], d[idx + 3]]
    }

    #[test]
    fn zero_bleed_is_noop() {
        let mut p = white_pixmap(16, 16);
        set_px(&mut p, 8, 8, 0, 0, 0);
        let before = p.data().to_vec();
        render_spiral_bleed_pass(
            &mut p,
            SpiralBleedParams {
                bleed: 0.0,
                bloom: 0.5,
                halo: 0.5,
                offset: 0.5,
            },
            42,
        );
        assert_eq!(before, p.data(), "bleed=0 must leave the canvas untouched");
    }

    #[test]
    fn deterministic_same_seed() {
        let mut a = white_pixmap(24, 24);
        let mut b = white_pixmap(24, 24);
        for p in [&mut a, &mut b] {
            set_px(p, 12, 12, 0, 0, 0);
        }
        let params = SpiralBleedParams {
            bleed: 0.7,
            bloom: 0.2,
            halo: 0.4,
            offset: 0.3,
        };
        render_spiral_bleed_pass(&mut a, params, 12345);
        render_spiral_bleed_pass(&mut b, params, 12345);
        assert_eq!(a.data(), b.data());
    }

    #[test]
    fn different_seed_differs() {
        let mut a = white_pixmap(24, 24);
        let mut b = white_pixmap(24, 24);
        for p in [&mut a, &mut b] {
            set_px(p, 12, 12, 0, 0, 0);
        }
        let params = SpiralBleedParams {
            bleed: 0.7,
            bloom: 0.2,
            halo: 0.4,
            offset: 0.3,
        };
        render_spiral_bleed_pass(&mut a, params, 1);
        render_spiral_bleed_pass(&mut b, params, 999_999);
        assert_ne!(a.data(), b.data(), "seed changes paper grain");
    }

    #[test]
    fn ink_bleeds_into_neighboring_white() {
        // Left 2/3 black, right white. After the bleed, a white pixel just past
        // the boundary must darken CLEARLY (ink spread), while the far-right edge
        // stays near-white. A tiny dot barely spreads even at strong bleed (the
        // disk averages mostly white), so use a large ink field to exercise the
        // spread unambiguously and isolate it from paper grain.
        let mut p = white_pixmap(48, 48);
        for y in 0..48u32 {
            for x in 0..32u32 {
                set_px(&mut p, x, y, 0, 0, 0);
            }
        }
        let far_before = px(&p, 46, 24);
        render_spiral_bleed_pass(
            &mut p,
            SpiralBleedParams {
                bleed: 0.8,
                bloom: 0.0,
                halo: 0.0,
                offset: 0.0,
            },
            7,
        );
        // Far-right edge is out of the disk's reach from the ink field → grain
        // only; use it as the paper-grain floor.
        let far = px(&p, 46, 24);
        assert!(
            far[0] >= far_before[0].saturating_sub(40),
            "far edge should stay near-white, got {far:?}"
        );
        // A white pixel ~4 px past the boundary must darken clearly below the
        // grain floor (grain alone only shaves ~16 off white at bleed=0.8).
        let near = px(&p, 35, 24);
        assert!(
            (near[0] as i32) + 25 < far[0] as i32,
            "ink should bleed past the boundary beyond grain: near {near:?} vs far {far:?}"
        );
    }

    #[test]
    fn sharp_core_preserved() {
        // The ink core must NOT be blurred away — re-compositing keeps it dark.
        let mut p = white_pixmap(48, 48);
        for dy in -3i32..=3 {
            for dx in -3i32..=3 {
                set_px(&mut p, (24 + dx) as u32, (24 + dy) as u32, 0, 0, 0);
            }
        }
        render_spiral_bleed_pass(
            &mut p,
            SpiralBleedParams {
                bleed: 1.0,
                bloom: 0.0,
                halo: 0.0,
                offset: 0.0,
            },
            7,
        );
        let core = px(&p, 24, 24);
        assert!(
            core[0] < 40,
            "ink core must stay sharp/dark (にじみ not ぼやけ), got {core:?}"
        );
    }

    #[test]
    fn foreground_weight_ramp() {
        // White paper → bleed owns it (weight 0).
        assert_eq!(foreground_weight(0.0), 0.0);
        // Solid ink → sharp foreground wins fully.
        assert_eq!(foreground_weight(1.0), 1.0);
        // A pale pastel fill (≈0.3) should already be mostly foreground so it
        // does not wash out under the bleed.
        assert!(
            foreground_weight(0.3) > 0.85,
            "pale fill must keep its body, got {}",
            foreground_weight(0.3)
        );
        // Monotonic.
        assert!(foreground_weight(0.1) < foreground_weight(0.2));
    }

    #[test]
    fn output_stays_opaque() {
        let mut p = white_pixmap(20, 20);
        set_px(&mut p, 10, 10, 200, 60, 60);
        render_spiral_bleed_pass(
            &mut p,
            SpiralBleedParams {
                bleed: 0.6,
                bloom: 0.3,
                halo: 0.5,
                offset: 0.2,
            },
            3,
        );
        for chunk in p.data().chunks_exact(4) {
            assert_eq!(chunk[3], 255, "opaque-white canvas must stay opaque");
        }
    }
}
