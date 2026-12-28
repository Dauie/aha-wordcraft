//! Explicit control is checked before startup; inherited control never grants access.

use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

fn app(args: &[&str], port_variable: Option<&str>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_wordcraft"));
    command.env_remove("WORDCRAFT_CONTROL_PORT");
    if let Some(port) = port_variable {
        command.env("WORDCRAFT_CONTROL_PORT", port);
    }
    let mut child = command
        .args(args)
        // With no display, an app that tries to open a window fails at once instead.
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .env("WORDCRAFT_NO_PREFS", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("wordcraft {args:?} was still running after 30 s: it started the app");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    child.wait_with_output().unwrap()
}

const REFUSED_VARIABLE: &str =
    "Aha Inkwell: Unset inherited control, configuration or profile variables before opening this edition.\n";

#[test]
fn a_bad_port_is_an_error_naming_it() {
    let cases: [&[&str]; 4] = [&["--control", "abc"], &["--control", "0"], &["--control"], &["--control", "--sample"]];
    for args in cases {
        let out = app(args, None);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{args:?}: stderr: {stderr}");
        assert!(stderr.contains("--control"), "{args:?}: stderr: {stderr}");
    }
}

#[test]
fn a_flag_after_control_is_read_as_a_flag() {
    let out = app(&["--control", "--version"], None);
    let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "status {:?}, stderr: {stderr}", out.status);
    assert!(stdout.starts_with("aha-inkwell "), "stdout: {stdout}");
}

#[test]
fn control_with_an_explicit_port_still_refuses_inherited_authority() {
    for args in [&["--control", "7981"][..], &["--control=7981"]] {
        let out = app(args, Some("7981"));
        assert_eq!(out.status.code(), Some(2));
        assert_eq!(String::from_utf8_lossy(&out.stderr), REFUSED_VARIABLE);
        assert!(out.stdout.is_empty());
    }
}

#[test]
fn the_control_variable_alone_is_refused_too() {
    let out = app(&["--version"], Some("7981"));
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(String::from_utf8_lossy(&out.stderr), REFUSED_VARIABLE);
    assert!(out.stdout.is_empty());
}
