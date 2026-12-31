//! #9: Mermaid (`.mmd`) direct input — in-memory `mmdc` bridge.
//!
//! `mmdc` is not installed in every environment (including CI sandboxes
//! without Node), so these tests substitute the runner instead of
//! invoking the real binary. The real-runner not-found path is covered
//! by a unit test in `src/render.rs` that self-skips when `mmdc` exists.

use std::path::Path;

use blueprinter::render::{
    build_mmdc_args, is_mermaid_input, mermaid_to_svg_with_runner, MmdcOptions, RenderError,
};

#[test]
fn mmd_extension_is_auto_detected() {
    assert!(is_mermaid_input(Path::new("flowchart.mmd")));
    assert!(is_mermaid_input(Path::new("flowchart.mermaid")));
    assert!(!is_mermaid_input(Path::new("flowchart.svg")));
}

#[test]
fn svg_is_received_in_memory_from_runner() {
    let svg = mermaid_to_svg_with_runner(
        "graph TD; A-->B",
        &MmdcOptions::default(),
        |args, source| {
            // The bridge must ask mmdc for stdin → stdout SVG, never files.
            assert!(args.windows(2).any(|w| w == ["-i", "-"]));
            assert!(args.windows(2).any(|w| w == ["-o", "-"]));
            assert_eq!(source, "graph TD; A-->B");
            Ok("<svg><path d=\"M0 0\"/></svg>".to_string())
        },
    )
    .unwrap();
    assert!(svg.starts_with("<svg>"));
}

#[test]
fn mmdc_theme_and_background_color_are_forwarded() {
    let options = MmdcOptions {
        theme: Some("dark".to_string()),
        background_color: Some("#000000".to_string()),
        ..MmdcOptions::default()
    };
    let args = build_mmdc_args(&options);
    assert!(args.windows(2).any(|w| w == ["-t", "dark"]));
    assert!(args.windows(2).any(|w| w == ["-b", "#000000"]));
}

#[test]
fn missing_mmdc_yields_friendly_error() {
    let err = mermaid_to_svg_with_runner("graph TD; A-->B", &MmdcOptions::default(), |_, _| {
        Err(RenderError::MmdcNotFound)
    })
    .unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("mmdc"), "message should name mmdc: {msg}");
    assert!(
        msg.contains("npm install -g @mermaid-js/mermaid-cli"),
        "message should explain how to install mmdc: {msg}"
    );
}
