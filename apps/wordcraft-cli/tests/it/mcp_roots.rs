//! `aha-inkwell-cli mcp` must not escape its headless roots or inherit a window from a launcher.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};

/// An exclusively created folder holding `in` (the read root, with `a.txt`), `out` (the write
/// root) and `outside` (with `secret.txt`). Removed on drop, even when an assertion fails.
struct Folders(PathBuf);

impl Folders {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let base = loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("wc-cli-mcp-roots-{tag}-{}-{n}", std::process::id()));
            // `create_dir` fails when the path exists, so a leftover or a planted folder is never reused. Any
            // other failure (no temp folder, no permission) fails every name: report it instead of looping.
            match std::fs::create_dir(&dir) {
                Ok(()) => break dir,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => panic!("scratch folder {}: {e}", dir.display()),
            }
        };
        let folders = Self(base);
        for d in ["in", "out", "outside"] {
            std::fs::create_dir_all(folders.0.join(d)).unwrap();
        }
        std::fs::write(folders.0.join("in/a.txt"), "Inside text").unwrap();
        std::fs::write(folders.0.join("outside/secret.txt"), "TOP SECRET").unwrap();
        folders
    }
}

impl Drop for Folders {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// Run the standalone server with no persistent profile, send `lines`, then hang up.
fn mcp(args: &[String], lines: &[Value]) -> Output {
    mcp_with(args, lines, &[("AHA_INKWELL_CONFIG_DIR", "".into())])
}

/// [`mcp`] with these environment variables.
fn mcp_with(args: &[String], lines: &[Value], env: &[(&str, std::ffi::OsString)]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_wordcraft-cli"))
        .arg("mcp")
        .args(args)
        .envs(env.iter().map(|(k, v)| (*k, v)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for line in lines {
        // A server that refused to start has closed its end: that is the expected outcome.
        let _ = writeln!(stdin, "{line}");
    }
    drop(stdin);
    child.wait_with_output().unwrap()
}

const PING: &str = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;

fn refused_at_start(args: &[String], why: &[&str]) {
    let out = mcp(args, &[serde_json::from_str(PING).unwrap()]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{args:?} started: stderr {stderr}");
    assert!(out.stdout.is_empty(), "{args:?} served: {}", String::from_utf8_lossy(&out.stdout));
    for w in why {
        assert!(stderr.contains(w), "{args:?}: `{w}` missing from {stderr}");
    }
    assert!(!stderr.contains("panicked"), "{stderr}");
}

#[test]
fn mcp_refuses_to_start_without_both_roots() {
    let folders = Folders::new("start");
    let base = folders.0.clone();
    let (read, write) = (s(&base.join("in")), s(&base.join("out")));
    let both = ["--automation-read-root", "--automation-write-root"];
    refused_at_start(&[], &both);
    refused_at_start(&["--author".into(), "Claude".into()], &both);
    refused_at_start(&["--automation-read-root".into(), read.clone()], &both);
    refused_at_start(&[format!("--automation-write-root={write}")], &both);
    // Both: it serves.
    let out = mcp(&["--automation-read-root".into(), read, "--automation-write-root".into(), write], &[serde_json::from_str(PING).unwrap()]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stderr: {stderr}");
    let reply: Value = serde_json::from_slice(out.stdout.split(|b| *b == b'\n').next().unwrap()).unwrap();
    assert_eq!(reply["id"], 1, "{reply}");
    assert!(reply.get("error").is_none(), "{reply}");
}

#[test]
fn mcp_connect_never_falls_back_to_headless() {
    let folders = Folders::new("connect");
    let (read, write) = (s(&folders.0.join("in")), s(&folders.0.join("out")));
    refused_at_start(
        &["--connect".into(), "127.0.0.1:9".into(), "--automation-read-root".into(), read, "--automation-write-root".into(), write],
        &["--connect cannot be combined"],
    );
    refused_at_start(&["--connect".into(), "example.invalid:9".into()], &["loopback address"]);
    let home = folders.0.join("in");
    let out = mcp_with(
        &["--connect".into(), "127.0.0.1:9".into()],
        &[serde_json::from_str(PING).unwrap()],
        &[("HOME", home.clone().into_os_string()), ("LOCALAPPDATA", home.into_os_string())],
    );
    assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("No Aha Inkwell profile"), "{err}");
}

#[test]
fn launcher_switch_and_saved_consent_do_not_open_an_mcp_window() {
    let folders = Folders::new("explicit-only");
    let launcher = folders.0.join("out");
    let profile = folders.0.join("in");
    let cli = env!("CARGO_BIN_EXE_wordcraft-cli");
    let list = json!({"version": 1, "apps": [{"id": "wordcraft", "name": "WordCraft", "command": cli, "args": ["mcp"]}]});
    std::fs::write(launcher.join("apps.json"), list.to_string()).unwrap();
    std::fs::write(profile.join("config.toml"), "[integrations]\nconnectAgents = true\nwhenAppClosed = \"launch\"\n").unwrap();
    let env = [
        ("CRAFT_FLAGS", "AI-MCP".into()),
        ("CRAFT_MCP_DIR", launcher.into_os_string()),
        ("WORDCRAFT_PROFILE_DIR", profile.into_os_string()),
        ("AHA_INKWELL_CONFIG_DIR", "".into()),
    ];
    let ping: Value = serde_json::from_str(PING).unwrap();
    let out = mcp_with(&[], &[ping.clone()], &env);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && out.stdout.is_empty(), "{stderr}");
    assert!(stderr.contains("--automation-read-root") && stderr.contains("--automation-write-root"), "{stderr}");
    let roots = ["--automation-read-root".into(), s(&folders.0), "--automation-write-root".into(), s(&folders.0)];
    let out = mcp_with(&roots, &[ping], &env);
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("files confined"), "{out:?}");
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["id"], 1);
}

#[test]
fn headless_ui_inspect_names_the_explicit_stable_connection() {
    let folders = Folders::new("ui-inspect");
    let roots = ["--automation-read-root".into(), s(&folders.0), "--automation-write-root".into(), s(&folders.0)];
    let out = mcp(&roots, &[tool(3, "ui_inspect", json!({}))]);
    assert!(out.status.success(), "{out:?}");
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["result"]["isError"], true, "{reply}");
    let text = reply["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("aha-inkwell --control PORT") && text.contains("aha-inkwell-cli mcp --connect PORT"), "{text}");
    assert!(!text.contains("Launcher"), "{text}");
}

#[test]
fn headless_mcp_uses_only_the_aha_custom_dictionary_within_its_roots() {
    let folders = Folders::new("dictionary");
    let profile = folders.0.join("in");
    let old = folders.0.join("outside");
    let old_dictionary = old.join("custom-dictionary.txt");
    let new_dictionary = profile.join("custom-dictionary.txt");
    std::fs::write(&old_dictionary, "inkwelllegacyword\n").unwrap();
    let add_word = execute(5, "review.addToDictionary", json!({"word": "inkwellnewword"}));
    let roots = ["--automation-read-root".into(), s(&profile), "--automation-write-root".into(), s(&profile)];
    for override_dir in ["".into(), profile.clone().into_os_string()] {
        let persistent = !override_dir.is_empty();
        let out = mcp_with(&roots, std::slice::from_ref(&add_word), &[
            ("AHA_INKWELL_CONFIG_DIR", override_dir),
            ("WORDCRAFT_PROFILE_DIR", old.clone().into_os_string()),
        ]);
        assert!(out.status.success(), "{out:?}");
        let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_ne!(reply["result"]["isError"], true, "{reply}");
        assert_eq!(std::fs::read_to_string(&old_dictionary).unwrap(), "inkwelllegacyword\n");
        assert_eq!(new_dictionary.exists(), persistent);
    }
    assert!(std::fs::read_to_string(new_dictionary).unwrap().contains("inkwellnewword"));
}

/// `tools/call` request `id` for `name` with `arguments`.
fn tool(id: u64, name: &str, arguments: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": arguments}})
}

fn execute(id: u64, command: &str, params: Value) -> Value {
    tool(id, "execute", json!({"command": command, "params": params}))
}

#[test]
fn mcp_with_both_roots_refuses_files_outside_them() {
    let folders = Folders::new("files");
    let base = folders.0.clone();
    let sep = std::path::MAIN_SEPARATOR;
    let (inside, outside) = (base.join("in"), base.join("outside"));
    let secret = s(&outside.join("secret.txt"));
    let up = |root: &str, rest: &str| format!("{}{sep}..{sep}{rest}", s(&base.join(root)));
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&outside, base.join("out/away")).is_ok()
        && std::os::unix::fs::symlink(outside.join("secret.txt"), inside.join("leak.txt")).is_ok();
    #[cfg(not(unix))]
    let linked = false;

    // (id, request, refused with). Reads first, then writes, then the allowed ones.
    let mut cases = vec![
        (2, tool(2, "open_document", json!({"path": secret})), Some("outside the read root")),
        (3, execute(3, "file.open", json!({"path": secret})), Some("outside the read root")),
        (4, execute(4, "file.open", json!({"path": up("in", "outside/secret.txt")})), Some("outside the read root")),
        (5, execute(5, "insert.picture", json!({"path": s(&outside.join("pic.png"))})), Some("outside the read root")),
        (6, execute(6, "insert.textFromFile", json!({"path": secret})), Some("outside the read root")),
        (7, tool(7, "save_document", json!({"path": s(&outside.join("a.docx"))})), Some("outside the write root")),
        (8, execute(8, "file.saveAs", json!({"path": s(&outside.join("b.docx"))})), Some("outside the write root")),
        (9, execute(9, "file.exportPdf", json!({"path": s(&outside.join("c.pdf"))})), Some("outside the write root")),
        (10, execute(10, "file.exportPng", json!({"path": s(&outside.join("d.png"))})), Some("outside the write root")),
        (11, execute(11, "file.saveAs", json!({"path": up("out", "outside/e.docx")})), Some("outside the write root")),
        // The write root isn't readable, nor the read root writable.
        (12, execute(12, "file.saveAs", json!({"path": s(&inside.join("f.docx"))})), Some("outside the write root")),
        (13, tool(13, "open_document", json!({"path": s(&inside.join("a.txt"))})), None),
        (14, execute(14, "file.saveAs", json!({"path": s(&base.join("out/g.docx"))})), None),
    ];
    if linked {
        cases.push((15, tool(15, "open_document", json!({"path": s(&inside.join("leak.txt"))})), Some("outside the read root")));
        cases.push((16, execute(16, "file.saveAs", json!({"path": s(&base.join("out/away/h.docx"))})), Some("outside the write root")));
    }
    let requests: Vec<Value> = cases.iter().map(|(_, r, _)| r.clone()).collect();
    let out = mcp(&["--automation-read-root".into(), s(&inside), "--automation-write-root".into(), s(&base.join("out"))], &requests);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stderr: {stderr}");
    let replies: Vec<Value> =
        String::from_utf8_lossy(&out.stdout).lines().filter(|l| !l.trim().is_empty()).map(|l| serde_json::from_str(l).unwrap()).collect();
    for (id, request, why) in &cases {
        let reply = replies.iter().find(|r| r["id"] == *id).unwrap_or_else(|| panic!("no reply to {request}"));
        let result = &reply["result"];
        let text: String = result["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect();
        match why {
            Some(why) => assert!(result["isError"] == true && text.contains(why), "{request} should be refused ({why}): {reply}"),
            None => assert!(result["isError"] != true, "{request}: {reply}"),
        }
    }
    let mut written: Vec<String> = std::fs::read_dir(&outside).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    written.sort();
    assert_eq!(written, ["secret.txt"], "nothing was written outside the roots");
    assert!(!inside.join("f.docx").exists());
    assert!(base.join("out/g.docx").is_file());
}
