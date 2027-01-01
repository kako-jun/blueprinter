# blueprinter

<p>
  <a href="https://nostalgic.llll-ll.com"><img src="https://api.nostalgic.llll-ll.com/visit?action=increment&id=github-8dd2f8fb&format=image&theme=github" alt="Visitors" align="middle"></a>
  <a href="https://nostalgic.llll-ll.com/yokoso"><img src="https://api.nostalgic.llll-ll.com/yokoso?action=get&id=github-8dd2f8fb&format=image" alt="Welcome" align="middle"></a>
</p>

<p>
  <a href="https://idle-agent-hub.llll-ll.com/"><img src="https://idle-agent-hub.llll-ll.com/badge/silver.webp" width="160" alt="PRs welcome! (idle-agent-hub)"></a>
</p>

Hand-drawn style embedded-visual renderer CLI.

blueprinter renders structured diagrams (Mermaid today via the external `mmdc`, draw.io direct input planned) as hand-drawn raster images. The primary outputs are **PNG** and **WebP**; SVG output is kept as a debug-only intermediate so you can inspect the styling pipeline before rasterization. The Markdown pipeline currently batch-renders embedded `mermaid` blocks and is planned to expand into a general embedded-visual compiler, starting with `latex-render` blocks for editorial cards, lists, and tables.

## Installation

```bash
cargo install blueprinter
```

Or download a prebuilt binary from GitHub Releases once `v0.1.0+` tags are published.

## Usage

```bash
# Render a Mermaid diagram to PNG (requires mmdc on PATH)
blueprinter render -i flowchart.mmd -o flowchart.png --theme manga --seed 42

# .mmd / .mermaid input is also auto-detected by `transform` (routed
# through mmdc first), and selected mmdc options are forwarded with
# --mmdc-* flags (Mermaid theme / backgroundColor / width / height / scale)
blueprinter transform -i flowchart.mmd -o flowchart.png --theme manga \
  --mmdc-theme dark --mmdc-background-color transparent

# Pipe input: `-i -` reads from stdin (Mermaid for `render`, SVG for
# `transform`), so mmdc output can be piped straight into blueprinter
mmdc -i flowchart.mmd -o - | blueprinter transform -i - -o flowchart.png --theme sumi
cat flowchart.mmd | blueprinter render -i - -o flowchart.png --theme blueprint

# Batch-render every supported embedded visual block in a Markdown file
# (PNG is the default format)
blueprinter md -i README.md -o ./diagrams --theme manga --width 800

# Transform an existing SVG into a hand-drawn PNG
blueprinter transform -i input.svg -o output.png --theme blueprint --seed 42

# Export to PNG with an explicit scale factor
blueprinter transform -i input.svg -o output.png \
  --scale 2.0

# Export to PNG with explicit dimensions (maintains aspect ratio)
blueprinter transform -i input.svg -o output.png \
  --width 800

# Export to lossless WebP (smaller than PNG for diagram content)
blueprinter transform -i input.svg -o output.webp \
  --width 800

# Tune the hand-drawn intensity
blueprinter transform -i input.svg -o output.png \
  --seed 42 \
  --jitter-amplitude 3.5 \
  --jitter-frequency 7 \
  --jitter-stroke-width-var 0.4

# Supply a font directory so glyph paths use the face you want
blueprinter transform -i input.svg -o output.png \
  --seed 42 \
  --font-dir ./fonts

# Debug-only: dump the intermediate styled SVG before rasterization
blueprinter transform -i input.svg -o debug.svg --format svg --seed 42
```

> Note: `--format svg` (and writing to a `.svg` path) keeps working, but SVG
> output is treated as a debug aid — the styling pipeline is moving toward
> raster-only effects (watercolor bleed, text-to-path, etc.) that cannot be
> faithfully represented in SVG.

Text in the input SVG is flattened to glyph
outline paths via `usvg` before transformation (#4), so the same coordinate
jitter that wobbles strokes and shapes also wobbles letter outlines — there is
no longer a separate text-grunge filter or per-character rotation. To pin a
specific face, pass `--font-dir <path>` (see the **Fonts** section below).

## Jitter controls

`transform` (and the shared style flags on `render` and `md`) expose the
three knobs of the internal `JitterConfig`, so you can explore *subtle vs
rough* without rebuilding. All three are optional: omitting them is exactly
equivalent to passing the defaults below, i.e. the behaviour from before
these flags existed.

| Flag | Default | What it controls |
|---|---|---|
| `--jitter-amplitude <f64>` | `2.0` | Maximum coordinate offset, in SVG units, applied to jittered geometry. Larger values make lines wobblier and rougher; smaller values make the effect subtler. `0` disables geometry wobble. |
| `--jitter-frequency <f64>` | `5.0` | How densely `rect`, `line` and `polyline` strokes are subdivided before wobble is applied. Larger values insert more intermediate points, so the wobble varies more often along a stroke; `1` keeps only the endpoints of a line. Values are clamped to at least `1` and rounded up (`max(1.0).ceil()`), so `5.5` uses 6 segments and `0` uses `1`. This only affects shapes that are subdivided (`rect` / `line` / `polyline`); it does not affect `path` primitives (including `circle`, `ellipse` and `polygon` shapes and text glyph outlines, which are handled as paths), so changing it does not change the output for path-only input. |
| `--jitter-stroke-width-var <f64>` | `0.2` | Per-shape stroke-width variation, as a fraction of the shape's own stroke width (e.g. `0.2` varies a 2-unit stroke by up to ±0.4 units). Larger values make stroke thickness less uniform; `0` disables stroke-width variation. |

Combine them with `--seed <u64>` to make a tuned variant reproducible:
the same input SVG plus the same seed and the same jitter values always
produce the same output.

```bash
# Subtle: slight wobble, gentle subdivision, almost uniform strokes
blueprinter transform -i input.svg -o subtle.png \
  --seed 42 --jitter-amplitude 0.5 --jitter-frequency 2 --jitter-stroke-width-var 0.05

# Default (same as omitting all three jitter flags)
blueprinter transform -i input.svg -o default.png \
  --seed 42 --jitter-amplitude 2.0 --jitter-frequency 5 --jitter-stroke-width-var 0.2

# Rough: strong wobble, dense subdivision, uneven strokes
blueprinter transform -i input.svg -o rough.png \
  --seed 42 --jitter-amplitude 4 --jitter-frequency 9 --jitter-stroke-width-var 0.6

# Keep geometry wobble low but stroke-width variation high
blueprinter transform -i input.svg -o uneven-ink.png \
  --seed 42 --jitter-amplitude 0.5 --jitter-stroke-width-var 0.6
```

## Themes

- `blueprint` — accepted; full technical drawing styling with Gaussian blur
- `sumi` — Japanese ink wash painting with grayscale ink bleed effect (now implemented)
- `watercolor` — soft pigment bleeding and color mixing (now implemented)
- `chalk` — white chalk on a blackboard, with dust/breakup filter (now implemented)
- `marker` — bold neon marker strokes on a dark sketchbook (now implemented)
- `manga` — black ink lines on white paper with screentone fills (now implemented)

### Sumi Theme

The sumi (墨) theme mimics traditional Japanese ink painting with grayscale strokes and a soft bleed effect.

```bash
blueprinter transform -i input.svg -o output.png --theme sumi --seed 42
```

**Features:**
- Grayscale color palette (black to light gray)
- Raster **spiral bleed** via the aquarelle 0.3 compositor — a 48-tap golden-angle disk that spreads ink organically off the strokes after rasterization, then re-composites the original sharp strokes on top so lines and text stay crisp (にじみ, not defocus). The legacy 3-pass box blur is kept selectable as a fallback (see *Bleed pass selection* below)
- Semi-transparent stroke opacity (0.6–1.0) for ink wash effect

### Watercolor Theme

The watercolor theme simulates soft pigment mixing and color bleeding with pastel colors.

```bash
blueprinter transform -i input.svg -o output.png --theme watercolor --seed 42
```

**Features:**
- Pastel color palette (#FFB3BA, #FFDFBA, #FFFFBA, #BAFFC9, #BAE1FF, #E0BBE4, #FFC7F5)
- Raster **spiral bleed** via the aquarelle 0.3 compositor for diffuse coloured pigment spread with a saturated edge halo (pigment pools at the wet rim) and a faint white-core bloom. The original sharp fills/strokes are re-composited on top at full pigment density. The legacy box blur is kept selectable as a fallback (see *Bleed pass selection* below)
- Semi-transparent fills (0.5–0.9) for transparency effect

#### Bleed pass selection (sumi / watercolor)

The bleed pass that runs after rasterization is controlled by two environment
variables (the spiral pass is the default for sumi and watercolor):

- `BLUEPRINTER_BLEED=box` — force the legacy 3-pass box blur instead of the
  spiral pass (fallback / comparison).
- `BLUEPRINTER_SPIRAL=bleed,bloom,halo,offset` — override the spiral strength
  with four `0.0..=1.0` floats (e.g. `BLUEPRINTER_SPIRAL=0.65,0.2,0.6,0.4`).
  `bleed` = spread radius, `bloom` = white-core, `halo` = edge saturation,
  `offset` = directional asymmetry. Useful for picking a strength variant
  without rebuilding.

### Manga Theme

The manga theme renders crisp black ink lines on white paper, with closed shapes filled by `<pattern>`-based screentones (sparse dots, dense dots, or diagonal lines) sampled per shape.

```bash
blueprinter transform -i input.svg -o output.png --theme manga --seed 42
```

**Features:**
- White paper background (#ffffff)
- Pure black strokes (#000000) — no per-shape color randomization
- Three SVG `<pattern>` screentones injected into `<defs>` and referenced via `fill="url(#manga-...)"`
- Closed shapes get a screentone picked from `manga-dots-light`, `manga-dots-dark`, or `manga-lines-diag`

### Marker Theme

The marker theme renders strokes in saturated neon highlighter colors on a dark navy background, with a soft halo behind each shape.

```bash
blueprinter transform -i input.svg -o output.png --theme marker --seed 42
```

**Features:**
- Dark navy background (#1a1a2e) inserted automatically
- Six-color neon palette (hot pink, cyan, lime, orange, yellow, magenta) — sampled per shape
- Closed shapes get a translucent palette-colored fill (~20% alpha) for highlighter-style overlap
- `marker-glow` filter (Gaussian blur halo merged behind source) for a slight bleed
- Stroke opacity 0.85–1.0 — marker ink is consistent

### Chalk Theme

The chalk theme renders strokes as white (and occasional pale color) chalk on a slate-green chalkboard, with a dust filter that breaks each stroke up.

```bash
blueprinter transform -i input.svg -o output.png --theme chalk --seed 42
```

**Features:**
- Chalkboard background (#1f2a25) inserted automatically
- White-dominated palette with pale yellow / pink / blue / green chalk accents
- `chalk-dust` filter combining `feTurbulence` + `feDisplacementMap` + light Gaussian blur for a powdery, broken-line look; the displacement frays line ends, and a faint offset replica of each stroke scatters the chalk dust further
- Semi-transparent stroke opacity (0.7–0.95) per stroke for uneven pressure
- Closed shapes get `fill="none"` — chalk is treated as a line medium
- Chalk-style lettering: text is set in a handwriting font stack (`'Caveat', 'Patrick Hand', 'Segoe Print', 'Bradley Hand', cursive`) before glyph flattening. No font is bundled, so the first face your host (or `--font-dir`) provides wins; `--font-family` overrides the stack

## Current Status

### Implemented
- `transform` command: SVG → hand-drawn raster (PNG/WebP) — SVG-output mode is preserved as a debug aid
- PNG output (default): `--scale`, `--width`, `--height` options
- WebP output (lossless): same flags as PNG, via `--format webp` or a `.webp` output path
- `render` command: Mermaid (`.mmd` / `.mermaid`) → mmdc → blueprinter pipeline. Supports the same theme / output-format / jitter / font flags as `transform`. Requires [mermaid-cli](https://github.com/mermaid-js/mermaid-cli): `npm install -g @mermaid-js/mermaid-cli`. If `mmdc` is missing, blueprinter exits with a friendly error naming the install command. The bridge is in-memory: Mermaid source is fed to `mmdc` on stdin (`-i -`) and the SVG is read back from stdout (`-o -`) — no temporary files. Selected `mmdc` options are forwarded via `--mmdc-theme` (`-t`), `--mmdc-background-color` / `--mmdc-backgroundColor` (`-b`, default `transparent`), `--mmdc-width` (`-w`), `--mmdc-height` (`-H`), and `--mmdc-scale` (`-s`); the same flags work on `transform` and `md`. `transform` also auto-detects `.mmd` / `.mermaid` inputs by extension and routes them through `mmdc`, and `-i -` reads piped input from stdin for both commands.
- `md` command: currently extracts every ` ```mermaid ` block from a Markdown file and writes them to an output directory as `<stem>-<n>.<ext>`. This command is intended to grow into the general pipeline for embedded visual blocks such as future `latex-render`.
- Blueprint theme: complete with stroke/fill styling and background
- **Sumi theme**: ink wash effect with grayscale colors and a raster spiral bleed pass (aquarelle 0.3 compositor; box blur selectable as fallback)
- **Watercolor theme**: pastel color palette with a diffuse raster spiral bleed pass and saturated edge halo (aquarelle 0.3 compositor; box blur selectable as fallback)
- **Chalk theme**: white chalk strokes on a chalkboard with dust/breakup filter
- **Marker theme**: bold neon highlighter strokes on a dark navy background with halo
- **Manga theme**: black ink lines on white paper with three screentone patterns for fills
- Jitter controls: `--jitter-amplitude`, `--jitter-frequency`, `--jitter-stroke-width-var`
- Text → glyph path flattening via `usvg` (#4): letter outlines wobble through the same path jitter as strokes and shapes
- Reproducible output: `--seed` for deterministic jitter
- Shape jittering: `rect`, `line`, `polyline`, `path`, `circle`, `ellipse`, `polygon` (latter three via Bezier approximation)

### Planned
- `md` pipeline expansion: support ` ```latex-render ` blocks and replace them with generated SVG/PNG cards in a companion Markdown output
- More screentone variants and (eventually) speed-line layout for manga
- Full theme styling for blueprint (currently basic)
- draw.io input path for `render`
- `convert` command (general format conversion)

## Release

`blueprinter` is prepared as a Rust CLI crate with:
- `cargo install blueprinter`
- GitHub Actions CI on pushes and pull requests
- a tag-driven GitHub Releases workflow for Linux, macOS, and Windows artifacts

The first public crate/release target is `v0.1.0`.

### Font Resolution

Text in the input SVG is flattened to glyph outline paths via `usvg` (#4) before any styling runs, so fonts are resolved up-front. blueprinter loads the host's system fonts so any `font-family` referenced in the input SVG (e.g. `Arial`, `Helvetica`) resolves. If the requested face is not installed, `usvg` falls back to whatever the fontdb can match.

The `--font-family` CLI flag applies again: its value is written onto every `<text>` element's `font-family` (attribute and `style` declaration) before glyph-path flattening, so `usvg` resolves glyphs with that family first. It takes precedence over a theme's built-in font stack (e.g. chalk's handwriting stack). The requested family still has to resolve through the font database (via `--font-dir`, or the system font database); if no face in the stack is installed, `usvg` falls back to whatever the fontdb can match.

For cross-platform reproducibility, pass `--font-dir <path>` to load every `.ttf` / `.otf` in a directory into the fontdb. This is the recommended way to pin specific fonts:

```bash
blueprinter transform -i input.svg -o output.png \
  --font-dir ./fonts
```

The repo-level `fonts/` directory is reserved for future built-in bundling; see `fonts/README.md` for license-compatible OFL fonts that fit each theme.

### Known Limitations
- The debug-only SVG output does not preserve XML declarations, comments, processing instructions, doctypes, or CDATA boundaries
- Symbols and definitions under `defs`/`symbol`/`marker` are preserved without jitter

## Documentation

- [Overview](docs/overview.md)
- [Roadmap](docs/roadmap.md)
- [Fonts](fonts/README.md)
- [Changelog](CHANGELOG.md)

## Contributing

Issues and pull requests are welcome. Contributions are under the MIT License.

## Author

kako-jun

- https://llll-ll.com
- https://github.com/kako-jun

## License

[MIT](LICENSE)

Third-party materials (code, fonts, images, data) remain under their own licenses.
