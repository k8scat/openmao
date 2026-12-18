use anyhow::{Context, Result};
use std::path::PathBuf;

/// Isolated state directory (`~/.openmao` by default, or `$OPENMAO_HOME`).
/// Keeps complete isolation from `/Applications/MAO.app` (`~/.mao`) while
/// injecting a `mao` executable shim first on `PATH` inside every spawned terminal.
pub fn openmao_home() -> PathBuf {
    if let Ok(custom) = std::env::var("OPENMAO_HOME") {
        if !custom.trim().is_empty() {
            return PathBuf::from(custom);
        }
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join(".openmao")
}

pub fn run_dir() -> PathBuf {
    openmao_home().join("run")
}

pub fn bridge_socket_path() -> PathBuf {
    if let Ok(sock) = std::env::var("MAO_SOCKET") {
        if !sock.trim().is_empty() {
            return PathBuf::from(sock);
        }
    }
    run_dir().join("bridge.sock")
}

pub fn bin_shim_dir() -> PathBuf {
    openmao_home().join("bin")
}

pub fn workspaces_dir() -> PathBuf {
    openmao_home().join("workspaces")
}

pub fn worktrees_root_dir() -> PathBuf {
    openmao_home().join("worktrees")
}

pub fn packs_dir() -> PathBuf {
    openmao_home().join("packs")
}

pub fn backups_dir() -> PathBuf {
    openmao_home().join("backups")
}

pub fn roles_dir() -> PathBuf {
    openmao_home().join("roles")
}

pub fn attachments_dir() -> PathBuf {
    openmao_home().join("attachments")
}

pub fn screenshots_dir() -> PathBuf {
    openmao_home().join("screenshots")
}

pub fn companion_dir() -> PathBuf {
    openmao_home().join("companion")
}

pub fn agent_skills_dir() -> PathBuf {
    openmao_home().join("agent-skills")
}

pub fn theme_file_path() -> PathBuf {
    openmao_home().join("theme.json")
}

pub fn settings_file_path() -> PathBuf {
    openmao_home().join("settings.json")
}

pub fn state_file_path() -> PathBuf {
    openmao_home().join("navigator_state.json")
}

pub fn sqlite_db_path() -> PathBuf {
    openmao_home().join("openmao.sqlite")
}

pub fn expand_tilde(input: &str) -> PathBuf {
    if input == "~" {
        return dirs::home_dir().unwrap_or_else(|| PathBuf::from("~"));
    }
    if let Some(rest) = input.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(input)
}

pub fn ensure_runtime_dirs() -> Result<()> {
    for dir in [
        openmao_home(),
        run_dir(),
        bin_shim_dir(),
        workspaces_dir(),
        worktrees_root_dir(),
        packs_dir(),
        backups_dir(),
        roles_dir(),
        attachments_dir(),
        screenshots_dir(),
        companion_dir(),
        agent_skills_dir(),
    ] {
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("failed to create directory {}", dir.display()))?;
    }
    Ok(())
}

/// Ensures `~/.openmao/bin/mao` points to the currently running `mao` executable,
/// so every spawned PTY terminal with `~/.openmao/bin` prepended to `PATH` invokes
/// this exact build via bare `mao`.
pub fn ensure_mao_cli_shim() -> Result<PathBuf> {
    ensure_runtime_dirs()?;
    let exe = std::env::current_exe().context("failed to resolve current executable")?;
    let shim = bin_shim_dir().join("mao");
    if shim.exists() || shim.symlink_metadata().is_ok() {
        let _ = std::fs::remove_file(&shim);
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&exe, &shim)
            .with_context(|| format!("failed to symlink {} -> {}", shim.display(), exe.display()))?;
    }
    #[cfg(not(unix))]
    {
        std::fs::copy(&exe, &shim)?;
    }
    Ok(shim)
}
