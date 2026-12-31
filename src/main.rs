use clap::{Args, Parser, Subcommand};
use std::fs;
use std::path::Path;

use blueprinter::jitter::JitterConfig;
use blueprinter::render::{
    extract_mermaid_blocks, is_mermaid_input, mermaid_to_svg_with_options, MmdcOptions, RenderError,
};
use blueprinter::svg::{
    export_to_png, export_to_webp, theme_style, transform_svg, Theme, TransformOptions,
    DEFAULT_SEED,
};

#[derive(Parser)]
#[command(name = "blueprinter")]
#[command(version)]
#[command(about = "Hand-drawn style diagram renderer CLI")]
#[command(
    long_about = "Render structured diagrams (Mermaid, draw.io-planned) as hand-drawn raster images. \
PNG/WebP are the primary outputs; SVG output remains available for debugging the pipeline."
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

/// Styling options shared by `render` and `transform`.
#[derive(Args)]
struct StyleArgs {
    /// Theme name (blueprint, sumi, watercolor, chalk, marker, manga, none)
    #[arg(short, long, default_value = "blueprint")]
    theme: String,

    /// Seed for reproducible output
    #[arg(long)]
    seed: Option<u64>,

    /// Override SVG text font-family while preserving layout.
    ///
    /// The value is written onto every `<text>` element's font-family
    /// attribute before #4 glyph-path flattening resolves glyphs through
    /// usvg's fontdb (see `--font-dir` / system fonts), so the face must be
    /// resolvable on the host. When omitted, themes with a characteristic
    /// lettering style (chalk) apply their own default stack instead.
    #[arg(long)]
    font_family: Option<String>,

    /// Maximum coordinate offset (in SVG units) applied to jittered
    /// geometry. Larger values make lines wobblier /
    /// rougher; smaller values make the effect subtler; 0 disables
    /// geometry wobble. Omitting this flag keeps the default behaviour.
    #[arg(long, default_value = "2.0")]
    jitter_amplitude: Option<f64>,

    /// Segment density used to subdivide rect, line and polyline
    /// strokes before wobble is applied. Larger values insert more
    /// intermediate points, so the wobble varies more often along a
    /// stroke; 1 keeps only the endpoints of lines. Values are
    /// clamped to at least 1 and rounded up, so 5.5 uses 6 segments
    /// and 0 uses 1. This does not affect path primitives (including
    /// circle, ellipse and polygon shapes and text glyph outlines,
    /// which are handled as paths), so changing it does not change
    /// output for path-only input. Omitting this flag keeps the
    /// default.
    #[arg(long, default_value = "5.0")]
    jitter_frequency: Option<f64>,

    /// Relative stroke-width variation applied per shape, as a
    /// fraction of the shape's own stroke width.
    /// For example 0.2 varies a 2-unit stroke by up to ±0.4 units;
    /// 0 disables stroke-width variation. Larger values make stroke
    /// thickness less uniform. Omitting this flag keeps the default.
    #[arg(long, default_value = "0.2")]
    jitter_stroke_width_var: Option<f64>,

    /// Extra font directory loaded into the rasterizer's fontdb (for raster
    /// output). Useful for cross-platform reproducibility — drop the desired
    /// TTF/OTF files in one folder and pass it here.
    #[arg(long)]
    font_dir: Option<String>,
}

/// Options forwarded to the external `mmdc` (Mermaid CLI) command (#9).
/// Only used when Mermaid input is rendered: the `render` command, `md`
/// blocks, and `transform` inputs auto-detected as Mermaid by their
/// `.mmd` / `.mermaid` extension.
#[derive(Args)]
struct MmdcArgs {
    /// Mermaid theme passed to mmdc (`-t`): default, forest, dark, neutral, …
    #[arg(long)]
    mmdc_theme: Option<String>,

    /// Background colour passed to mmdc (`-b` / --backgroundColor).
    /// Defaults to `transparent` so the blueprinter theme background
    /// shows through.
    #[arg(long, visible_alias = "mmdc-backgroundColor")]
    mmdc_background_color: Option<String>,

    /// Diagram width passed to mmdc (`-w`), in pixels (must be at least 1)
    #[arg(long, value_parser = parse_positive_u32)]
    mmdc_width: Option<u32>,

    /// Diagram height passed to mmdc (`-H`), in pixels (must be at least 1)
    #[arg(long, value_parser = parse_positive_u32)]
    mmdc_height: Option<u32>,

    /// Scale factor passed to mmdc (`-s`); must be finite and positive
    #[arg(long, value_parser = parse_positive_finite_f64)]
    mmdc_scale: Option<f64>,
}

/// clap value parser for `--mmdc-width` / `--mmdc-height`: at least 1.
fn parse_positive_u32(value: &str) -> Result<u32, String> {
    let parsed: u32 = value
        .parse()
        .map_err(|_| format!("`{value}` is not a valid positive integer"))?;
    if parsed < 1 {
        return Err("value must be at least 1".to_string());
    }
    Ok(parsed)
}

/// clap value parser for `--mmdc-scale`: finite and strictly positive.
fn parse_positive_finite_f64(value: &str) -> Result<f64, String> {
    let parsed: f64 = value
        .parse()
        .map_err(|_| format!("`{value}` is not a valid number"))?;
    if !parsed.is_finite() || parsed <= 0.0 {
        return Err("value must be finite and greater than 0".to_string());
    }
    Ok(parsed)
}

fn mmdc_options_from_args(args: &MmdcArgs) -> MmdcOptions {
    let mut options = MmdcOptions::default();
    if args.mmdc_theme.is_some() {
        options.theme = args.mmdc_theme.clone();
    }
    if args.mmdc_background_color.is_some() {
        options.background_color = args.mmdc_background_color.clone();
    }
    options.width = args.mmdc_width;
    options.height = args.mmdc_height;
    options.scale = args.mmdc_scale;
    options
}

/// Output options shared by `render` and `transform`.
#[derive(Args)]
struct OutputArgs {
    /// Output file path
    #[arg(short, long)]
    output: String,

    /// Output format (png, webp, svg). Inferred from output extension if
    /// omitted; defaults to png when the extension is unrecognised. svg is
    /// debug-only.
    #[arg(long)]
    format: Option<String>,

    /// Scale factor for raster output (default: 1.0)
    #[arg(long, default_value = "1.0")]
    scale: f32,

    /// Explicit output width (in pixels, for raster formats)
    #[arg(long)]
    width: Option<u32>,

    /// Explicit output height (in pixels, for raster formats)
    #[arg(long)]
    height: Option<u32>,
}

#[derive(Subcommand)]
enum Commands {
    /// Render a Mermaid diagram (via external `mmdc`) into hand-drawn output
    Render {
        /// Input Mermaid file path (.mmd / .mermaid), or `-` to read
        /// Mermaid source from stdin
        #[arg(short, long)]
        input: String,

        #[command(flatten)]
        style: StyleArgs,

        #[command(flatten)]
        mmdc: MmdcArgs,

        #[command(flatten)]
        output_args: OutputArgs,
    },
    /// Transform an existing SVG's appearance without changing layout.
    /// A `.mmd` / `.mermaid` input is auto-detected and routed through
    /// `mmdc` first (#9); `-` reads SVG from stdin.
    Transform {
        /// Input SVG (or .mmd / .mermaid) file path, or `-` for stdin
        #[arg(short, long)]
        input: String,

        #[command(flatten)]
        style: StyleArgs,

        #[command(flatten)]
        mmdc: MmdcArgs,

        #[command(flatten)]
        output_args: OutputArgs,
    },
    /// Convert input to another format (planned; not implemented yet)
    Convert {
        /// Input file path
        #[arg(short, long)]
        input: String,

        /// Output file path
        #[arg(short, long)]
        output: String,
    },
    /// Batch-render every ` ```mermaid ` block in a Markdown file
    Md {
        /// Input Markdown file path
        #[arg(short, long)]
        input: String,

        /// Output directory (created if it does not exist). Files are named
        /// `<md-stem>-<index>.<ext>` where index starts at 1.
        #[arg(short, long)]
        out_dir: String,

        #[command(flatten)]
        style: StyleArgs,

        #[command(flatten)]
        mmdc: MmdcArgs,

        /// Output format (png, webp, svg). Default: png. svg is debug-only.
        #[arg(long, default_value = "png")]
        format: String,

        /// Scale factor for raster output (default: 1.0)
        #[arg(long, default_value = "1.0")]
        scale: f32,

        /// Explicit output width (in pixels, for raster formats)
        #[arg(long)]
        width: Option<u32>,

        /// Explicit output height (in pixels, for raster formats)
        #[arg(long)]
        height: Option<u32>,
    },
}

fn main() {
    let cli = Cli::parse();

    match cli.command {
        Commands::Render {
            input,
            style,
            mmdc,
            output_args,
        } => {
            let mermaid = read_input(&input);
            let options = mmdc_options_from_args(&mmdc);
            let svg = render_mermaid_or_exit(&mermaid, &options);
            run_pipeline(&svg, &input, &style, &output_args, "rendered");
        }
        Commands::Transform {
            input,
            style,
            mmdc,
            output_args,
        } => {
            let source = read_input(&input);
            // #9: auto-detect Mermaid input by extension and route it
            // through mmdc before the usual SVG pipeline.
            let svg = if is_mermaid_input(Path::new(&input)) {
                let options = mmdc_options_from_args(&mmdc);
                render_mermaid_or_exit(&source, &options)
            } else {
                source
            };
            run_pipeline(&svg, &input, &style, &output_args, "transformed");
        }
        Commands::Convert { input, output } => {
            eprintln!("Error: convert is not implemented yet.");
            let _ = (input, output);
            std::process::exit(1);
        }
        Commands::Md {
            input,
            out_dir,
            style,
            mmdc,
            format,
            scale,
            width,
            height,
        } => {
            let options = mmdc_options_from_args(&mmdc);
            run_md_batch(
                &input, &out_dir, &style, &options, &format, scale, width, height,
            );
        }
    }
}

/// Converts Mermaid source to SVG, exiting with a user-facing message
/// on failure: 127 when `mmdc` is not installed (with the install hint
/// carried by `RenderError::MmdcNotFound`), 1 for other failures.
fn render_mermaid_or_exit(mermaid: &str, options: &MmdcOptions) -> String {
    match mermaid_to_svg_with_options(mermaid, options) {
        Ok(svg) => svg,
        Err(RenderError::MmdcNotFound) => {
            eprintln!("Error: {}", RenderError::MmdcNotFound);
            std::process::exit(127);
        }
        Err(err) => {
            eprintln!("Error: {err}");
            std::process::exit(1);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_md_batch(
    input_path: &str,
    out_dir: &str,
    style: &StyleArgs,
    mmdc_options: &MmdcOptions,
    format: &str,
    scale: f32,
    width: Option<u32>,
    height: Option<u32>,
) {
    let md = read_input(input_path);
    let blocks = extract_mermaid_blocks(&md);
    if blocks.is_empty() {
        eprintln!("No `mermaid` code blocks found in {input_path}.");
        std::process::exit(0);
    }

    if let Err(err) = fs::create_dir_all(out_dir) {
        eprintln!("Error: failed to create output directory '{out_dir}': {err}");
        std::process::exit(1);
    }

    let stem = Path::new(input_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("diagram");
    let ext = match format {
        "svg" | "png" | "webp" => format,
        _ => {
            eprintln!("Error: unknown format '{format}'. Supported: png, webp, svg.");
            std::process::exit(1);
        }
    };

    let mut failures = 0usize;
    for (index, mermaid) in blocks.iter().enumerate() {
        let n = index + 1;
        let out_path = Path::new(out_dir).join(format!("{stem}-{n}.{ext}"));
        let out_str = out_path.to_string_lossy().into_owned();

        let svg = match mermaid_to_svg_with_options(mermaid, mmdc_options) {
            Ok(svg) => svg,
            Err(RenderError::MmdcNotFound) => {
                eprintln!("Error: {}", RenderError::MmdcNotFound);
                std::process::exit(127);
            }
            Err(err) => {
                // RenderError's Display already carries the "mmdc failed:"
                // prefix; do not repeat it here.
                eprintln!("[{n}/{total}] {err}", total = blocks.len());
                failures += 1;
                continue;
            }
        };

        let output_args = OutputArgs {
            output: out_str.clone(),
            format: Some(ext.to_string()),
            scale,
            width,
            height,
        };
        let label = format!("{input_path}#{n}");
        run_pipeline(&svg, &label, style, &output_args, "rendered");
    }

    if failures > 0 {
        eprintln!(
            "{failures}/{total} blocks failed (other blocks were written successfully).",
            total = blocks.len(),
        );
        std::process::exit(1);
    }
}

fn read_input(path: &str) -> String {
    // `-` reads from stdin, so piped input works, e.g.
    // `mmdc -i diagram.mmd -o - | blueprinter transform -i - -o out.png`
    // and `cat diagram.mmd | blueprinter render -i - -o out.png`.
    if path == "-" {
        use std::io::Read;
        let mut buf = String::new();
        return match std::io::stdin().read_to_string(&mut buf) {
            Ok(_) => buf,
            Err(err) => {
                eprintln!("Error: failed to read input from stdin: {err}");
                std::process::exit(1);
            }
        };
    }
    match fs::read_to_string(path) {
        Ok(content) => content,
        Err(err) => {
            eprintln!("Error: failed to read input '{path}': {err}");
            std::process::exit(1);
        }
    }
}

fn run_pipeline(svg: &str, input_label: &str, style: &StyleArgs, out: &OutputArgs, verb: &str) {
    let theme_enum = match parse_theme(&style.theme) {
        Some(t) => t,
        None => {
            eprintln!(
                "Error: theme `{}` is not supported. Valid: blueprint, sumi, watercolor, chalk, marker, manga, none.",
                style.theme
            );
            std::process::exit(1);
        }
    };
    let config = jitter_config_from_flags(
        style.jitter_amplitude,
        style.jitter_frequency,
        style.jitter_stroke_width_var,
    );
    let options = TransformOptions {
        seed: style.seed,
        font_family_override: style.font_family.clone(),
        theme: theme_enum,
    };
    let font_dir = style.font_dir.as_deref().map(Path::new);
    let transformed = match transform_svg(svg, &config, &options, font_dir) {
        Ok(svg) => svg,
        Err(err) => {
            eprintln!("Error: failed to transform SVG: {err}");
            std::process::exit(1);
        }
    };

    let output_format = out
        .format
        .as_deref()
        .unwrap_or_else(|| infer_format_from_path(&out.output));
    let style_ref = theme_style(theme_enum);
    let bleed_params = style_ref.bleed_pass_params();
    let spiral_params = style_ref.spiral_bleed_params();
    // Seed forwarded to the aquarelle raster bleed pass; falls back to a
    // fixed value so omitting --seed still produces a deterministic bleed.
    let bleed_seed = style.seed.unwrap_or(DEFAULT_SEED);
    let result = match output_format {
        "svg" => fs::write(&out.output, &transformed).map_err(|e| e.to_string()),
        "png" => export_to_png(
            &transformed,
            build_dimensions(out.width, out.height),
            out.scale,
            font_dir,
            bleed_params,
            spiral_params,
            bleed_seed,
        )
        .and_then(|bytes| fs::write(&out.output, bytes).map_err(|e| e.to_string())),
        "webp" => export_to_webp(
            &transformed,
            build_dimensions(out.width, out.height),
            out.scale,
            font_dir,
            bleed_params,
            spiral_params,
            bleed_seed,
        )
        .and_then(|bytes| fs::write(&out.output, bytes).map_err(|e| e.to_string())),
        _ => {
            eprintln!("Error: unknown format '{output_format}'. Supported: png, webp, svg.");
            std::process::exit(1);
        }
    };

    if let Err(err) = result {
        eprintln!("Error: failed to write output {output_format}: {err}");
        std::process::exit(1);
    }

    println!(
        "{verb}: {input_label} -> {output} (theme: {theme}, format: {output_format})",
        output = out.output,
        theme = style.theme,
    );
}

fn parse_theme(name: &str) -> Option<Theme> {
    match name {
        "blueprint" => Some(Theme::Blueprint),
        "sumi" => Some(Theme::Sumi),
        "watercolor" => Some(Theme::Watercolor),
        "chalk" => Some(Theme::Chalk),
        "marker" => Some(Theme::Marker),
        "manga" => Some(Theme::Manga),
        "none" => Some(Theme::None),
        _ => None,
    }
}

fn jitter_config_from_flags(
    amplitude: Option<f64>,
    frequency: Option<f64>,
    stroke_width_var: Option<f64>,
) -> JitterConfig {
    let mut config = JitterConfig::default();
    if let Some(value) = amplitude {
        config.amplitude = value;
    }
    if let Some(value) = frequency {
        config.frequency = value;
    }
    if let Some(value) = stroke_width_var {
        config.stroke_width_var = value;
    }
    config
}

fn infer_format_from_path(path: &str) -> &'static str {
    let path = Path::new(path);
    match path.extension().and_then(|ext| ext.to_str()) {
        Some("png") => "png",
        Some("webp") => "webp",
        Some("svg") => "svg",
        _ => "png",
    }
}

fn build_dimensions(width: Option<u32>, height: Option<u32>) -> Option<(Option<u32>, Option<u32>)> {
    match (width, height) {
        (None, None) => None,
        (Some(w), Some(h)) => Some((Some(w), Some(h))),
        (Some(w), None) => Some((Some(w), None)),
        (None, Some(h)) => Some((None, Some(h))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_transform_command(cli: Cli) -> (StyleArgs, OutputArgs) {
        match cli.command {
            Commands::Transform {
                style, output_args, ..
            } => (style, output_args),
            _ => panic!("expected transform command"),
        }
    }

    #[test]
    fn transform_cli_defaults_match_jitter_defaults() {
        let cli =
            Cli::try_parse_from(["blueprinter", "transform", "-i", "in.svg", "-o", "out.svg"])
                .unwrap();
        let (style, out) = assert_transform_command(cli);

        assert_eq!(style.font_family, None);
        assert_eq!(out.scale, 1.0);
        assert_eq!(out.width, None);
        assert_eq!(out.height, None);
        assert_eq!(out.format, None);

        assert_eq!(
            jitter_config_from_flags(
                style.jitter_amplitude,
                style.jitter_frequency,
                style.jitter_stroke_width_var
            ),
            JitterConfig::default()
        );
    }

    #[test]
    fn transform_cli_accepts_explicit_jitter_flags() {
        let cli = Cli::try_parse_from([
            "blueprinter",
            "transform",
            "-i",
            "in.svg",
            "-o",
            "out.svg",
            "--jitter-amplitude",
            "3.5",
            "--jitter-frequency",
            "7",
            "--jitter-stroke-width-var",
            "0.4",
            "--font-family",
            "Virgil",
        ])
        .unwrap();
        let (style, _) = assert_transform_command(cli);

        assert_eq!(style.font_family.as_deref(), Some("Virgil"));
        assert_eq!(
            jitter_config_from_flags(
                style.jitter_amplitude,
                style.jitter_frequency,
                style.jitter_stroke_width_var
            ),
            JitterConfig {
                amplitude: 3.5,
                frequency: 7.0,
                stroke_width_var: 0.4,
            }
        );
    }

    #[test]
    fn transform_cli_partial_jitter_flags_keep_other_defaults() {
        // #22: specifying only one knob must not disturb the others —
        // each omitted flag falls back to its JitterConfig::default()
        // value, so a partial override stays comparable to a default run.
        let cli = Cli::try_parse_from([
            "blueprinter",
            "transform",
            "-i",
            "in.svg",
            "-o",
            "out.svg",
            "--jitter-amplitude",
            "0.5",
        ])
        .unwrap();
        let (style, _) = assert_transform_command(cli);
        let defaults = JitterConfig::default();
        assert_eq!(
            jitter_config_from_flags(
                style.jitter_amplitude,
                style.jitter_frequency,
                style.jitter_stroke_width_var
            ),
            JitterConfig {
                amplitude: 0.5,
                frequency: defaults.frequency,
                stroke_width_var: defaults.stroke_width_var,
            }
        );
    }

    #[test]
    fn md_cli_accepts_jitter_flags_via_shared_style_args() {
        // StyleArgs is shared, so `md` (like `render`) accepts the same
        // jitter knobs as `transform`; pin that the values parse through.
        let cli = Cli::try_parse_from([
            "blueprinter",
            "md",
            "-i",
            "in.md",
            "-o",
            "out_dir",
            "--seed",
            "42",
            "--jitter-amplitude",
            "4",
            "--jitter-frequency",
            "9",
            "--jitter-stroke-width-var",
            "0.6",
        ])
        .unwrap();
        let Commands::Md { style, .. } = cli.command else {
            panic!("expected md command");
        };
        assert_eq!(style.seed, Some(42));
        assert_eq!(
            jitter_config_from_flags(
                style.jitter_amplitude,
                style.jitter_frequency,
                style.jitter_stroke_width_var
            ),
            JitterConfig {
                amplitude: 4.0,
                frequency: 9.0,
                stroke_width_var: 0.6,
            }
        );
    }

    #[test]
    fn render_cli_accepts_same_style_flags_as_transform() {
        let cli = Cli::try_parse_from([
            "blueprinter",
            "render",
            "-i",
            "diagram.mmd",
            "-o",
            "out.png",
            "--theme",
            "manga",
            "--seed",
            "7",
            "--width",
            "800",
        ])
        .unwrap();

        let Commands::Render {
            input,
            style,
            output_args,
            ..
        } = cli.command
        else {
            panic!("expected render command");
        };

        assert_eq!(input, "diagram.mmd");
        assert_eq!(style.theme, "manga");
        assert_eq!(style.seed, Some(7));
        assert_eq!(output_args.width, Some(800));
    }

    #[test]
    fn render_cli_forwards_mmdc_options() {
        let cli = Cli::try_parse_from([
            "blueprinter",
            "render",
            "-i",
            "diagram.mmd",
            "-o",
            "out.png",
            "--mmdc-theme",
            "dark",
            "--mmdc-background-color",
            "#1a1a2e",
            "--mmdc-width",
            "800",
            "--mmdc-height",
            "600",
            "--mmdc-scale",
            "2",
        ])
        .unwrap();
        let Commands::Render { mmdc, .. } = cli.command else {
            panic!("expected render command");
        };
        let options = mmdc_options_from_args(&mmdc);
        assert_eq!(
            options,
            MmdcOptions {
                theme: Some("dark".to_string()),
                background_color: Some("#1a1a2e".to_string()),
                width: Some(800),
                height: Some(600),
                scale: Some(2.0),
            }
        );
    }

    #[test]
    fn mmdc_options_default_keeps_transparent_background() {
        let cli = Cli::try_parse_from([
            "blueprinter",
            "render",
            "-i",
            "diagram.mmd",
            "-o",
            "out.png",
        ])
        .unwrap();
        let Commands::Render { mmdc, .. } = cli.command else {
            panic!("expected render command");
        };
        assert_eq!(mmdc_options_from_args(&mmdc), MmdcOptions::default());
        assert_eq!(
            MmdcOptions::default().background_color.as_deref(),
            Some("transparent")
        );
    }

    #[test]
    fn render_cli_rejects_invalid_mmdc_scale_and_dimensions() {
        for args in [
            vec!["--mmdc-scale", "0"],
            vec!["--mmdc-scale", "-1"],
            vec!["--mmdc-scale", "inf"],
            vec!["--mmdc-scale", "NaN"],
            vec!["--mmdc-width", "0"],
            vec!["--mmdc-height", "0"],
        ] {
            let mut full = vec!["blueprinter", "render", "-i", "d.mmd", "-o", "out.png"];
            full.extend(args.iter().copied());
            assert!(
                Cli::try_parse_from(full).is_err(),
                "expected rejection for {args:?}"
            );
        }
        // Valid boundary values are accepted.
        let cli = Cli::try_parse_from([
            "blueprinter",
            "render",
            "-i",
            "d.mmd",
            "-o",
            "out.png",
            "--mmdc-scale",
            "0.5",
            "--mmdc-width",
            "1",
            "--mmdc-height",
            "1",
        ])
        .unwrap();
        let Commands::Render { mmdc, .. } = cli.command else {
            panic!("expected render command");
        };
        assert_eq!(mmdc.mmdc_scale, Some(0.5));
        assert_eq!(mmdc.mmdc_width, Some(1));
        assert_eq!(mmdc.mmdc_height, Some(1));
    }

    #[test]
    fn mmdc_value_parsers_enforce_ranges() {
        assert_eq!(parse_positive_u32("1"), Ok(1));
        assert!(parse_positive_u32("0").is_err());
        assert!(parse_positive_u32("-1").is_err());
        assert_eq!(parse_positive_finite_f64("2"), Ok(2.0));
        assert!(parse_positive_finite_f64("0").is_err());
        assert!(parse_positive_finite_f64("-0.5").is_err());
        assert!(parse_positive_finite_f64("inf").is_err());
        assert!(parse_positive_finite_f64("NaN").is_err());
    }

    #[test]
    fn render_cli_accepts_camel_case_background_alias() {
        let cli = Cli::try_parse_from([
            "blueprinter",
            "render",
            "-i",
            "diagram.mmd",
            "-o",
            "out.png",
            "--mmdc-backgroundColor",
            "white",
        ])
        .unwrap();
        let Commands::Render { mmdc, .. } = cli.command else {
            panic!("expected render command");
        };
        assert_eq!(mmdc.mmdc_background_color.as_deref(), Some("white"));
    }

    #[test]
    fn transform_cli_accepts_mmdc_options_for_auto_detected_mmd() {
        let cli = Cli::try_parse_from([
            "blueprinter",
            "transform",
            "-i",
            "diagram.mmd",
            "-o",
            "out.png",
            "--mmdc-theme",
            "forest",
        ])
        .unwrap();
        let Commands::Transform { input, mmdc, .. } = cli.command else {
            panic!("expected transform command");
        };
        assert!(is_mermaid_input(Path::new(&input)));
        assert_eq!(mmdc.mmdc_theme.as_deref(), Some("forest"));
    }

    #[test]
    fn render_and_transform_accept_stdin_marker() {
        for sub in ["render", "transform"] {
            let cli =
                Cli::try_parse_from(["blueprinter", sub, "-i", "-", "-o", "out.png"]).unwrap();
            let input = match cli.command {
                Commands::Render { input, .. } => input,
                Commands::Transform { input, .. } => input,
                _ => panic!("expected render/transform command"),
            };
            assert_eq!(input, "-");
        }
    }

    #[test]
    fn parse_theme_known_values() {
        assert_eq!(parse_theme("manga"), Some(Theme::Manga));
        assert_eq!(parse_theme("chalk"), Some(Theme::Chalk));
        assert_eq!(parse_theme("none"), Some(Theme::None));
        assert_eq!(parse_theme("nonsense"), None);
    }

    #[test]
    fn infer_format_from_path_svg() {
        assert_eq!(infer_format_from_path("output.svg"), "svg");
    }

    #[test]
    fn infer_format_from_path_png() {
        assert_eq!(infer_format_from_path("output.png"), "png");
    }

    #[test]
    fn infer_format_from_path_webp() {
        assert_eq!(infer_format_from_path("output.webp"), "webp");
    }

    #[test]
    fn infer_format_from_path_unknown_extension_falls_back_to_png() {
        assert_eq!(infer_format_from_path("output.txt"), "png");
    }

    #[test]
    fn build_dimensions_both() {
        assert_eq!(
            build_dimensions(Some(100), Some(200)),
            Some((Some(100), Some(200)))
        );
    }

    #[test]
    fn build_dimensions_width_only() {
        assert_eq!(build_dimensions(Some(100), None), Some((Some(100), None)));
    }

    #[test]
    fn build_dimensions_height_only() {
        assert_eq!(build_dimensions(None, Some(200)), Some((None, Some(200))));
    }

    #[test]
    fn build_dimensions_none() {
        assert_eq!(build_dimensions(None, None), None);
    }

    #[test]
    fn infer_format_from_path_no_extension_falls_back_to_png() {
        assert_eq!(infer_format_from_path("output"), "png");
    }

    #[test]
    fn infer_format_from_path_trailing_dot_falls_back_to_png() {
        assert_eq!(infer_format_from_path("output."), "png");
    }

    #[test]
    fn infer_format_from_path_uppercase_png_falls_back_to_png() {
        assert_eq!(infer_format_from_path("OUTPUT.PNG"), "png");
    }

    #[test]
    fn infer_format_from_path_uppercase_svg_falls_back_to_png_not_svg() {
        assert_eq!(infer_format_from_path("OUTPUT.SVG"), "png");
    }

    #[test]
    fn md_cli_format_defaults_to_png() {
        let cli =
            Cli::try_parse_from(["blueprinter", "md", "-i", "in.md", "-o", "out_dir"]).unwrap();
        let Commands::Md { format, .. } = cli.command else {
            panic!("expected md command");
        };
        assert_eq!(format, "png");
    }

    #[test]
    fn md_cli_format_explicit_svg_preserved() {
        let cli = Cli::try_parse_from([
            "blueprinter",
            "md",
            "-i",
            "in.md",
            "-o",
            "out_dir",
            "--format",
            "svg",
        ])
        .unwrap();
        let Commands::Md { format, .. } = cli.command else {
            panic!("expected md command");
        };
        assert_eq!(format, "svg");
    }

    #[test]
    fn transform_cli_format_explicit_svg_preserved() {
        let cli = Cli::try_parse_from([
            "blueprinter",
            "transform",
            "-i",
            "in.svg",
            "-o",
            "out.png",
            "--format",
            "svg",
        ])
        .unwrap();
        let (_, output_args) = assert_transform_command(cli);
        assert_eq!(output_args.format.as_deref(), Some("svg"));
    }
}
