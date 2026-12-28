//! Native stdin/stdout MCP. Only a named loopback endpoint can reach a window.
use std::path::{Path, PathBuf};
use std::sync::Arc;

use wordcraft_engine::file_access::{self, AutomationRoots};

use crate::args::McpArgs;
use crate::commands::{escape_output_path, headless_mcp};
use crate::error::CliError;
use crate::{Io, errln};

#[path = "../../wordcraft/src/studio_profile/publication.rs"]
mod publication;

type Result<T> = std::result::Result<T, CliError>;

const MCP_NEEDS_ROOTS: &str = "mcp: give both --automation-read-root DIR and --automation-write-root DIR: an agent's \
     commands may read only inside the read root and write only inside the write root (the same folder may be both)";

fn marked_profile(id: &str) -> Result<Option<PathBuf>> {
    let Some(path) = publication::platform(id).filter(|p| p.exists()) else { return Ok(None) };
    publication::select(&path, id, false).map_err(|why| CliError::Usage(why.reason().into()))?;
    Ok(Some(path))
}

fn nightly() -> bool {
    env!("AHA_CLI_COMMAND") == "aha-inkwell-nightly-cli"
}

fn headless_profile() -> Result<Option<PathBuf>> {
    if let Some(dir) = std::env::var_os("AHA_INKWELL_CONFIG_DIR") {
        return Ok((!dir.to_str().is_some_and(|d| d.trim().is_empty())).then_some(dir.into()));
    }
    marked_profile(if nightly() { publication::NIGHTLY } else { publication::STABLE })
}

fn local_port(endpoint: &str) -> Result<u16> {
    let port = match endpoint.rsplit_once(':') {
        Some((host, port)) if host == "127.0.0.1" || host.eq_ignore_ascii_case("localhost") => port,
        Some(_) => return Err(CliError::Usage("--connect requires Aha Inkwell's IPv4 loopback address (127.0.0.1 or localhost)".into())),
        None => endpoint,
    };
    port.parse::<u16>().ok().filter(|p| *p != 0)
        .ok_or_else(|| CliError::Usage("--connect needs a port number from 1 to 65535".into()))
}

fn both_roots(roots: Option<Arc<AutomationRoots>>) -> std::result::Result<Arc<AutomationRoots>, &'static str> {
    roots.filter(|r| r.read_root().is_some() && r.write_root().is_some()).ok_or(MCP_NEEDS_ROOTS)
}

pub(crate) fn serve(a: McpArgs, io: &mut Io) -> Result<()> {
    let backend: Box<dyn wordcraft_mcp::Backend> = if let Some(endpoint) = a.connect.as_deref() {
        if a.headless || a.read_root.is_some() || a.write_root.is_some() || a.author.is_some() {
            return Err(CliError::Usage("--connect cannot be combined with headless options or automation roots".into()));
        }
        if nightly() {
            return Err(CliError::Usage("The Nightly CLI cannot connect to the Stable Aha Inkwell window".into()));
        }
        let port = local_port(endpoint)?;
        let profile = marked_profile(publication::STABLE)?.ok_or("No Aha Inkwell profile. Start Aha Inkwell with --control PORT first.")?;
        let remote = wordcraft_mcp::Remote::connect_profile(port, &profile)
            .map_err(|e| CliError::Failed(format!("Aha Inkwell control on port {port}: {e}")))?;
        Box::new(remote)
    } else {
        let roots = AutomationRoots::new(a.read_root.as_deref(), a.write_root.as_deref())
            .map_err(|e| CliError::Failed(format!("mcp: {e}")))?;
        let roots = both_roots(roots).map_err(|e| CliError::Usage(e.into()))?;
        let profile = headless_profile()?;
        if !file_access::confine_process(roots.clone()) {
            return Err(CliError::Failed("mcp: the process already has automation roots".into()));
        }
        let show = |root: Option<&Path>| root.map_or_else(|| "none".to_string(), |r| escape_output_path(&r.display().to_string()));
        errln!(io, "{}: files confined: read root {}, write root {}", env!("AHA_CLI_COMMAND"), show(roots.read_root()), show(roots.write_root()));
        let mut headless = headless_mcp(roots, a.author.as_deref()).map_err(CliError::Failed)?;
        // Session defaults have no persistent user dictionary. Only wire one up if the Aha profile
        // file is within both authorized roots (saving merges words already in the file).
        if let Some(path) = profile.map(|dir| dir.join("custom-dictionary.txt"))
            && path.to_str().is_some_and(|p| file_access::check_read(p).is_ok() && file_access::check_write(p).is_ok())
        {
            wordcraft_engine::custom_dict::load_custom_dictionary(&path).map_err(CliError::Failed)?;
            headless.session.default_user_dict_path = Some(path.clone());
            headless.session.user_dict_path = Some(path);
        }
        Box::new(headless)
    };
    Ok(wordcraft_mcp::Server::new(backend).serve(std::io::stdin().lock(), &mut *io.out)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_dir_is_the_apps_folder() {
        let home = std::env::temp_dir();
        let default = publication::choose(home.clone(), publication::STABLE).unwrap();
        let nightly = publication::choose(home, publication::NIGHTLY).unwrap();
        assert_eq!(default.file_name().and_then(|name| name.to_str()), Some(publication::STABLE));
        assert_eq!(nightly.file_name().and_then(|name| name.to_str()), Some(publication::NIGHTLY));
        assert_ne!(default, nightly);
        assert!(publication::choose("relative".into(), publication::STABLE).is_none());
    }

    #[test]
    fn mcp_never_plans_an_unconfined_session() {
        let tmp = std::env::temp_dir();
        for (read, write) in [(None, None), (Some(tmp.as_path()), None), (None, Some(tmp.as_path()))] {
            assert_eq!(both_roots(AutomationRoots::new(read, write).unwrap()).unwrap_err(), MCP_NEEDS_ROOTS);
        }
        let roots = both_roots(AutomationRoots::new(Some(&tmp), Some(&tmp)).unwrap()).unwrap();
        assert_eq!(roots.read_root(), roots.write_root());
    }
}
