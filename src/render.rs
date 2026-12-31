//! Mermaid → SVG bridge using the external `mmdc` (mermaid-cli) command.
//!
//! blueprinter does not parse Mermaid itself — that would duplicate years of
//! upstream work. Instead it shells out to `mmdc`, which must be on `PATH`.
//! Install via: `npm install -g @mermaid-js/mermaid-cli`.
//!
//! The bridge is in-memory (#9): the Mermaid source is written to `mmdc`'s
//! stdin (`-i -`) and the rendered SVG is read back from its stdout
//! (`-o - -e svg`). No temporary files are created.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Debug)]
pub enum RenderError {
    /// `mmdc` is not on PATH. Includes installation hint.
    MmdcNotFound,
    /// `mmdc` ran but exited non-zero. Carries stderr.
    MmdcFailed(String),
    /// I/O around spawning `mmdc` or reading its output failed.
    Io(String),
}

impl std::fmt::Display for RenderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RenderError::MmdcNotFound => write!(
                f,
                "mmdc (Mermaid CLI) was not found on PATH, so Mermaid input cannot be rendered. \
Install it with: npm install -g @mermaid-js/mermaid-cli — \
then check that `mmdc --version` works and try again."
            ),
            RenderError::MmdcFailed(msg) => write!(f, "mmdc failed: {msg}"),
            RenderError::Io(msg) => write!(f, "I/O error: {msg}"),
        }
    }
}

impl std::error::Error for RenderError {}

/// Options forwarded verbatim to `mmdc` (#9).
///
/// `background_color` defaults to `transparent` so blueprinter's theme
/// background (chalkboard, navy, paper, …) shows through after
/// `transform_svg` runs — the same behaviour the previous file-based
/// bridge hard-coded with `-b transparent`.
#[derive(Debug, Clone, PartialEq)]
pub struct MmdcOptions {
    /// `mmdc -t / --theme`: Mermaid theme (`default`, `forest`, `dark`,
    /// `neutral`, …). `None` leaves mmdc's own default in place.
    pub theme: Option<String>,
    /// `mmdc -b / --backgroundColor`: background colour, or `transparent`.
    pub background_color: Option<String>,
    /// `mmdc -w / --width`: diagram width in pixels.
    pub width: Option<u32>,
    /// `mmdc -H / --height`: diagram height in pixels.
    pub height: Option<u32>,
    /// `mmdc -s / --scale`: mmdc's own scale factor.
    pub scale: Option<f64>,
}

impl Default for MmdcOptions {
    fn default() -> Self {
        Self {
            theme: None,
            background_color: Some("transparent".to_string()),
            width: None,
            height: None,
            scale: None,
        }
    }
}

/// Builds the `mmdc` argument vector for `options`.
///
/// Input is always stdin (`-i -`) and output is always stdout as SVG
/// (`-o - -e svg`) so the SVG can be received in memory.
pub fn build_mmdc_args(options: &MmdcOptions) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-i".into(),
        "-".into(),
        "-o".into(),
        "-".into(),
        "-e".into(),
        "svg".into(),
    ];
    if let Some(theme) = &options.theme {
        args.push("-t".into());
        args.push(theme.clone());
    }
    if let Some(bg) = &options.background_color {
        args.push("-b".into());
        args.push(bg.clone());
    }
    if let Some(width) = options.width {
        args.push("-w".into());
        args.push(width.to_string());
    }
    if let Some(height) = options.height {
        args.push("-H".into());
        args.push(height.to_string());
    }
    if let Some(scale) = options.scale {
        args.push("-s".into());
        args.push(scale.to_string());
    }
    args
}

/// Returns `true` when `path` names a Mermaid source file by extension
/// (`.mmd` / `.mermaid`, case-insensitive). Used for automatic input
/// detection (#9): `transform` routes such files through `mmdc` first.
pub fn is_mermaid_input(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase())
            .as_deref(),
        Some("mmd") | Some("mermaid")
    )
}

/// Renders a Mermaid source string to SVG by invoking `mmdc`.
pub fn mermaid_to_svg(source: &str) -> Result<String, RenderError> {
    mermaid_to_svg_with_options(source, &MmdcOptions::default())
}

/// Renders a Mermaid source string to SVG with explicit `mmdc` options.
pub fn mermaid_to_svg_with_options(
    source: &str,
    options: &MmdcOptions,
) -> Result<String, RenderError> {
    mermaid_to_svg_with_runner(source, options, run_mmdc)
}

/// Renders via an injectable `mmdc` runner.
///
/// The runner receives the built argument vector and the Mermaid source
/// (which the real runner feeds to `mmdc` on stdin) and returns the SVG
/// read from `mmdc`'s stdout. Tests substitute the runner to verify the
/// success, not-found, and failure paths without a real `mmdc` install.
pub fn mermaid_to_svg_with_runner<F>(
    source: &str,
    options: &MmdcOptions,
    runner: F,
) -> Result<String, RenderError>
where
    F: FnOnce(&[String], &str) -> Result<String, RenderError>,
{
    let args = build_mmdc_args(options);
    runner(&args, source)
}

/// Real `mmdc` runner: spawns `mmdc`, writes `source` to its stdin on a
/// helper thread (so a large SVG on stdout cannot deadlock against a
/// full stdin pipe), and collects the SVG from stdout in memory.
fn run_mmdc(args: &[String], source: &str) -> Result<String, RenderError> {
    let mut child = Command::new("mmdc")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                RenderError::MmdcNotFound
            } else {
                RenderError::Io(e.to_string())
            }
        })?;

    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| RenderError::Io("failed to open mmdc stdin".to_string()))?;
    let source_owned = source.to_string();
    let writer = std::thread::spawn(move || stdin.write_all(source_owned.as_bytes()));

    let output = child
        .wait_with_output()
        .map_err(|e| RenderError::Io(e.to_string()))?;
    // Collect the writer thread's result instead of discarding it.
    // A broken pipe on the writer side just means mmdc exited early; the
    // exit status / stderr below carries the useful diagnostic, so that
    // case stays ignored. Any other write error (or a writer panic) is
    // only detectable / meaningful when mmdc itself succeeded — then the
    // source may have been truncated, so surface it as an I/O error
    // instead of silently returning a possibly incomplete render.
    let writer_result = writer.join();

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let msg = if stderr.is_empty() {
            format!("mmdc exited with {} (no stderr output)", output.status)
        } else {
            format!("mmdc exited with {}: {}", output.status, stderr)
        };
        return Err(RenderError::MmdcFailed(msg));
    }

    match writer_result {
        Ok(Ok(_)) => {}
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::BrokenPipe => {}
        Ok(Err(e)) => {
            return Err(RenderError::Io(format!(
                "failed to write Mermaid source to mmdc stdin: {e}"
            )));
        }
        Err(_) => {
            return Err(RenderError::Io(
                "mmdc stdin writer thread panicked".to_string(),
            ));
        }
    }

    if output.stdout.iter().all(|b| b.is_ascii_whitespace()) {
        return Err(RenderError::MmdcFailed(
            "mmdc exited with success but produced no output (empty stdout)".to_string(),
        ));
    }

    String::from_utf8(output.stdout)
        .map_err(|e| RenderError::Io(format!("mmdc output was not valid UTF-8: {e}")))
}

/// Extracts every ` ```mermaid ` fenced code block from a Markdown source,
/// in document order. Other fenced code blocks are skipped. Unclosed blocks
/// at end-of-file are dropped silently — the input was malformed.
///
/// The line-by-line state machine handles the common cases: 3-backtick
/// fences, info-string variants (`mermaid`, `mermaid `, `mermaid foo`),
/// non-mermaid fences in between. It does not handle indented code blocks
/// or `~~~` fences (rare in mermaid contexts).
pub fn extract_mermaid_blocks(md: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut state = ExtractState::Outside;
    for line in md.lines() {
        state = advance(state, line, &mut blocks);
    }
    blocks
}

enum ExtractState {
    Outside,
    InMermaid(String),
    InOther,
}

fn advance(state: ExtractState, line: &str, blocks: &mut Vec<String>) -> ExtractState {
    let trimmed = line.trim_start();
    let is_fence = trimmed.starts_with("```");
    match state {
        ExtractState::Outside => {
            if is_fence {
                let info = trimmed[3..].trim();
                if info == "mermaid" || info.starts_with("mermaid ") {
                    ExtractState::InMermaid(String::new())
                } else {
                    ExtractState::InOther
                }
            } else {
                ExtractState::Outside
            }
        }
        ExtractState::InMermaid(mut buf) => {
            if is_fence {
                blocks.push(buf);
                ExtractState::Outside
            } else {
                if !buf.is_empty() {
                    buf.push('\n');
                }
                buf.push_str(line);
                ExtractState::InMermaid(buf)
            }
        }
        ExtractState::InOther => {
            if is_fence {
                ExtractState::Outside
            } else {
                ExtractState::InOther
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn mmdc_not_found_message_includes_install_hint() {
        let err = RenderError::MmdcNotFound;
        let msg = err.to_string();
        assert!(msg.contains("npm install"));
        assert!(msg.contains("mermaid-cli"));
        assert!(msg.contains("mmdc"));
    }

    #[test]
    fn mmdc_failed_carries_stderr() {
        let err = RenderError::MmdcFailed("bad syntax at line 3".to_string());
        assert!(err.to_string().contains("bad syntax at line 3"));
    }

    #[test]
    fn default_args_use_stdin_stdout_and_transparent_background() {
        let args = build_mmdc_args(&MmdcOptions::default());
        assert_eq!(
            args,
            vec!["-i", "-", "-o", "-", "-e", "svg", "-b", "transparent"]
        );
    }

    #[test]
    fn args_forward_theme_and_background_color() {
        let options = MmdcOptions {
            theme: Some("dark".to_string()),
            background_color: Some("#1a1a2e".to_string()),
            ..MmdcOptions::default()
        };
        let args = build_mmdc_args(&options);
        let theme_at = args.iter().position(|a| a == "-t").unwrap();
        assert_eq!(args[theme_at + 1], "dark");
        let bg_at = args.iter().position(|a| a == "-b").unwrap();
        assert_eq!(args[bg_at + 1], "#1a1a2e");
        // The default transparent background must not also be emitted.
        assert_eq!(args.iter().filter(|a| *a == "-b").count(), 1);
    }

    #[test]
    fn args_forward_width_height_and_scale() {
        let options = MmdcOptions {
            width: Some(800),
            height: Some(600),
            scale: Some(2.0),
            ..MmdcOptions::default()
        };
        let args = build_mmdc_args(&options);
        assert!(args.windows(2).any(|w| w == ["-w", "800"]));
        assert!(args.windows(2).any(|w| w == ["-H", "600"]));
        assert!(args.windows(2).any(|w| w == ["-s", "2"]));
    }

    #[test]
    fn args_omit_unset_options() {
        let options = MmdcOptions {
            theme: None,
            background_color: None,
            width: None,
            height: None,
            scale: None,
        };
        let args = build_mmdc_args(&options);
        assert_eq!(args, vec!["-i", "-", "-o", "-", "-e", "svg"]);
    }

    #[test]
    fn runner_success_returns_svg_and_receives_source_and_args() {
        let seen = RefCell::new((Vec::new(), String::new()));
        let svg = mermaid_to_svg_with_runner(
            "graph LR; A-->B",
            &MmdcOptions {
                theme: Some("forest".to_string()),
                ..MmdcOptions::default()
            },
            |args, source| {
                *seen.borrow_mut() = (args.to_vec(), source.to_string());
                Ok("<svg>ok</svg>".to_string())
            },
        )
        .unwrap();
        assert_eq!(svg, "<svg>ok</svg>");
        let (args, source) = seen.into_inner();
        assert_eq!(source, "graph LR; A-->B");
        assert!(args.windows(2).any(|w| w == ["-t", "forest"]));
        assert!(args.windows(2).any(|w| w == ["-i", "-"]));
        assert!(args.windows(2).any(|w| w == ["-o", "-"]));
    }

    #[test]
    fn runner_not_found_propagates_as_mmdc_not_found() {
        let err = mermaid_to_svg_with_runner("graph LR; A-->B", &MmdcOptions::default(), |_, _| {
            Err(RenderError::MmdcNotFound)
        })
        .unwrap_err();
        assert!(matches!(err, RenderError::MmdcNotFound));
        assert!(err
            .to_string()
            .contains("npm install -g @mermaid-js/mermaid-cli"));
    }

    #[test]
    fn runner_failure_propagates_stderr() {
        let err = mermaid_to_svg_with_runner("graph LR; A-->B", &MmdcOptions::default(), |_, _| {
            Err(RenderError::MmdcFailed("Parse error on line 1".to_string()))
        })
        .unwrap_err();
        assert!(err.to_string().contains("Parse error on line 1"));
    }

    #[test]
    fn real_runner_reports_not_found_when_mmdc_missing() {
        // Only meaningful on hosts without mmdc; skip when one is installed
        // (there a trivially invalid source would fail differently).
        if Command::new("mmdc")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
        {
            return;
        }
        let err = mermaid_to_svg("graph LR; A-->B").unwrap_err();
        assert!(matches!(err, RenderError::MmdcNotFound), "got: {err}");
    }

    #[test]
    fn is_mermaid_input_matches_mmd_and_mermaid_case_insensitively() {
        assert!(is_mermaid_input(Path::new("diagram.mmd")));
        assert!(is_mermaid_input(Path::new("diagram.mermaid")));
        assert!(is_mermaid_input(Path::new("diagram.MMD")));
        assert!(is_mermaid_input(Path::new("/tmp/a/b/diagram.Mermaid")));
    }

    #[test]
    fn is_mermaid_input_rejects_svg_and_other_extensions() {
        assert!(!is_mermaid_input(Path::new("diagram.svg")));
        assert!(!is_mermaid_input(Path::new("diagram.md")));
        assert!(!is_mermaid_input(Path::new("diagram")));
        assert!(!is_mermaid_input(Path::new("-")));
    }

    #[test]
    fn extract_returns_empty_when_no_mermaid_blocks() {
        let md = "# Title\n\nSome prose.\n\n```rust\nfn main() {}\n```\n";
        assert!(extract_mermaid_blocks(md).is_empty());
    }

    #[test]
    fn extract_picks_single_block() {
        let md = "Intro.\n\n```mermaid\ngraph LR\n  A-->B\n```\n\nOutro.\n";
        let blocks = extract_mermaid_blocks(md);
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0], "graph LR\n  A-->B");
    }

    #[test]
    fn extract_picks_multiple_blocks_in_order() {
        let md = "\
```mermaid
graph LR
  A-->B
```

Some text.

```mermaid
sequenceDiagram
  Alice->>Bob: hi
```
";
        let blocks = extract_mermaid_blocks(md);
        assert_eq!(blocks.len(), 2);
        assert!(blocks[0].contains("A-->B"));
        assert!(blocks[1].contains("Alice->>Bob"));
    }

    #[test]
    fn extract_skips_non_mermaid_fences_between_blocks() {
        let md = "\
```mermaid
graph TD; X-->Y
```

```python
print('not mermaid')
```

```mermaid
graph TD; P-->Q
```
";
        let blocks = extract_mermaid_blocks(md);
        assert_eq!(blocks.len(), 2);
        assert!(blocks[0].contains("X-->Y"));
        assert!(blocks[1].contains("P-->Q"));
        assert!(!blocks.iter().any(|b| b.contains("not mermaid")));
    }

    #[test]
    fn extract_drops_unclosed_block() {
        // Malformed: opening fence with no close. Expect zero blocks.
        let md = "```mermaid\ngraph LR; A-->B\n";
        assert!(extract_mermaid_blocks(md).is_empty());
    }

    #[test]
    fn extract_accepts_info_string_with_extra_args() {
        // Some markdown variants allow `mermaid {theme=dark}` etc. Treat any
        // info string starting with "mermaid " as a mermaid block.
        let md = "```mermaid theme=dark\ngraph LR; A-->B\n```\n";
        let blocks = extract_mermaid_blocks(md);
        assert_eq!(blocks.len(), 1);
    }
}
