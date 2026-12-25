//! A build selects its own profile. Neither a launcher nor an existing installation selects it.
use std::ffi::{OsStr, OsString};
mod publication;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

const STABLE: &str = "com.ahaos.studio.inkwell";
const NIGHTLY: &str = "com.ahaos.studio.inkwell.nightly";
const MARKER: &str = ".aha-studio-profile-v1";
static ROOT: OnceLock<PathBuf> = OnceLock::new();

fn nightly() -> bool {
    crate::build_flavor::COMPILED == crate::build_flavor::BuildFlavor::NightlyV1
}

pub(crate) fn id() -> &'static str {
    if nightly() { NIGHTLY } else { STABLE }
}

fn refuse(reason: &'static str) -> ! {
    use std::io::Write as _;
    let title = if nightly() { "Aha Inkwell Nightly" } else { "Aha Inkwell" };
    let _ = writeln!(std::io::stderr(), "{title}: {reason}");
    // Never block on an AppKit modal before the event loop. Headless launches use stderr.
    #[cfg(any(target_os = "linux", windows))]
    if (cfg!(windows) || ["DISPLAY", "WAYLAND_DISPLAY"].iter().any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty())))
        && crate::process_identity::initialize(id()).is_ok()
    {
        let _ = rfd::MessageDialog::new().set_title(title).set_description(reason)
            .set_level(rfd::MessageLevel::Error).set_buttons(rfd::MessageButtons::Ok).show();
    }
    std::process::exit(2)
}

fn reserved(arg: &OsStr) -> bool {
    let text = arg.to_string_lossy();
    let key = text.split('=').next().unwrap_or_default();
    matches!(key, "--profile-root" | "--launch-profile" | "--control" | "--connect" | "--mcp" | "--portable")
        || key.starts_with("--control-") || key.starts_with("--automation-")
}

fn inherited(present: impl Fn(&str) -> bool) -> bool {
    ["WORDCRAFT_CONTROL_", "AHA_INKWELL_CONTROL_", "AHA_INKWELL_NIGHTLY_CONTROL_"].iter().any(|prefix| {
        ["PORT", "TOKEN", "TOKEN_FILE"].iter().any(|suffix| present(&format!("{prefix}{suffix}")))
    }) || ["WORDCRAFT", "AHA_INKWELL", "AHA_INKWELL_NIGHTLY"].iter().any(|prefix| {
        ["CONFIG_DIR", "PROFILE_DIR", "PROFILE_ROOT", "AUTOMATION_READ_ROOT", "AUTOMATION_WRITE_ROOT"]
            .iter().any(|suffix| present(&format!("{prefix}_{suffix}")))
    })
}

/// None of these options can grant control. Reject them even if the UI would normally ignore them.
pub(crate) fn guard() {
    if std::env::var_os("FLATPAK_ID").is_some() {
        refuse("Flatpak profiles are not supported in this edition. No desktop settings were imported.");
    }
    if std::env::args_os().skip(1).take_while(|a| a != "--").any(|a| reserved(&a)) {
        refuse("Remove the launcher, portable, control or profile arguments. This edition selects its own settings.");
    }
    if inherited(|key| std::env::var_os(key).is_some()) {
        refuse("Unset inherited control, configuration or profile variables before opening this edition.");
    }
}

fn choose(home: PathBuf, app: &str) -> Option<PathBuf> {
    if !home.is_absolute() || home.parent().is_none() || home.components().any(|c| c == Component::ParentDir) {
        return None;
    }
    let base = if cfg!(windows) { home } else if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else {
        home.join(".config")
    };
    Some(base.join(app))
}

/// Build a private header for the original Nightly parser. Preserve the user's own `--` delimiter.
fn header(mut args: Vec<OsString>, path: &Path) -> Vec<OsString> {
    let leading = 0;
    let tail = args.split_off(leading);
    args.extend([OsString::from("--launch-profile"), OsString::from("nightly-v1"),
                 OsString::from("--profile-root"), path.as_os_str().to_owned(), OsString::from("--")]);
    args.extend(tail);
    args
}

pub(crate) fn arguments(args: Vec<OsString>) -> Vec<OsString> {
    let variable = if cfg!(windows) { "LOCALAPPDATA" } else { "HOME" };
    let Some(path) = std::env::var_os(variable).and_then(|h| choose(h.into(), id())) else {
        refuse("The operating system did not supply an absolute user settings location.");
    };
    // Publish before the shared validator can create a bare destination. It still validates
    // the canonical root and installs the Nightly profile; we never substitute a sibling.
    if let Err(cause) = publication::select(&path, id(), true) { refuse(cause.reason()); }
    if ROOT.set(path).is_err() { refuse("A profile was already selected for this process."); }
    if nightly() { header(args, root()) } else { args }
}

pub(crate) fn root() -> &'static Path {
    match ROOT.get() { Some(path) => path.as_path(), None => refuse("Settings were requested before profile selection.") }
}

pub(crate) fn confirm(profile: &craft_nightly::Profile) {
    let matches = match profile.root() {
        Some(actual) if nightly() => root().canonicalize().is_ok_and(|expected| expected == actual),
        None => !nightly(),
        _ => false,
    };
    if !matches || crate::launch_profile::current().root() != profile.root() {
        refuse("The active profile does not match the compiled edition. No settings were opened.");
    }
    if let Err(cause) = publication::select(root(), id(), false) { refuse(cause.reason()); }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_external_profile_or_control_authority() {
        for arg in ["--control", "--control-token-file=x", "--profile-root=x", "--launch-profile", "--automation-read-root", "--portable"] {
            assert!(reserved(OsStr::new(arg)));
        }
        assert!(!reserved(OsStr::new("drawing.ext")));
        for key in ["WORDCRAFT_CONFIG_DIR", "WORDCRAFT_PROFILE_DIR", "WORDCRAFT_CONTROL_TOKEN", "AHA_INKWELL_CONTROL_PORT", "AHA_INKWELL_NIGHTLY_CONTROL_TOKEN_FILE"] {
            assert!(inherited(|k| k == key));
        }
        assert!(!inherited(|_| false));
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn profile_detection_rejects_unmarked_and_foreign_directories() -> std::io::Result<()> {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        use std::io::Write as _;
        let base = std::env::temp_dir().canonicalize()?.join(format!("{}-marker-test-{}", STABLE, std::process::id()));
        let mut builder = std::fs::DirBuilder::new();
        builder.mode(0o700).create(&base)?;
        let profile = base.join(STABLE);
        builder.create(&profile)?;
        let check = || publication::select(&profile, STABLE, false);
        assert!(check().is_err());
        let marker = profile.join(MARKER);
        let put = |value: &str| std::fs::OpenOptions::new().create_new(true).write(true).mode(0o600).open(&marker)?.write_all(value.as_bytes());
        put(NIGHTLY)?;
        assert!(check().is_err());
        std::fs::remove_file(&marker)?;
        put(STABLE)?;
        assert!(check().is_ok());
        let link = base.join("alias");
        std::os::unix::fs::symlink(&base, &link)?;
        assert!(publication::select(&link.join(STABLE), STABLE, false).is_err());
        std::fs::remove_file(&link)?;
        std::fs::hard_link(&marker, &link)?;
        assert!(check().is_err());
        std::fs::remove_file(link)?;
        assert_eq!(std::fs::read(&marker)?, STABLE.as_bytes());
        std::fs::remove_file(marker)?;
        std::fs::remove_dir(profile)?;
        std::fs::remove_dir(base)
    }

    #[test]
    fn channels_have_distinct_roots_and_preserve_document_arguments() {
        let base = PathBuf::from(if cfg!(windows) { r"C:\Users\example" } else { "/home/example" });
        assert_ne!(choose(base.clone(), STABLE), choose(base.clone(), NIGHTLY));
        assert!(choose(PathBuf::from("relative"), STABLE).is_none());
        assert!(choose(base.join(".."), STABLE).is_none());
        let tail = vec![OsString::from("--"), OsString::from("--profile-root")];
        let wrapped = header(tail.clone(), &base);
        assert!(wrapped.ends_with(&tail));
        assert_eq!(wrapped.len(), tail.len() + 5);
    }
}
