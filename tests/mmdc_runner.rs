//! #9 review follow-up: the real `run_mmdc` runner's success path was
//! only covered indirectly through injectable fake runners. These tests
//! exercise the real runner end-to-end by putting a fake `mmdc` shell
//! script on `PATH`.
//!
//! Unix only: on other platforms the whole file is compiled out
//! (self-skip). Tests in this file mutate the process `PATH`, so they
//! are serialised through a shared lock.
#![cfg(unix)]

use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};

use blueprinter::render::{mermaid_to_svg, RenderError};

fn path_lock() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Installs `script` as an executable named `mmdc` in a fresh temp dir
/// prepended to `PATH`. Restores `PATH` and removes the dir on drop.
struct FakeMmdc {
    dir: PathBuf,
    original_path: Option<OsString>,
}

impl FakeMmdc {
    fn install(test_name: &str, script: &str) -> Self {
        if !PathBuf::from("/bin/sh").exists() {
            panic!("/bin/sh is required for the fake mmdc script");
        }
        let dir = std::env::temp_dir().join(format!(
            "blueprinter-fake-mmdc-{}-{test_name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("mmdc");
        fs::write(&exe, script).unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();

        let original_path = std::env::var_os("PATH");
        let mut paths = vec![dir.clone()];
        if let Some(orig) = &original_path {
            paths.extend(std::env::split_paths(orig));
        }
        std::env::set_var("PATH", std::env::join_paths(paths).unwrap());
        Self { dir, original_path }
    }
}

impl Drop for FakeMmdc {
    fn drop(&mut self) {
        match &self.original_path {
            Some(orig) => std::env::set_var("PATH", orig),
            None => std::env::remove_var("PATH"),
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn real_runner_success_via_fake_mmdc_on_path() {
    let _guard = path_lock();
    // Echo stdin back wrapped in an <svg> element: proves the source was
    // fed on stdin and stdout was collected as the SVG.
    let _fake = FakeMmdc::install(
        "success",
        "#!/bin/sh\nprintf '<svg>'\ncat\nprintf '</svg>'\n",
    );
    let svg = mermaid_to_svg("graph LR; A-->B").unwrap();
    assert_eq!(svg, "<svg>graph LR; A-->B</svg>");
}

#[test]
fn real_runner_failure_includes_status_and_stderr() {
    let _guard = path_lock();
    let _fake = FakeMmdc::install(
        "failure",
        "#!/bin/sh\ncat >/dev/null\necho 'fake mmdc boom' >&2\nexit 3\n",
    );
    let err = mermaid_to_svg("graph LR; A-->B").unwrap_err();
    assert!(matches!(err, RenderError::MmdcFailed(_)), "got: {err}");
    let msg = err.to_string();
    assert!(msg.contains("fake mmdc boom"), "got: {msg}");
    assert!(msg.contains("exit status: 3"), "got: {msg}");
}

#[test]
fn real_runner_failure_with_empty_stderr_mentions_status() {
    let _guard = path_lock();
    let _fake = FakeMmdc::install("failure-empty", "#!/bin/sh\ncat >/dev/null\nexit 2\n");
    let err = mermaid_to_svg("graph LR; A-->B").unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("exit status: 2"), "got: {msg}");
    assert!(msg.contains("no stderr"), "got: {msg}");
}

#[test]
fn real_runner_empty_stdout_on_success_is_mmdc_error() {
    let _guard = path_lock();
    let _fake = FakeMmdc::install("empty", "#!/bin/sh\ncat >/dev/null\nexit 0\n");
    let err = mermaid_to_svg("graph LR; A-->B").unwrap_err();
    assert!(matches!(err, RenderError::MmdcFailed(_)), "got: {err}");
    assert!(err.to_string().contains("mmdc"), "got: {err}");
}

#[test]
fn real_runner_handles_large_input_and_output() {
    let _guard = path_lock();
    // `cat` echoes stdin straight to stdout: with >1 MiB in flight both
    // directions, a runner that wrote stdin and read stdout sequentially
    // on one thread would deadlock on the pipe buffers. The real runner
    // writes stdin on a helper thread, so this completes.
    let _fake = FakeMmdc::install("large", "#!/bin/sh\ncat\n");
    let source = "graph LR; A-->B\n".repeat(70_000); // ~1.1 MiB
    assert!(source.len() > 1024 * 1024);
    let svg = mermaid_to_svg(&source).unwrap();
    assert_eq!(svg, source);
}
