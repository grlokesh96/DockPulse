use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dockpulse"))
        .args(args)
        .output()
        .expect("dockpulse should start")
}

fn assert_non_interactive(args: &[&str]) {
    let output = run(args);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("interactive terminal"), "stderr: {stderr}");
    assert!(stderr.contains("Run it in a terminal"), "stderr: {stderr}");
}

#[test]
fn help_works_with_redirected_output() {
    let output = run(&["--help"]);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("monitor"), "stdout: {stdout}");
    assert!(stdout.contains("demo"), "stdout: {stdout}");
}

#[test]
fn version_works_with_redirected_output() {
    let output = run(&["--version"]);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(env!("CARGO_PKG_VERSION")),
        "stdout: {stdout}"
    );
}

#[test]
fn unknown_flags_are_rejected() {
    let output = run(&["--not-a-real-flag"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--not-a-real-flag"), "stderr: {stderr}");
}

#[test]
fn interactive_commands_explain_non_interactive_use() {
    assert_non_interactive(&[]);
    assert_non_interactive(&["monitor"]);
    assert_non_interactive(&["demo"]);
}
