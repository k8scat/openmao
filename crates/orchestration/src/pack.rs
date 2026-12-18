use anyhow::{bail, Context, Result};
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use openmao_protocol::model::{InstalledPack, PackSource, Workspace};
use openmao_protocol::paths::{backups_dir, packs_dir};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub const OFFICIAL_PACKS_URL: &str = "https://github.com/pub-struct/mao-packs";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawPackManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub input: Vec<PackInputSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackInputSpec {
    pub key: String,
    pub label: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub default: Option<String>,
    #[serde(default)]
    pub required: bool,
}

#[derive(Debug, Clone)]
pub struct PackCheckSummary {
    pub manifest: RawPackManifest,
    pub notes: Vec<String>,
    pub roles: Vec<String>,
    pub agents: Vec<String>,
    pub arrangements: Vec<String>,
    pub custom_commands: Vec<(String, String)>, // (agent_file, command)
    pub sha256: String,
    pub errors: Vec<String>,
}

impl PackCheckSummary {
    pub fn format_review(&self) -> String {
        let mut s = format!(
            "Pack: {} ({}) v{}\n",
            self.manifest.name, self.manifest.id, self.manifest.version
        );
        if !self.manifest.description.is_empty() {
            s.push_str(&format!("  {}\n", self.manifest.description));
        }
        s.push_str(&format!("  Digest: sha256:{}\n", self.sha256));
        s.push_str(&format!(
            "  Contents: {} arrangement(s), {} role(s), {} agent(s), {} note(s)\n",
            self.arrangements.len(),
            self.roles.len(),
            self.agents.len(),
            self.notes.len()
        ));
        if !self.manifest.input.is_empty() {
            s.push_str("  Inputs asked on add:\n");
            for inp in &self.manifest.input {
                s.push_str(&format!(
                    "    - {} ({}){}\n",
                    inp.key,
                    inp.label,
                    if inp.required { " [required]" } else { "" }
                ));
            }
        }
        if !self.custom_commands.is_empty() {
            s.push_str("  Custom commands (installed unapproved until user approves):\n");
            for (agent_name, cmd) in &self.custom_commands {
                s.push_str(&format!("    ! {agent_name}: `{cmd}`\n"));
            }
        }
        if !self.errors.is_empty() {
            s.push_str("  Validation errors:\n");
            for err in &self.errors {
                s.push_str(&format!("    [error] {err}\n"));
            }
        }
        s.trim_end().to_string()
    }
}

pub fn init_pack_dir(dir: &Path, from_slug: Option<&str>) -> Result<String> {
    if dir.exists() {
        let has_entries = std::fs::read_dir(dir)?.next().is_some();
        if has_entries {
            bail!(
                "{} already has files in it; `mao pack init` writes only into a folder that is new or empty",
                dir.display()
            );
        }
    } else {
        std::fs::create_dir_all(dir)?;
    }

    for sub in ["arrangements", "notes", "roles", "agents"] {
        std::fs::create_dir_all(dir.join(sub))?;
    }

    let slug = from_slug.unwrap_or("starter-team");
    let manifest = format!(
        r#"id = "local/{slug}"
name = "{slug}"
version = "0.1.0"
description = "Reusable MAO spatial canvas arrangement pack"
license = "MIT"

[[input]]
key = "goal"
label = "Primary project goal"
default = "Ship clean, tested changes"
required = false
"#
    );
    std::fs::write(dir.join("mao-pack.toml"), manifest)?;
    std::fs::write(
        dir.join("README.md"),
        format!("# {slug}\n\nArrangement pack for OpenMAO.\n"),
    )?;
    std::fs::write(dir.join("LICENSE"), "MIT License\n")?;
    std::fs::write(
        dir.join("icon.svg"),
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5"><rect x="3" y="3" width="18" height="18" rx="4"/></svg>"#,
    )?;
    std::fs::write(
        dir.join("roles/reviewer.md"),
        "You are a careful code reviewer. Verify tests and edge cases before approving.\n",
    )?;
    std::fs::write(
        dir.join("notes/brief.md"),
        "# Brief\n\nCurrent goal: ${input:goal}\n",
    )?;
    std::fs::write(
        dir.join("agents/reviewer.toml"),
        "name = \"Reviewer\"\npreset = \"Codex\"\nrole = \"reviewer\"\ncolor = \"#4685fe\"\n",
    )?;
    std::fs::write(
        dir.join("arrangements/default.json"),
        serde_json::to_string_pretty(&serde_json::json!({
            "name": slug,
            "nodes": [
                {"kind": "agent", "ref": "reviewer", "title": "Reviewer", "x": 100, "y": 120},
                {"kind": "note", "ref": "brief", "title": "Brief — ${input:goal}", "x": 640, "y": 120}
            ],
            "edges": [[0, 1]]
        }))?,
    )?;

    Ok(format!(
        "Initialized pack skeleton in `{}`.\nNext:\n  1. Edit `mao-pack.toml`, `roles/`, `notes/` and `arrangements/`\n  2. Run `mao pack check {}`\n  3. Run `mao pack add {} --yes`",
        dir.display(),
        dir.display(),
        dir.display()
    ))
}

pub fn check_pack_dir(dir: &Path) -> Result<PackCheckSummary> {
    if !dir.is_dir() {
        bail!("`{}` is not a folder", dir.display());
    }
    let manifest_path = dir.join("mao-pack.toml");
    if !manifest_path.exists() {
        bail!(
            "`{}` has no `mao-pack.toml`",
            dir.display()
        );
    }

    let raw_toml = std::fs::read_to_string(&manifest_path)?;
    let manifest: RawPackManifest =
        toml::from_str(&raw_toml).context("invalid `mao-pack.toml`")?;

    let mut errors = Vec::new();
    if !manifest.id.contains('/') {
        errors.push("`id` in mao-pack.toml must have the shape `publisher/name`.".to_string());
    }
    for req_file in ["README.md", "LICENSE"] {
        if !dir.join(req_file).exists() {
            errors.push(format!("Missing required file `{req_file}`."));
        }
    }

    let allowed_top = [
        "mao-pack.toml",
        "README.md",
        "LICENSE",
        "icon.svg",
        "arrangements",
        "notes",
        "roles",
        "agents",
    ];
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let fname = entry.file_name().to_string_lossy().to_string();
        if fname.starts_with('.') {
            continue;
        }
        if !allowed_top.contains(&fname.as_str()) {
            errors.push(format!(
                "`{fname}` is not part of the pack format; a pack holds mao-pack.toml, README.md, LICENSE, icon.svg, arrangements/*.json, notes/*.md, roles/*.md and agents/*.toml"
            ));
        }
    }

    let mut hasher = Sha256::new();
    hasher.update(raw_toml.as_bytes());

    let collect_files = |sub: &str, ext: &str, hasher: &mut Sha256| -> Result<Vec<(String, String)>> {
        let mut list = Vec::new();
        let p = dir.join(sub);
        if p.is_dir() {
            let mut entries: Vec<_> = std::fs::read_dir(&p)?.filter_map(|e| e.ok()).collect();
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                let name = e.file_name().to_string_lossy().to_string();
                if name.starts_with('.') {
                    continue;
                }
                if name.ends_with(ext) {
                    let body = std::fs::read_to_string(e.path())?;
                    hasher.update(name.as_bytes());
                    hasher.update(body.as_bytes());
                    list.push((name, body));
                }
            }
        }
        Ok(list)
    };

    let arrangements = collect_files("arrangements", ".json", &mut hasher)?;
    let notes = collect_files("notes", ".md", &mut hasher)?;
    let roles = collect_files("roles", ".md", &mut hasher)?;
    let agents = collect_files("agents", ".toml", &mut hasher)?;

    // Enforce `${input:key}` forbidden contexts (`roles/`, `agents/`, and code blocks in `notes/`)
    let input_re = regex::Regex::new(r"(?:^|[^$])\$\{input:([a-zA-Z0-9_-]+)\}").unwrap();
    for (rname, rbody) in &roles {
        if input_re.is_match(rbody) {
            errors.push(format!(
                "`roles/{rname}` may not contain `${{input:...}}` references."
            ));
        }
    }

    let mut custom_commands = Vec::new();
    for (aname, abody) in &agents {
        if input_re.is_match(abody) {
            errors.push(format!(
                "`agents/{aname}` may not contain `${{input:...}}` references."
            ));
        }
        if let Ok(val) = abody.parse::<toml::Value>() {
            if let Some(cmd) = val.get("command").and_then(|v| v.as_str()) {
                custom_commands.push((aname.clone(), cmd.to_string()));
            }
        }
    }

    for (nname, nbody) in &notes {
        let mut in_code = false;
        for (idx, line) in nbody.lines().enumerate() {
            if line.trim_start().starts_with("```") {
                in_code = !in_code;
            } else if in_code && input_re.is_match(line) {
                errors.push(format!(
                    "`notes/{nname}` line {}: `${{input:...}}` is forbidden inside code blocks.",
                    idx + 1
                ));
            }
        }
    }

    let sha256 = format!("{:x}", hasher.finalize());

    Ok(PackCheckSummary {
        manifest,
        notes: notes.into_iter().map(|(n, _)| n).collect(),
        roles: roles.into_iter().map(|(n, _)| n).collect(),
        agents: agents.into_iter().map(|(n, _)| n).collect(),
        arrangements: arrangements.into_iter().map(|(n, _)| n).collect(),
        custom_commands,
        sha256,
        errors,
    })
}

pub fn install_pack_from_dir(
    dir: &Path,
    source_id: &str,
    approve_commands: bool,
) -> Result<(InstalledPack, PackCheckSummary)> {
    let summary = check_pack_dir(dir)?;
    if !summary.errors.is_empty() {
        bail!(
            "This pack does not pass `mao pack check` yet:\n{}",
            summary.errors.join("\n")
        );
    }
    let dest = packs_dir().join(summary.manifest.id.replace('/', "__"));
    if dest.exists() {
        std::fs::remove_dir_all(&dest)?;
    }
    copy_dir_recursive(dir, &dest)?;
    let has_cmds = !summary.custom_commands.is_empty();
    let installed = InstalledPack {
        id: summary.manifest.id.clone(),
        version: summary.manifest.version.clone(),
        source_id: source_id.to_string(),
        local_path: dest,
        sha256: summary.sha256.clone(),
        has_unapproved_commands: has_cmds && !approve_commands,
        commands_approved: !has_cmds || approve_commands,
    };
    Ok((installed, summary))
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let target = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else if ty.is_file() {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

pub fn default_pack_sources() -> Vec<PackSource> {
    vec![PackSource {
        id: "official".to_string(),
        name: "MAO official".to_string(),
        url: OFFICIAL_PACKS_URL.to_string(),
        enabled: true,
        official: true,
        last_refreshed: None,
    }]
}

pub fn create_workspace_backup(
    workspace: &Workspace,
    out_path: Option<&Path>,
) -> Result<PathBuf> {
    let dest = if let Some(p) = out_path {
        if !p.is_absolute() {
            bail!("`--out` must be an absolute path ending in `.mao-backup`");
        }
        let s = p.to_string_lossy();
        if !s.ends_with(".mao-backup") {
            bail!("`--out` must end in `.mao-backup`");
        }
        if p.exists() {
            bail!("backup destination `{}` already exists", p.display());
        }
        p.to_path_buf()
    } else {
        std::fs::create_dir_all(backups_dir())?;
        let ts = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let slug: String = workspace
            .name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
            .collect();
        backups_dir().join(format!("{slug}-{ts}.mao-backup"))
    };

    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let payload = serde_json::to_vec_pretty(&serde_json::json!({
        "format": "openmao-backup-v1",
        "created_at": chrono::Utc::now().timestamp(),
        "workspace": workspace,
    }))?;
    let manifest = serde_json::to_vec_pretty(&serde_json::json!({
        "format": "openmao-backup-v1",
        "workspace_id": workspace.id,
        "workspace_name": workspace.name,
        "canvas_count": workspace.canvases.len(),
        "created_at": chrono::Utc::now().to_rfc3339(),
    }))?;

    let file = std::fs::File::create(&dest)?;
    let enc = GzEncoder::new(file, Compression::default());
    let mut tar = tar::Builder::new(enc);

    let mut header = tar::Header::new_gnu();
    header.set_size(manifest.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    tar.append_data(&mut header, "manifest.json", manifest.as_slice())?;

    let mut ws_header = tar::Header::new_gnu();
    ws_header.set_size(payload.len() as u64);
    ws_header.set_mode(0o644);
    ws_header.set_cksum();
    tar.append_data(&mut ws_header, "workspace.json", payload.as_slice())?;

    tar.finish()?;
    Ok(dest)
}

pub fn restore_workspace_backup(backup_path: &Path) -> Result<Workspace> {
    let file = std::fs::File::open(backup_path)
        .with_context(|| format!("failed to open backup `{}`", backup_path.display()))?;
    let dec = GzDecoder::new(file);
    let mut archive = tar::Archive::new(dec);
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.to_string_lossy().to_string();
        if path == "workspace.json" {
            let mut buf = Vec::new();
            std::io::Read::read_to_end(&mut entry, &mut buf)?;
            let val: serde_json::Value = serde_json::from_slice(&buf)?;
            let ws: Workspace = serde_json::from_value(
                val.get("workspace")
                    .cloned()
                    .context("backup missing `workspace` field")?,
            )?;
            return Ok(ws);
        }
    }
    bail!("backup validation failed: it has no `workspace.json`")
}

pub fn list_workspace_backups() -> Result<Vec<(PathBuf, u64, String)>> {
    let dir = backups_dir();
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut items = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let p = entry.path();
        if p.to_string_lossy().ends_with(".mao-backup") {
            let meta = entry.metadata()?;
            let mtime = meta
                .modified()
                .ok()
                .map(|t| {
                    let dt: chrono::DateTime<chrono::Local> = t.into();
                    dt.format("%Y-%m-%d %H:%M:%S").to_string()
                })
                .unwrap_or_else(|| "-".to_string());
            items.push((p, meta.len(), mtime));
        }
    }
    items.sort_by(|a, b| b.2.cmp(&a.2));
    Ok(items)
}
