//! Shared test harness utilities for Forgum opaque-box integration tests.
//!
//! Provides isolated command execution, tempfile configuration managers,
//! ANSI escape stripping, and line ending normalization for cross-platform
//! deterministic assertions.

#![allow(dead_code)]

use assert_cmd::Command;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// Represents an isolated test execution environment.
/// Keeps a unique temporary directory for configuration so user files are never touched.
pub struct TestEnv {
    dir: TempDir,
    config_path: PathBuf,
}

impl TestEnv {
    /// Creates a new isolated test environment with an empty JSON config file.
    pub fn new() -> Self {
        let dir = tempfile::tempdir().expect("create tempdir for TestEnv");
        let config_path = dir.path().join("config.json");
        fs::write(&config_path, "{}").expect("write empty config.json");
        Self { dir, config_path }
    }

    /// Creates a new isolated test environment with custom configuration content.
    pub fn with_config(content: &str, extension: &str) -> Self {
        let dir = tempfile::tempdir().expect("create tempdir for TestEnv");
        let config_path = dir.path().join(format!("config.{}", extension));
        fs::write(&config_path, content).expect("write custom config file");
        Self { dir, config_path }
    }

    /// Returns a reference to the temporary directory path.
    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    /// Returns the path to the configuration file.
    pub fn config_path(&self) -> &Path {
        &self.config_path
    }

    /// Prepares an `assert_cmd::Command` targeting the `forgum` binary with isolated environment.
    pub fn cmd(&self) -> Command {
        let mut cmd = Command::cargo_bin("forgum").expect("find forgum binary");
        cmd.env("FORGUM_CONFIG", &self.config_path);
        // Isolate daemon/pane state: parallel test binaries sharing the real
        // runtime dir make PaneGuard forward or exit non-zero intermittently.
        let _ = fs::create_dir_all(self.dir.path().join("runtime"));
        let _ = fs::create_dir_all(self.dir.path().join("logs"));
        cmd.env("FORGUM_RUNTIME", self.dir.path().join("runtime"));
        cmd.env("FORGUM_LOG", self.dir.path().join("logs"));
        cmd.env("CI", "1");
        cmd
    }
}

impl Default for TestEnv {
    fn default() -> Self {
        Self::new()
    }
}

/// Constructs an isolated `assert_cmd::Command` invoking `forgum`.
/// Automatically sets `FORGUM_CONFIG` to an isolated dummy config file
/// so that running commands never modify or read the user's real configuration.
pub fn forgum_cmd() -> Command {
    let mut cmd = Command::cargo_bin("forgum").expect("cargo_bin forgum");
    let temp_config = std::env::temp_dir().join(format!(
        "forgum_test_isolated_{}_{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = fs::write(&temp_config, "{}");
    cmd.env("FORGUM_CONFIG", &temp_config);
    // Per-invocation runtime/log roots: concurrent e2e tests must never share
    // daemon.json or the control socket (PaneGuard would intermittently make
    // one invocation exit non-zero).
    let temp_runtime = std::env::temp_dir().join(format!(
        "forgum_test_runtime_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = fs::create_dir_all(&temp_runtime);
    let _ = fs::create_dir_all(temp_runtime.join("logs"));
    cmd.env("FORGUM_RUNTIME", &temp_runtime);
    cmd.env("FORGUM_LOG", temp_runtime.join("logs"));
    cmd.env("CI", "1");
    cmd
}

/// Normalizes CRLF and CR newlines to standard LF for deterministic multi-line comparisons.
pub fn normalize_newlines(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

/// Strips ANSI escape sequences and VT control codes from terminal output.
pub fn strip_ansi(s: &str) -> String {
    forgum_platform::encoding::strip_ansi_and_controls(s)
}
