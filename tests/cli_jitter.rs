//! End-to-end tests for issue #22: the `transform` CLI jitter flags.
//!
//! The library-level tests in `tests/transform.rs` prove that a
//! `JitterConfig` changes `transform_svg` output. These tests close the
//! remaining gap: they run the actual `blueprinter` binary, so they prove
//! that the *CLI flags themselves* (`--jitter-amplitude`,
//! `--jitter-frequency`, `--jitter-stroke-width-var`, `--seed`) reach the
//! transform, that omitting them is equivalent to passing the documented
//! defaults explicitly, and that seeded runs are byte-for-byte
//! reproducible.
//!
//! Output is requested as SVG (`--format svg`) because it is the debug
//! intermediate that the jitter stage produces directly, without the
//! rasterizer in between.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

const INPUT_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100">
  <rect x="10" y="10" width="80" height="40" fill="none" stroke="black" stroke-width="2"/>
  <line x1="10" y1="80" x2="190" y2="80" stroke="black" stroke-width="2"/>
</svg>"##;

/// A fresh temporary directory for one test invocation.
fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "blueprinter-cli-jitter-{}-{label}-{n}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Run `blueprinter transform` with `--seed 42 --theme none
/// --format svg` plus `extra_args`, and return the output SVG text.
fn run_transform(label: &str, extra_args: &[&str]) -> String {
    let dir = temp_dir(label);
    let input = dir.join("in.svg");
    let output = dir.join("out.svg");
    fs::write(&input, INPUT_SVG).unwrap();

    let status = Command::new(env!("CARGO_BIN_EXE_blueprinter"))
        .args(["transform", "-i"])
        .arg(&input)
        .arg("-o")
        .arg(&output)
        .args(["--theme", "none", "--format", "svg", "--seed", "42"])
        .args(extra_args)
        .status()
        .expect("failed to spawn blueprinter");
    assert!(status.success(), "blueprinter transform failed: {status}");

    let out = fs::read_to_string(&output).unwrap();
    let _ = fs::remove_dir_all(&dir);
    out
}

#[test]
fn cli_omitted_jitter_flags_equal_explicit_defaults() {
    // Acceptance: omitting the flags keeps behaviour equivalent to
    // today. Today's behaviour is JitterConfig::default()
    // (amplitude 2.0, frequency 5.0, stroke_width_var 0.2), so passing
    // those values explicitly must produce identical output.
    let omitted = run_transform("omitted", &[]);
    let explicit = run_transform(
        "explicit-defaults",
        &[
            "--jitter-amplitude",
            "2.0",
            "--jitter-frequency",
            "5.0",
            "--jitter-stroke-width-var",
            "0.2",
        ],
    );
    assert_eq!(omitted, explicit);
}

#[test]
fn cli_seeded_runs_are_reproducible() {
    // Acceptance: seeded runs remain reproducible for the same SVG +
    // same config.
    let args = [
        "--jitter-amplitude",
        "3.5",
        "--jitter-frequency",
        "7",
        "--jitter-stroke-width-var",
        "0.4",
    ];
    let first = run_transform("repro-1", &args);
    let second = run_transform("repro-2", &args);
    assert_eq!(first, second);
}

#[test]
fn cli_amplitude_changes_output_and_zero_disables_wobble() {
    let none = run_transform("amp-zero", &["--jitter-amplitude", "0"]);
    let subtle = run_transform("amp-subtle", &["--jitter-amplitude", "0.5"]);
    let rough = run_transform("amp-rough", &["--jitter-amplitude", "4"]);
    assert_ne!(subtle, rough);
    assert_ne!(none, subtle);
    // With amplitude 0 a straight line keeps its exact coordinates:
    // it is still subdivided by frequency, but every intermediate
    // point stays on the original line (y = 80 throughout).
    assert!(
        none.contains(
            "M 10.000 80.000 L 46.000 80.000 L 82.000 80.000 \
             L 118.000 80.000 L 154.000 80.000 L 190.000 80.000"
        ),
        "amplitude 0 should leave the line unwobbled: {none}"
    );
}

#[test]
fn cli_frequency_changes_output_and_segment_count() {
    // A line is subdivided into `frequency` segments, so a higher
    // frequency must produce more `L` points in the jittered path.
    let low = run_transform("freq-low", &["--jitter-frequency", "1"]);
    let high = run_transform("freq-high", &["--jitter-frequency", "9"]);
    assert_ne!(low, high);
    assert!(
        high.matches(" L ").count() > low.matches(" L ").count(),
        "higher frequency should subdivide more: low={} high={}",
        low.matches(" L ").count(),
        high.matches(" L ").count()
    );
}

#[test]
fn cli_stroke_width_var_changes_output_and_zero_preserves_width() {
    let zero = run_transform("sw-zero", &["--jitter-stroke-width-var", "0"]);
    let varied = run_transform("sw-varied", &["--jitter-stroke-width-var", "0.6"]);
    assert_ne!(zero, varied);
    // With no variation the input stroke width (2) is kept exactly.
    assert!(
        zero.contains(r#"stroke-width="2.000""#),
        "stroke_width_var 0 should preserve stroke width: {zero}"
    );
}

#[test]
fn cli_each_jitter_flag_individually_changes_output() {
    // Acceptance: using different parameter values changes the output
    // in expected ways — checked per knob, not only for all three at
    // once, so a flag that silently stopped working would be caught.
    let baseline = run_transform("baseline", &[]);
    for (label, args) in [
        ("only-amplitude", &["--jitter-amplitude", "4"][..]),
        ("only-frequency", &["--jitter-frequency", "9"][..]),
        (
            "only-stroke-width",
            &["--jitter-stroke-width-var", "0.6"][..],
        ),
    ] {
        let changed = run_transform(label, args);
        assert_ne!(baseline, changed, "flag(s) {args:?} had no effect");
    }
}

#[test]
fn cli_help_lists_jitter_flags_and_seed() {
    let output = Command::new(env!("CARGO_BIN_EXE_blueprinter"))
        .args(["transform", "--help"])
        .output()
        .expect("failed to spawn blueprinter");
    assert!(output.status.success());
    let help = String::from_utf8(output.stdout).unwrap();
    for flag in [
        "--seed",
        "--jitter-amplitude",
        "--jitter-frequency",
        "--jitter-stroke-width-var",
    ] {
        assert!(
            help.contains(flag),
            "transform --help is missing {flag}:\n{help}"
        );
    }
    // The documented defaults are part of the help text, so users can
    // reproduce the omitted-flag behaviour explicitly. Check each
    // default inside its own flag's help section, not just anywhere in
    // the full text: e.g. "0.2" also appears in the stroke-width-var
    // example prose, so a whole-text search would still pass if that
    // flag's own `[default: 0.2]` line disappeared.
    for (flag, default) in [
        ("--jitter-amplitude", "2.0"),
        ("--jitter-frequency", "5.0"),
        ("--jitter-stroke-width-var", "0.2"),
    ] {
        let start = help
            .find(flag)
            .unwrap_or_else(|| panic!("transform --help is missing {flag}:\n{help}"));
        let rest = &help[start + flag.len()..];
        // A help section ends where the next option section begins.
        let end = ["\n      --", "\n  -"]
            .iter()
            .filter_map(|marker| rest.find(marker))
            .min()
            .unwrap_or(rest.len());
        let section = &rest[..end];
        assert!(
            section.contains(&format!("[default: {default}]")),
            "transform --help should show [default: {default}] for {flag}, section was:\n{section}"
        );
    }
}
