use anyhow::{bail, Context, Result};
use openmao_protocol::paths::worktrees_root_dir;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitChangeEntry {
    pub status: String, // "M", "A", "D", "R", "??"
    pub staged: bool,
    pub path: String,
}

pub fn is_git_repo(dir: &Path) -> bool {
    dir.join(".git").exists()
        || Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["rev-parse", "--is-inside-work-tree"])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
}

pub fn current_git_branch(dir: &Path) -> String {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["symbolic-ref", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "main".to_string())
}

pub fn has_uncommitted_changes(dir: &Path) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["status", "--porcelain"])
        .output()
        .map(|o| !String::from_utf8_lossy(&o.stdout).trim().is_empty())
        .unwrap_or(false)
}

pub fn slugify_branch(name: &str, suffix_hex: &str) -> String {
    let mut s = String::new();
    let mut last_dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            s.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !s.is_empty() {
            s.push('-');
            last_dash = true;
        }
    }
    let clean = s.trim_matches('-');
    let base = if clean.is_empty() { "layer" } else { clean };
    format!("{base}-{suffix_hex}")
}

pub fn create_git_worktree(
    main_repo: &Path,
    canvas_id: &str,
    layer_slug: &str,
    branch_name: &str,
    existing_branch: bool,
) -> Result<PathBuf> {
    let wt_dir = worktrees_root_dir().join(canvas_id).join(layer_slug);
    if let Some(parent) = wt_dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if wt_dir.exists() {
        let _ = std::fs::remove_dir_all(&wt_dir);
    }

    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(main_repo).arg("worktree").arg("add");
    if existing_branch {
        cmd.arg(&wt_dir).arg(branch_name);
    } else {
        cmd.arg("-b").arg(branch_name).arg(&wt_dir);
    }
    let out = cmd.output().context("failed to execute git worktree add")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        bail!("git worktree add failed: {stderr}");
    }
    Ok(wt_dir)
}

pub fn archive_git_worktree(
    main_repo: &Path,
    worktree_path: &Path,
    save_changes: bool,
) -> Result<()> {
    if worktree_path.exists() {
        if has_uncommitted_changes(worktree_path) {
            if save_changes {
                let _ = Command::new("git")
                    .arg("-C")
                    .arg(worktree_path)
                    .args(["add", "-A"])
                    .output();
                let commit_out = Command::new("git")
                    .arg("-C")
                    .arg(worktree_path)
                    .args(["commit", "-m", "WIP: saved by mao layer archive"])
                    .output()?;
                if !commit_out.status.success() {
                    bail!(
                        "failed to commit uncommitted work before archiving: {}",
                        String::from_utf8_lossy(&commit_out.stderr).trim()
                    );
                }
            } else {
                bail!("layer has uncommitted changes; pass --save-changes to commit them first");
            }
        }
        let out = Command::new("git")
            .arg("-C")
            .arg(main_repo)
            .args(["worktree", "remove", "--force"])
            .arg(worktree_path)
            .output()?;
        if !out.status.success() && worktree_path.exists() {
            let _ = std::fs::remove_dir_all(worktree_path);
            let _ = Command::new("git")
                .arg("-C")
                .arg(main_repo)
                .args(["worktree", "prune"])
                .output();
        }
    }
    Ok(())
}

pub fn merge_layer_branch(
    main_repo: &Path,
    layer_worktree: &Path,
    layer_branch: &str,
    into_branch: Option<&str>,
    dry_run: bool,
) -> Result<String> {
    let mut problems = Vec::new();
    if layer_worktree.exists() && has_uncommitted_changes(layer_worktree) {
        problems.push("uncommitted work on the layer".to_string());
    }
    if has_uncommitted_changes(main_repo) {
        problems.push("uncommitted work on Main".to_string());
    }
    if main_repo.join(".git/MERGE_HEAD").exists() || main_repo.join(".git/rebase-merge").exists() {
        problems.push("Main is in the middle of a merge or rebase".to_string());
    }
    let current = current_git_branch(main_repo);
    let target_branch = into_branch.unwrap_or(&current);
    if target_branch == layer_branch {
        problems.push(format!(
            "the layer works on {layer_branch} itself, so there is nothing to merge it into"
        ));
    }
    if !problems.is_empty() {
        bail!("cannot merge layer `{layer_branch}`: {}", problems.join("; "));
    }

    let count_out = Command::new("git")
        .arg("-C")
        .arg(main_repo)
        .args([
            "rev-list",
            "--count",
            &format!("{target_branch}..{layer_branch}"),
        ])
        .output()?;
    if !count_out.status.success() {
        bail!(
            "there is no branch `{target_branch}` or `{layer_branch}` to merge: {}",
            String::from_utf8_lossy(&count_out.stderr).trim()
        );
    }
    let ahead: u32 = String::from_utf8_lossy(&count_out.stdout)
        .trim()
        .parse()
        .unwrap_or(0);
    if ahead == 0 {
        bail!("nothing to merge: `{layer_branch}` has 0 commits ahead of `{target_branch}`");
    }

    let ff_check = Command::new("git")
        .arg("-C")
        .arg(main_repo)
        .args(["merge-base", "--is-ancestor", target_branch, layer_branch])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    if dry_run {
        if ff_check {
            return Ok(format!(
                "Fast-forward {target_branch} by {ahead} commit{}",
                if ahead == 1 { "" } else { "s" }
            ));
        } else {
            return Ok(format!(
                "Merge {ahead} commit{} from {layer_branch} into {target_branch}",
                if ahead == 1 { "" } else { "s" }
            ));
        }
    }

    if target_branch != current {
        let co = Command::new("git")
            .arg("-C")
            .arg(main_repo)
            .args(["checkout", target_branch])
            .output()?;
        if !co.status.success() {
            bail!(
                "could not checkout `{target_branch}`: {}",
                String::from_utf8_lossy(&co.stderr).trim()
            );
        }
    }

    let merge_out = Command::new("git")
        .arg("-C")
        .arg(main_repo)
        .args(["merge", "--no-edit", layer_branch])
        .output()?;
    if !merge_out.status.success() {
        let _ = Command::new("git")
            .arg("-C")
            .arg(main_repo)
            .args(["merge", "--abort"])
            .output();
        bail!(
            "merge would conflict and was aborted cleanly: {}",
            String::from_utf8_lossy(&merge_out.stdout).trim()
        );
    }

    Ok(format!(
        "Merged {ahead} commit{} from `{layer_branch}` into `{target_branch}`.",
        if ahead == 1 { "" } else { "s" }
    ))
}

pub fn git_list_changes(repo: &Path) -> Vec<GitChangeEntry> {
    let Ok(out) = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["status", "--porcelain=v1", "--untracked-files=all"])
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut entries = Vec::new();
    for line in text.lines() {
        if line.len() < 4 {
            continue;
        }
        let xy = &line[..2];
        let path = line[3..].trim().to_string();
        if xy == "??" {
            entries.push(GitChangeEntry {
                status: "??".to_string(),
                staged: false,
                path,
            });
        } else {
            let x = xy.chars().next().unwrap_or(' ');
            let y = xy.chars().nth(1).unwrap_or(' ');
            if x != ' ' {
                entries.push(GitChangeEntry {
                    status: x.to_string(),
                    staged: true,
                    path: path.clone(),
                });
            }
            if y != ' ' {
                entries.push(GitChangeEntry {
                    status: y.to_string(),
                    staged: false,
                    path,
                });
            }
        }
    }
    entries
}

pub fn git_diff_file(repo: &Path, path: &str, staged: bool) -> String {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(repo).arg("diff");
    if staged {
        cmd.arg("--cached");
    }
    cmd.arg("--").arg(path);
    if let Ok(out) = cmd.output() {
        let diff = String::from_utf8_lossy(&out.stdout).into_owned();
        if !diff.trim().is_empty() {
            return diff;
        }
    }
    // Untracked fallback: preview file lines prefixed with `+`
    let full = repo.join(path);
    if let Ok(body) = std::fs::read_to_string(&full) {
        let mut s = format!("--- /dev/null\n+++ b/{path}\n");
        for l in body.lines().take(300) {
            s.push('+');
            s.push_str(l);
            s.push('\n');
        }
        return s;
    }
    String::from("(no diff)")
}

pub fn git_stage_file(repo: &Path, path: &str) -> Result<()> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["add", "--", path])
        .output()?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

pub fn git_unstage_file(repo: &Path, path: &str) -> Result<()> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["reset", "HEAD", "--", path])
        .output()?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

pub fn git_commit(repo: &Path, message: &str) -> Result<String> {
    if message.trim().is_empty() {
        bail!("commit message cannot be empty");
    }
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["commit", "-m", message.trim()])
        .output()?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}
