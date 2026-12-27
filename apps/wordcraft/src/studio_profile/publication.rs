//! Publish a complete, marked edition directory. No replace operation or in-place repair.
use std::path::{Component, Path, PathBuf};

pub(super) const STABLE: &str = "com.ahaos.studio.inkwell";
pub(super) const NIGHTLY: &str = "com.ahaos.studio.inkwell.nightly";
pub(super) const MARKER: &str = ".aha-studio-profile-v1";

pub(super) fn choose(home: PathBuf, app: &str) -> Option<PathBuf> {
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

pub(super) fn platform(app: &str) -> Option<PathBuf> {
    let variable = if cfg!(windows) { "LOCALAPPDATA" } else { "HOME" };
    std::env::var_os(variable).and_then(|home| choose(home.into(), app))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Failure { Unsupported, Parent, Existing, Staging, Commit, Sync, Changed }

impl Failure {
    pub(super) fn reason(self) -> &'static str {
        match self {
            Self::Unsupported => "Safe profile creation is unavailable on this platform or filesystem. This build requires supported Linux or macOS local storage. Keep your settings and contact support.",
            Self::Parent => "Cannot use the settings folder. Its parent must be readable, owned by you and not writable by others (0775 is refused). Links are not accepted. Preserve existing data and ask support to check the location and permissions.",
            Self::Existing => "This edition's settings folder is unmarked, unsafe or belongs to another edition. Preserve it and contact support; no import was attempted.",
            Self::Staging => "Could not prepare a private settings folder. Check free space and permissions, then reopen the app.",
            Self::Commit => "Could not publish this edition's settings folder without replacing existing data. Check folder permissions.",
            Self::Sync => "The filesystem could not confirm the settings folder was saved. Check storage health before reopening the app.",
            Self::Changed => "The settings folder changed during startup. Close other sessions and check the profile before reopening.",
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn select(_path: &Path, _app: &str, _create: bool) -> Result<(), Failure> {
    // No audited no-replace directory primitive on these targets yet. Never downgrade to rename.
    Err(Failure::Unsupported)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) use unix::select;

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix {
    use super::{Failure, MARKER, Path};
    use rustix::fs::{self, AtFlags, Mode, OFlags, RenameFlags};
    use rustix::io::Errno;
    use std::ffi::OsStr;
    use std::fs::File;
    use std::io::{Read, Write};
    use std::os::unix::fs::MetadataExt;
    use std::path::Component;

    fn directory(parent: &File, name: &OsStr) -> Result<File, Errno> {
        fs::openat(parent, name, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty()).map(File::from)
    }

    // Search through ancestors without listing them. On Linux O_PATH | O_NOFOLLOW alone
    // could return a handle for a symlink; DIRECTORY is mandatory at every component.
    fn search_flags() -> OFlags {
        #[cfg(target_os = "linux")]
        let search = OFlags::PATH;
        #[cfg(target_os = "macos")]
        let search = OFlags::from_bits_retain(libc::O_SEARCH as u32);
        search | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
    }

    fn unsupported(e: Errno) -> bool {
        // Aliases on Linux but not Darwin. Do not use duplicate match patterns.
        [Errno::NOSYS, Errno::INVAL, Errno::NOTSUP, Errno::OPNOTSUPP].contains(&e)
    }

    fn traversal_error(e: Errno) -> Failure {
        if unsupported(e) { Failure::Unsupported } else { Failure::Parent }
    }

    fn search_child(parent: &File, name: &OsStr) -> Result<File, Errno> {
        fs::openat(parent, name, search_flags(), Mode::empty()).map(File::from)
    }

    fn private_parent(dir: &File) -> Result<(), Failure> {
        let meta = dir.metadata().map_err(|_| Failure::Parent)?;
        if !meta.is_dir() || meta.uid() != rustix::process::geteuid().as_raw() || meta.mode() & 0o022 != 0 {
            return Err(Failure::Parent);
        }
        Ok(())
    }

    fn parent_of(path: &Path, create: bool) -> Result<File, Failure> {
        let mut parts = path.components();
        if parts.next() != Some(Component::RootDir) { return Err(Failure::Parent); }
        let mut current = File::from(fs::open("/", search_flags(), Mode::empty()).map_err(traversal_error)?);
        for part in parts {
            let Component::Normal(name) = part else { return Err(Failure::Parent) };
            current = match search_child(&current, name) {
                Ok(child) => child,
                Err(Errno::NOENT) if create => {
                    // Only the parent we actually mutate must be readable for durable sync.
                    // Obtain that descriptor *before* creating anything; no fsync on O_PATH.
                    let changed = directory(&current, OsStr::new(".")).map_err(traversal_error)?;
                    private_parent(&changed)?;
                    match fs::mkdirat(&changed, name, Mode::RWXU) {
                        Ok(()) | Err(Errno::EXIST) => {}
                        Err(e) => return Err(traversal_error(e)),
                    }
                    changed.sync_all().map_err(|_| Failure::Sync)?;
                    search_child(&changed, name).map_err(traversal_error)?
                }
                Err(e) => return Err(traversal_error(e)),
            };
        }
        let parent = directory(&current, OsStr::new(".")).map_err(traversal_error)?;
        private_parent(&parent)?;
        Ok(parent)
    }

    fn marked(dir: &File, app: &str) -> Result<(), Failure> {
        let uid = rustix::process::geteuid().as_raw();
        let meta = dir.metadata().map_err(|_| Failure::Existing)?;
        if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o077 != 0 { return Err(Failure::Existing); }
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let file = File::from(fs::openat(dir, MARKER, flags, Mode::empty()).map_err(|_| Failure::Existing)?);
        let m = file.metadata().map_err(|_| Failure::Existing)?;
        if !m.is_file() || m.uid() != uid || m.mode() & 0o077 != 0 || m.nlink() != 1 || m.len() != app.len() as u64 {
            return Err(Failure::Existing);
        }
        let mut bytes = Vec::new();
        file.take(128).read_to_end(&mut bytes).map_err(|_| Failure::Existing)?;
        if bytes != app.as_bytes() { return Err(Failure::Existing); }
        Ok(())
    }

    // Never reuse, scan or clean abandoned siblings from a prior process. A killed writer can
    // leave only an ignored sibling before the commit point; the canonical name is never bare.
    fn stage(parent: &File, app: &str) -> Result<(String, File), Failure> {
        for attempt in 0..64 {
            let name = format!(".{app}.preparing-{}-{attempt}", std::process::id());
            match fs::mkdirat(parent, name.as_str(), Mode::RWXU) {
                Ok(()) => {}
                Err(Errno::EXIST) => continue,
                Err(_) => return Err(Failure::Staging),
            }
            let dir = directory(parent, OsStr::new(&name)).map_err(|_| Failure::Staging)?;
            let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let mut marker = File::from(fs::openat(&dir, MARKER, flags, Mode::RUSR | Mode::WUSR).map_err(|_| Failure::Staging)?);
            marker.write_all(app.as_bytes()).map_err(|_| Failure::Staging)?;
            marker.sync_all().map_err(|_| Failure::Sync)?;
            drop(marker);
            marked(&dir, app).map_err(|_| Failure::Staging)?;
            dir.sync_all().map_err(|_| Failure::Sync)?;
            return Ok((name, dir));
        }
        Err(Failure::Staging)
    }

    fn publish(parent: &File, app: &str, name: &str, prepared: File) -> Result<(), Failure> {
        match fs::renameat_with(parent, name, parent, app, RenameFlags::NOREPLACE) {
            Ok(()) => {}
            Err(Errno::EXIST) => {
                // A competing launch won. Never mutate the destination. Discard only our
                // unpublished marker and empty sibling; cleanup is not a condition of adoption.
                let survivor = directory(parent, OsStr::new(app)).map_err(|_| Failure::Existing)?;
                let a = prepared.metadata().map_err(|_| Failure::Staging)?;
                let b = survivor.metadata().map_err(|_| Failure::Existing)?;
                if (a.dev(), a.ino()) == (b.dev(), b.ino()) { return Err(Failure::Changed); }
                if fs::unlinkat(&prepared, MARKER, AtFlags::empty()).is_ok() {
                    let _ = fs::unlinkat(parent, name, AtFlags::REMOVEDIR);
                }
            }
            Err(e) if unsupported(e) => return Err(Failure::Unsupported),
            Err(_) => return Err(Failure::Commit),
        }
        let winner = directory(parent, OsStr::new(app)).map_err(|_| Failure::Existing)?;
        marked(&winner, app)?;
        parent.sync_all().map_err(|_| Failure::Sync)
    }

    pub(in super::super) fn select(path: &Path, app: &str, create: bool) -> Result<(), Failure> {
        if path.file_name() != Some(OsStr::new(app)) { return Err(Failure::Changed); }
        let parent = parent_of(path.parent().ok_or(Failure::Parent)?, create)?;
        match directory(&parent, OsStr::new(app)) {
            Ok(existing) => {
                marked(&existing, app)?;
                if create { parent.sync_all().map_err(|_| Failure::Sync)?; }
                Ok(())
            }
            Err(Errno::NOENT) if create => {
                let (name, ready) = stage(&parent, app)?;
                publish(&parent, app, &name, ready)
            }
            Err(Errno::NOENT) => Err(Failure::Changed),
            Err(_) => Err(Failure::Existing),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::os::unix::fs::DirBuilderExt;

        #[test]
        fn search_only_ancestors_do_not_relax_parent_or_link_policy() -> Result<(), Failure> {
            use std::os::unix::fs::{PermissionsExt, symlink};
            use std::fs::{Permissions, remove_dir, remove_file, set_permissions};
            let app = super::super::STABLE;
            let outer = std::env::temp_dir().canonicalize().map_err(|_| Failure::Parent)?
                .join(format!("{app}-traversal-{}", std::process::id()));
            let parent = outer.join("settings");
            let link = outer.join("link");
            for dir in [&outer, &parent] {
                std::fs::DirBuilder::new().mode(0o700).create(dir).map_err(|_| Failure::Parent)?;
            }
            symlink(&parent, &link).map_err(|_| Failure::Parent)?;
            set_permissions(&outer, Permissions::from_mode(0o100)).map_err(|_| Failure::Parent)?;
            let through = parent_of(&parent, false);
            let linked = parent_of(&link, false);
            set_permissions(&outer, Permissions::from_mode(0o700)).map_err(|_| Failure::Parent)?;
            through?.sync_all().map_err(|_| Failure::Sync)?;
            assert!(linked.is_err());
            set_permissions(&parent, Permissions::from_mode(0o775)).map_err(|_| Failure::Parent)?;
            assert!(matches!(parent_of(&parent, false), Err(Failure::Parent)));
            assert!(unsupported(Errno::NOTSUP) && unsupported(Errno::OPNOTSUPP));
            assert!(!unsupported(Errno::EXIST));
            remove_file(link).map_err(|_| Failure::Parent)?;
            remove_dir(parent).map_err(|_| Failure::Parent)?;
            remove_dir(outer).map_err(|_| Failure::Parent)
        }

        // Future isolated fixture only. Two preparations model the hardest scheduling order:
        // both starters saw absence, both finished, then one publishes and the other loses.
        #[test]
        fn first_launch_is_complete_or_absent() -> Result<(), Failure> {
            let app = super::super::STABLE;
            let base = std::env::temp_dir().canonicalize().map_err(|_| Failure::Parent)?
                .join(format!("{app}-publication-{}", std::process::id()));
            std::fs::DirBuilder::new().mode(0o700).create(&base).map_err(|_| Failure::Parent)?;
            let parent = parent_of(&base, false)?;
            let path = base.join(app);
            let (a, first) = stage(&parent, app)?;
            assert_eq!(select(&path, app, false), Err(Failure::Changed));
            let (b, second) = stage(&parent, app)?;
            publish(&parent, app, &b, second)?;
            let winner = std::fs::metadata(&path).map_err(|_| Failure::Existing)?.ino();
            publish(&parent, app, &a, first)?;
            assert_eq!(std::fs::metadata(&path).map_err(|_| Failure::Existing)?.ino(), winner);
            select(&path, app, false)?;
            std::fs::remove_file(path.join(MARKER)).map_err(|_| Failure::Existing)?;
            let (c, third) = stage(&parent, app)?;
            assert_eq!(publish(&parent, app, &c, third), Err(Failure::Existing));
            assert_eq!(select(&path, app, true), Err(Failure::Existing));
            assert_eq!(std::fs::metadata(&path).map_err(|_| Failure::Existing)?.ino(), winner);
            std::fs::remove_dir(&path).map_err(|_| Failure::Existing)?;
            std::fs::remove_dir(base).map_err(|_| Failure::Parent)
        }
    }
}
