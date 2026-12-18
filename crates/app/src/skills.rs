use anyhow::Result;
use openmao_protocol::paths::agent_skills_dir;
use std::path::{Path, PathBuf};

pub const BUNDLED_SKILLS: &[(&str, &str)] = &[
    (
        "mao",
        r#"---
name: mao
description: Collaborate with connected AI agents, sticky notes, flows, and packs on the OpenMAO spatial canvas via the `mao` CLI.
user-invocable: true
---

# MAO Inter-Agent Communication

Invoke `mao` directly in your terminal (`~/.openmao/bin` is first on `PATH`, and `$MAO_CLI` points to this exact executable).

## Core Commands
- `mao list` — inspect your identity, Orchestrator status, connected agents, cross-canvas peers, notes, and portals.
- `mao ask [--workstream W1] "Agent" "prompt"` — send a task to a connected peer and wait for `mao result`.
- `mao send [--workstream W1] "Agent" "prompt"` — queue a task asynchronously and receive its task ID.
- `mao ask --batch '{"A":"...","B":"..."}'` — dispatch parallel prompts to multiple connected agents.
- `mao ask "Agent" --raw "2\n"` — send raw keys/escapes to answer an interactive menu seen via `mao check`.
- `mao check "Agent"` — read a connected local-canvas agent's current screen.
- `mao tasks` / `mao wait <task-id>` — inspect outstanding/unread tasks and retrieve answers.
- `mao progress <task-id> <done>/<total> [--title "..."] [--now "..."]` — publish task checklist progress.
- `mao result [--outcome <choice> | --failed] <task-id> "<summary>"` — complete a task assigned to you.
- `mao ask-person [--workstream W1] "question" [--options "A|B"] [--decision] [--blocking]` — raise a decision card in the user's queue (Orchestrator or standalone agent only).
- `mao note read|write|edit|append "Note"` — read or update connected Markdown notes (flow notes are read-only).
- `mao pack init|check|add|search|list|remove|publish --dry-run` and `mao source list|add|enable|disable|refresh`.
"#,
    ),
    (
        "mao-chat",
        r#"---
name: mao-chat
description: Reply in MAO Chat's 7-colour message threads (`red`, `orange`, `yellow`, `green`, `blue`, `purple`, `grey`) when a prompt arrives under `--- MAO Chat ---`.
user-invocable: true
---

# MAO Chat

When a node is in **Chat Mode**, terminal stdout is hidden from the user. Always reply via `mao say`:

- `mao say "Markdown reply"` / `printf '...' | mao say` / `mao say --file notes.md` — posts a reply bubble and closes your turn.
- `mao say --file /abs/path/image.png` or `mao say "Summary" --attach /abs/path/report.pdf` — attach images/files on your final reply.
- `mao say --progress "Running tests"` — posts an interim trace step while keeping your turn open.
- Structured progress chips:
  - `mao say --progress --read src/lib.rs`
  - `mao say --progress --ran "cargo test" [--failed "1 failed"]`
  - `mao say --progress "for review" --asked Reviewer`
- Thread recovery: `mao chat recall [colour|list] [--turns N | --all | --last day|week|month] [--json]`.
"#,
    ),
    (
        "mao-flows",
        r#"---
name: mao-flows
description: Author, validate (`mao flow check`), run, and answer deterministic multi-stage `flow` pipelines written inside Markdown notes.
user-invocable: true
---

# MAO Flows

A flow is a fenced ```` ```flow ```` block in a note defining stages (`agent`, `script`, `ask the person`, `notify the person`, `end`), outcome arrows (`-> approved: land | changes: fix (at most 3 times, then escalate)`), and `## <stage>` prompt sections below the fence using `{{input}}`, `{{stage.output}}`, `{{stage.output?}}`, and `{{stage.outcome}}`.

- `mao flow new [name]` — print a valid starter flow note.
- `mao flow check <file.md|-> [--json]` — offline static validator (exit `0` ok, `1` flow error, `2` fatal/missing).
- `mao flow status | start <name> [--input "..."] | stop <name> | runs <name> | show <name> [--run N]` (Orchestrator; script flows require user Start on the canvas).
- Answer a stage assigned to you with `mao result --outcome <choice> <task-id> "<summary>"` or `mao result --failed <task-id> "<why>"`.
"#,
    ),
    (
        "mao-manager",
        r#"---
name: mao-manager
description: Assemble and wire teams on the spatial canvas as an Orchestrator (`recruit`, `dismiss`, `connect`, `sleep`, `wake`, `role`, `workstream`, `backup`).
user-invocable: true
---

# MAO Team Orchestration

Requires the **Orchestrator** switch on your terminal:
- `mao preset list` — list valid presets (`Claude Code`, `Codex`, `OpenCode`, `Grok`, `Antigravity`, `Kimi Code`, `Gemini`, `Aider`, `Shell`). Ask the user before recruiting.
- `mao recruit "Name" --preset "Codex" [--role "Builder"] [--replace "Old"] [--layer L] [--canvas C] [--dir PATH] [--model M] [--effort E]`
- `mao dismiss "Name"` / `mao start "DraftName"`
- `mao sleep <Agent> [--now]` / `mao sleep --canvas [<Canvas>] [--now]` / `mao wake <Agent>` / `mao wake --canvas [<Canvas>]`
- `mao connect "From" "To" [--layer L | --canvas C]`
- `mao note create|stack|unstack|delete` and `mao portal create`
- `mao role list|show|create|edit|write|assign`
- `mao workstream new|list|show|status|rename|done|attach`
- `mao backup create [--out /abs/path.mao-backup] | list`
"#,
    ),
    (
        "mao-portal",
        r#"---
name: mao-portal
description: Automate embedded CDP browser portals on the canvas (`snapshot`, `@e1` refs, `click`, `fill`, `type`, `wait`, `screenshot`, `resize`, `ua`).
user-invocable: true
---

# MAO Browser Portal Automation

- `mao portal create <url> ["Name"] [--size WxH]` (Orchestrator)
- `mao portal snapshot "Portal"` — returns `@e1`, `@e2` interactive element refs with `[x,y WxH]` boxes (masks password fields).
- `mao portal navigate | edit --url | info | screenshot "Portal" [out.png]`
- `mao portal click | fill | type | key | selectall | clear | hover | focus | select | check | uncheck | scroll | scrollintoview | drag`
- `mao portal wait "Portal" <selector | --text "..." | --url ... | --gone ...> [--timeout 30s]`
- `mao portal text | html | evaluate | logs-start | logs | resize W H | ua <preset>`
"#,
    ),
    (
        "mao-portal-apps",
        r#"---
name: mao-portal-apps
description: Drive hosted native desktop GUI applications on the canvas via accessibility `@e` snapshots, screenshots, and background pointer/keyboard input.
user-invocable: true
---

# MAO Desktop App Automation

- `mao portal apps` / `mao portal apps --available`
- `mao portal create --app [--name N] [--size WxH] [--] <program> [args...]` (Orchestrator)
- `mao portal snapshot "App"` / `mao portal screenshot "App" [out.png]` / `mao portal info "App"`
- `mao portal click | doubleclick | rightclick | hover | drag | scroll | type | paste | key | hold | run | wait | relaunch "App" ...`
"#,
    ),
    (
        "mao-portal-devices",
        r#"---
name: mao-portal-devices
description: Drive Android emulators/phones (`adb` + `uiautomator`) and macOS Xcode iOS Simulators (`simctl` + injected UIKit accessibility agent) on the canvas.
user-invocable: true
---

# MAO Mobile Device & Simulator Automation

- `mao portal devices` — list booted Android devices, unbooted AVDs, and macOS Xcode Simulators.
- `mao portal create --simulator <id> ["Name"]` (Orchestrator)
- `mao portal snapshot "Phone"` / `mao portal screenshot "Phone"` / `mao portal info "Phone"`
- `mao portal click | swipe | drag | scroll | type | key | button (home|lock|side) | launch | terminate | navigate | rotate | wait --text "..." | boot | shutdown`
- `mao portal adb "Phone" <adb-args...>` — raw `adb` passthrough on Android (serial `-s` is supplied automatically).
"#,
    ),
    (
        "mao-routines",
        r#"---
name: mao-routines
description: Schedule recurring agent prompts, flow triggers, sleep/wake schedules, and desktop reminders (`mao routine`).
user-invocable: true
---

# MAO Routines

Requires **Orchestrator**:
- `mao routine list` / `mao routine show "Name"`
- `mao routine create "Name" --command "..." <--every 30m | --daily 09:00 | --weekly mon,wed,fri@09:00 | --once "2026-12-20 15:00" | --github owner/repo --on ci-failed:main> [--terminal "Name" | --reminder | --flow "Name" | --agent claude | --sleep-agents | --wake-agents] [--pre-run "cmd"] [--count N] [--no-skip-if-busy]`
- `mao routine edit | enable | disable | run | delete`
"#,
    ),
    (
        "mao-workspace",
        r#"---
name: mao-workspace
description: Provision workspaces, folders, project canvases, and isolated Git worktree layers (`mao workspace`, `mao canvas`, `mao layer`).
user-invocable: true
---

# MAO Workspace & Git Worktree Layers

- `mao layer list` / `mao layer status ["Text"] [--state working|blocked|review|done] [--progress 2/5] [--clear]` (any terminal)
- Orchestrator commands:
  - `mao workspace list | create "Name" | rename "Old" "New"`
  - `mao canvas create "Name" --dir PATH [--workspace W] [--folder F | --root] [--from Source] [--icon NAME] | move | rename`
  - `mao layer create "Name" [--branch B] [--existing-branch] [--copy-main]`
  - `mao layer archive "Name" [--save-changes] [--force]` / `mao layer restore "Name"`
  - `mao layer merge "Name" [--into BRANCH] [--keep-layer] [--dry-run]` (from Main)
  - `mao layer repos | repo add PATH [--name N] | repo remove N`
"#,
    ),
];

/// Writes the 9 clean-room skills into `~/.openmao/agent-skills/` (always safe & isolated).
pub fn materialize_isolated_skills() -> Result<PathBuf> {
    let base = agent_skills_dir();
    write_skills_into(&base)?;
    Ok(base)
}

/// Also writes skills into a specific directory (e.g. `OpenMAO.app/Contents/Resources/agent-skills`
/// or user-requested CLI skill folders via `mao skills install`).
pub fn write_skills_into(target_root: &Path) -> Result<()> {
    std::fs::create_dir_all(target_root)?;
    for (name, content) in BUNDLED_SKILLS {
        let dir = target_root.join(name);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("SKILL.md"), content)?;
    }
    Ok(())
}

pub fn install_bundled_agent_skills_scoped(
    custom_dir: Option<&Path>,
    install_global: bool,
) -> Result<PathBuf> {
    if let Some(dir) = custom_dir {
        write_skills_into(dir)?;
        return Ok(dir.to_path_buf());
    }
    let isolated = materialize_isolated_skills()?;
    if install_global {
        if let Some(home) = dirs::home_dir() {
            for rel in [
                ".agents/skills",
                ".claude/skills",
                ".codex/skills",
                ".config/opencode/skills",
            ] {
                let parent_check = rel.split('/').next().unwrap_or("");
                if rel.starts_with(".agents") || home.join(parent_check).exists() {
                    write_skills_into(&home.join(rel))?;
                }
            }
        }
    }
    Ok(isolated)
}

pub fn install_bundled_agent_skills() -> Result<()> {
    let _ = install_bundled_agent_skills_scoped(None, false)?;
    Ok(())
}
