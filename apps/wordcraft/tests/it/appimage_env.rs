//! A WordCraft started by an AppImage app inherits that app's `APPIMAGE`, which the self-update
//! would take for this copy's file and replace (#5653). The real program, started both ways.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

const NOTICE: &str = "ignoring the AppImage";

/// A folder of its own for one test, removed when it ends.
struct Tmp(PathBuf);

impl Tmp {
    /// An empty folder named after `test` and this process, made afresh.
    fn new(test: &str) -> Tmp {
        let dir = std::env::temp_dir().join(format!("wordcraft-appimage-it-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Tmp(dir)
    }
}

impl Drop for Tmp {
    /// Removes the folder and what the test left in it.
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The real app with `args`, as an AppImage app with `appimage` mounted at `appdir` would start it.
fn command(args: &[OsString], appimage: &Path, appdir: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_wordcraft"));
    command
        .args(args)
        .env("APPIMAGE", appimage)
        .env("APPDIR", appdir)
        .env("ARGV0", "other-app")
        .env("OWD", "/")
        // With no display, an app that tries to open a window fails at once instead.
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .env_remove("WORDCRAFT_CONTROL_PORT")
        .env("WORDCRAFT_NO_PREFS", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// Runs it and waits up to 30 s for it to exit (with no display it can't open a window).
fn app(args: &[OsString], appimage: &Path, appdir: &Path) -> Output {
    let mut child = command(args, appimage, appdir).spawn().unwrap();
    // A start-over that kept the variables would start over for ever, and end here.
    let deadline = Instant::now() + Duration::from_secs(30);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("wordcraft {args:?} was still running after 30 s");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    child.wait_with_output().unwrap()
}

/// The notice comes once: the program it started over as no longer sees the variables.
/// `--version` alone is answered before this check, so the tests here pass another option too.
#[test]
fn another_programs_variables_are_dropped_once_and_the_program_carries_on() {
    let tmp = Tmp::new("dropped");
    let other = tmp.0.join("other-app.AppImage");
    std::fs::write(&other, b"another program").unwrap();
    let out = app(&["--sample".into(), "--version".into()], &other, &tmp.0);
    let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "status {:?}, stderr: {stderr}", out.status);
    assert!(stdout.starts_with("aha-inkwell "), "stdout: {stdout}");
    assert_eq!(stderr.matches(NOTICE).count(), 1, "stderr: {stderr}");
    assert!(stderr.contains("other-app.AppImage"), "stderr: {stderr}");
    assert_eq!(std::fs::read(&other).unwrap(), b"another program");
}

/// Arguments reach the program it starts over as byte for byte, even one that isn't Unicode. A full
/// pipe holds the started-over program at its help text, so the kernel can be asked what it was given.
#[test]
fn starting_over_keeps_the_arguments() {
    let tmp = Tmp::new("args");
    let args: [OsString; 3] = ["--sample".into(), OsString::from_vec(b"caf\xe9.docx".to_vec()), "--help".into()];
    let (mut from_app, mut to_test) = std::io::pipe().unwrap();
    let filler = [b'.'; 65536]; // a pipe's capacity on Linux
    to_test.write_all(&filler).unwrap();
    let mut child = command(&args, &tmp.0.join("gone"), &tmp.0).stdout(to_test).spawn().unwrap();
    let proc = PathBuf::from(format!("/proc/{}", child.id()));
    let deadline = Instant::now() + Duration::from_secs(30);
    let given = loop {
        let environ = std::fs::read(proc.join("environ")).unwrap_or_default();
        let has = |name: &[u8]| environ.split(|b| *b == 0).any(|v| v.starts_with(name));
        // Blocked writing to the pipe, without the other program's variables: it has started over.
        let waiting = std::fs::read_to_string(proc.join("wchan")).is_ok_and(|w| w.contains("pipe_write"));
        if waiting && has(b"WORDCRAFT_NO_PREFS=") && !has(b"APPIMAGE=") {
            break std::fs::read(proc.join("cmdline")).unwrap();
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("wordcraft did not start over and wait at its help text within 30 s");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut stdout = Vec::new();
    from_app.read_to_end(&mut stdout).unwrap();
    let out = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "status {:?}, stderr: {stderr}", out.status);
    assert_eq!(stderr.matches(NOTICE).count(), 1, "stderr: {stderr}");
    assert!(stdout[filler.len()..].starts_with(b"Aha Inkwell\n"));
    let given: Vec<&[u8]> = given.strip_suffix(b"\0").unwrap().split(|b| *b == 0).skip(1).collect();
    assert_eq!(given, args.iter().map(|a| a.as_bytes()).collect::<Vec<_>>());
}

/// Its own image's variables stay, or the self-update couldn't find the file to replace.
#[test]
fn its_own_images_variables_stay() {
    let exe = Path::new(env!("CARGO_BIN_EXE_wordcraft")).canonicalize().unwrap();
    let mount = exe.parent().unwrap();
    let out = app(&["--sample".into(), "--version".into()], &mount.join("WordCraft.AppImage"), mount);
    let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "status {:?}, stderr: {stderr}", out.status);
    assert!(stdout.starts_with("aha-inkwell "), "stdout: {stdout}");
    assert!(!stderr.contains(NOTICE), "stderr: {stderr}");
}
