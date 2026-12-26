//! This edition refuses `--control` and its variables before the window opens, whatever the port.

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

const REFUSED_ARGUMENT: &str =
    "Aha Inkwell: Remove the launcher, portable, control or profile arguments. This edition selects its own settings.\n";
const REFUSED_VARIABLE: &str =
    "Aha Inkwell: Unset inherited control, configuration or profile variables before opening this edition.\n";

/// A good port is refused like a bad or missing one, and a flag after `--control` changes nothing.
#[test]
fn control_is_refused_with_any_port() {
    let cases: [&[&str]; 7] = [
        &["--control", "7981"],
        &["--control=7981"],
        &["--control", "abc"],
        &["--control", "0"],
        &["--control"],
        &["--control", "--sample"],
        &["--control", "--version"],
    ];
    for args in cases {
        for variable in [None, Some("7981")] {
            let out = app(args, variable);
            assert_eq!(out.status.code(), Some(2), "{args:?} {variable:?}");
            assert_eq!(String::from_utf8_lossy(&out.stderr), REFUSED_ARGUMENT, "{args:?} {variable:?}");
            assert!(out.stdout.is_empty(), "{args:?} {variable:?}");
        }
    }
}

#[test]
fn the_control_variable_alone_is_refused_too() {
    let out = app(&["--version"], Some("7981"));
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(String::from_utf8_lossy(&out.stderr), REFUSED_VARIABLE);
    assert!(out.stdout.is_empty());
}
