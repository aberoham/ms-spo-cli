//! What the binary does when nobody reads its output any more.
//!
//! This has a program of its own, with one test. On macOS a pipe is made first
//! and closed to child processes a moment later, and a process that another
//! test starts in between keeps the reading end open. The write then succeeds.

use std::process::Command;

/// A pipe whose reading end is already closed makes every write fail with
/// a broken pipe, as when the reader of `spo ... | head` has exited.
#[test]
fn a_failed_stdout_write_exits_1() {
    for args in [
        &["version", "--json"][..],
        &["version"][..],
        &["--help"][..],
    ] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let mut command = Command::new(assert_cmd::cargo::cargo_bin!("spo"));
        // The shell that runs the tests must not change the result.
        for (name, _) in std::env::vars_os() {
            // Windows does not tell `spo_json` from `SPO_JSON`.
            if name
                .to_string_lossy()
                .to_ascii_uppercase()
                .starts_with("SPO_")
            {
                command.env_remove(name);
            }
        }
        let output = command.args(args).stdout(writer).output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(
            stderr.starts_with("Error: could not write to standard output: "),
            "{args:?}: {stderr}"
        );
        assert_eq!(stderr.lines().count(), 1, "{args:?}: {stderr}");
    }
}
