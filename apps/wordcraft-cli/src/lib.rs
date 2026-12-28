//! Headless WordCraft (`wordcraft-cli`). [`run`] is the whole program, so it can be tested in-process as well as
//! through the binary; `wordcraft-cli --help` lists the subcommands. The conventions are RFC-0018's: exit 0, 1 (a
//! command failed) or 2 (a usage error), results on stdout, `error: <message>` on stderr.

mod args;
mod commands;
mod error;
mod mcp;
mod script;

use std::ffi::OsString;
use std::io::Write;

use error::CliError;

pub use args::command;

/// Where a command writes: results to `out`, diagnostics and progress to `err`.
pub(crate) struct Io<'a> {
    pub(crate) out: &'a mut dyn Write,
    pub(crate) err: &'a mut dyn Write,
}

/// Writes a line of progress or a warning; a closed stderr is not worth an error.
macro_rules! errln {
    ($io:expr, $($arg:tt)*) => {
        drop(writeln!($io.err, $($arg)*))
    };
}

pub(crate) use errln;

/// The Launcher's Nightly bootstrap belongs to the desktop app: a CLI must not accept it, in the
/// separate-token or `=` form, so a mis-routed launch fails loudly instead of editing stable data.
fn launcher_profile_flag(args: &[OsString]) -> bool {
    // After `--` every argument is a file name or text, so `text -- --profile-root` is a file, not this flag.
    args.iter().take_while(|arg| arg.to_string_lossy() != "--").any(|arg| {
        let arg = arg.to_string_lossy();
        arg == "--launch-profile" || arg == "--profile-root" || arg.starts_with("--launch-profile=") || arg.starts_with("--profile-root=")
    })
}

/// Run the CLI on its arguments (without the program name), writing results to `out` and diagnostics to `err`.
/// Returns the process exit code: 0 on success, 1 when a command failed, 2 for a usage error. Help and the version go
/// to `out`, exit 0.
///
/// Hosted and standalone commands both refuse inherited MCP authority.
pub fn run<I, T>(args: I, out: &mut dyn Write, err: &mut dyn Write) -> i32
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    execute(args, out, err, false)
}

/// The standalone CLI has no shared suite font store and no launcher access.
pub fn run_program<I, T>(args: I, out: &mut dyn Write, err: &mut dyn Write) -> i32
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    execute(args, out, err, true)
}

/// Implicit desktop bridges are not available. The installed CLI alone can serve explicit MCP.
fn remote_command(args: &[OsString]) -> bool {
    let named = |arg: Option<&OsString>| arg.is_some_and(|a| a == "app" || a == "serve");
    named(args.first()) || (args.first().is_some_and(|a| a == "help") && named(args.get(1)))
}

fn execute<I, T>(args: I, out: &mut dyn Write, err: &mut dyn Write, program: bool) -> i32
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    let args: Vec<OsString> = args.into_iter().map(Into::into).collect();
    let mcp = args.first().is_some_and(|a| a == "mcp");
    if mcp && !program {
        let _ = writeln!(err, "mcp runs only as {}'s own process", env!("AHA_CLI_COMMAND"));
        return 2;
    }
    let explicit_mcp = program && mcp;
    if studio_inherited(explicit_mcp)
        || args.iter().take_while(|a| a.as_os_str() != std::ffi::OsStr::new("--")).any(|a| studio_reserved(a, explicit_mcp))
    {
        let _ = writeln!(err, "Launcher, control and profile options are not supported in this edition.");
        return 2;
    }
    // Exact standalone probes only. Keep the existing stdout and closed-pipe contract.
    if matches!(args.as_slice(), [arg] if arg == "--version" || arg == "-V") {
        let written = writeln!(out, "{} {}", env!("AHA_CLI_COMMAND"), env!("AHA_CLI_VERSION")).and_then(|()| out.flush());
        return match written {
            Ok(()) => 0,
            Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => 0,
            Err(_) => 1,
        };
    }
    if remote_command(&args) {
        let _ = writeln!(err, "Remote and agent commands are unavailable in this Aha edition.");
        return 2;
    }
    if launcher_profile_flag(&args) {
        let _ = writeln!(err, "error: --launch-profile and --profile-root are the desktop app's Nightly bootstrap, not a CLI option");
        return 2;
    }
    // Help and the version (`help`, `-h`, `<subcommand> --help`, `-V`) come back as errors too.
    let cli = match args::parse(&args) {
        Ok(cli) => cli,
        Err(e) => {
            let to: &mut dyn Write = if e.use_stderr() { err } else { out };
            // Help and the version are the output itself: when they can't be written or flushed, that is a failure.
            // A usage error keeps its status 2 whatever happens to stderr.
            let written = write!(to, "{}", e.render()).and_then(|()| to.flush());
            if let Err(write_error) = written
                && e.exit_code() == 0
                && write_error.kind() != std::io::ErrorKind::BrokenPipe
            {
                return 1;
            }
            return e.exit_code();
        }
    };
    if !explicit_mcp && matches!(&cli.command, args::Command::Mcp(_)) {
        let _ = writeln!(err, "Remote and agent commands are unavailable in this Aha edition.");
        return 2;
    }
    let mut io = Io { out, err };
    match commands::dispatch(cli.command, &mut io) {
        Ok(code) => i32::from(code),
        // A reader that stopped early (a closed pipe) ends the program quietly, as ripgrep does.
        Err(CliError::StdoutClosed) => 0,
        Err(CliError::Usage(e)) => {
            errln!(io, "error: {e}");
            2
        }
        // The report's lines already start with `error:`.
        Err(CliError::Strict(report)) => {
            errln!(io, "{report}");
            1
        }
        Err(e) => {
            errln!(io, "error: {e}");
            1
        }
    }
}

fn studio_reserved(arg: &std::ffi::OsStr, explicit_mcp: bool) -> bool {
    let text = arg.to_string_lossy();
    let key = text.split('=').next().unwrap_or_default();
    matches!(key, "--launch-profile" | "--profile-root" | "--control" | "--bridge" | "--when-closed")
        || key.starts_with("--control-") || (!explicit_mcp && (key == "--connect" || key.starts_with("--automation-")))
}

#[test]
fn studio_rejects_implicit_control_and_launcher_options() {
    for flag in ["--control=9111", "--connect", "--launch-profile", "--profile-root=x", "--control-token-file=x", "--automation-read-root"] {
        assert!(studio_reserved(std::ffi::OsStr::new(flag), false));
    }
    assert!(!studio_reserved(std::ffi::OsStr::new("--version"), false));
    assert!(!studio_reserved(std::ffi::OsStr::new("--connect"), true));
    assert!(!studio_reserved(std::ffi::OsStr::new("--automation-read-root"), true));
}

fn studio_inherited(explicit_mcp: bool) -> bool {
    ["WORDCRAFT", "AHA_INKWELL", "AHA_INKWELL_NIGHTLY"].iter().any(|prefix| {
        ["CONTROL_PORT", "CONTROL_TOKEN", "CONTROL_TOKEN_FILE", "PROFILE_DIR", "PROFILE_ROOT", "CONFIG_DIR",
         "AUTOMATION_READ_ROOT", "AUTOMATION_WRITE_ROOT"].iter().any(|suffix| {
            let ignored_or_own = explicit_mcp && (
                (*prefix == "WORDCRAFT" && matches!(*suffix, "PROFILE_DIR" | "CONFIG_DIR"))
                || (*prefix == "AHA_INKWELL" && *suffix == "CONFIG_DIR")
            );
            !ignored_or_own && std::env::var_os(format!("{prefix}_{suffix}")).is_some()
         })
    })
}
