use anyhow::{bail, Result};
use openmao_orchestration::flow::{parse_and_check_flow_markdown, starter_flow_markdown};
use openmao_orchestration::pack::{
    check_pack_dir, init_pack_dir, install_pack_from_dir,
};
use openmao_orchestration::routine::parse_interval_seconds;
use openmao_orchestration::server::send_bridge_request_blocking;
use openmao_protocol::model::{
    ChatProgressKind, LayerWorkState, NavigatorState, PackSource, RoutineSchedule, RoutineTarget,
};
use openmao_protocol::paths::{expand_tilde, state_file_path};
use openmao_protocol::rpc::{BridgeRequest, BridgeResponse};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::PathBuf;

pub const CLI_HELP: &str = r#"OpenMAO (mao) v0.18.26 — Spatial Multi-Agent Development Workspace & Bridge CLI

Usage:
  mao                                   Launch the native Metal spatial canvas desktop app
  mao --version                         Print version and executable path
  mao help                              Print this help summary
  mao skills install                    Install all 9 MAO agent skills into ~/.agents/skills, ~/.claude/skills, ~/.codex/skills

Inter-Agent & Task Commands:
  mao list [--all]                      List connected agents, drafts, cross-canvas peers, notes and portals
  mao peers                             Connected agents as JSON
  mao ask [--workstream W] <agent> <prompt...>
  mao ask --batch '{"A":"...","B":"..."}'
  mao ask <agent> --raw "<keys>"        Send raw keystrokes/escapes (\n, \t, \e, \x03) to terminal
  mao send [--workstream W] <agent> <prompt...>
  mao wait <task-id>                    Collect completed task answer
  mao check <agent>                     Read agent's current terminal screen output
  mao tasks                             List open or unread tasks as JSON
  mao next [timeout-ms]                 Dequeue next pending task as JSON
  mao result [--outcome <name> | --failed] <task-id> [--] <summary...>
  mao progress <task-id> <done>/<total> [--title "..."] [--now "..."]
  mao agent state working|waiting|done
  mao agent-event [--permission]

MAO Chat (7-Colour Ribbon Threads):
  mao say ["text"] [--file PATH] [--attach PATH]...
  mao say --progress ["text"] [--read PATH | --ran "CMD" [--failed "WHY"] | --asked PEER]
  mao chat recall [colour|list] [--turns N | --all | --last day|week|month] [--json]

Human Decision Queue & Workstreams:
  mao ask-person [--workstream W] "question" [--options "A|B"] [--decision] [--blocking]
  mao ask-person --list [--all] | --resolve P7 ["reason"] | --withdraw P7 "reason"
  mao workstream new "Title" | list [--all] | show W1 | status W1 "summary" [--blocked] | rename W1 "Title" | done W1 ["note"] | attach W1 <task-id>...

Notes, Binders & Flows:
  mao note list | read "Name" [start [count]] | write "Name" "text" | edit "Name" "old" "new" | append "Name" "text"
  mao note create "Name" [content...] [--stack ["Binder"]] [--layer L | --canvas C] [--connect Peer]
  mao note stack "Note" ["Binder"] | unstack "Note" | delete "Note"
  mao flow check <note.md|-> [--json] | new [name...]
  mao flow status | start <name> [--input "..."] | stop <name> | runs <name> | show <name> [--run N]

Orchestrator Team, Workspace, Canvas & Git Worktree Layers:
  mao recruit "Name" [--preset "Codex"] [--role "Builder"] [--replace "Old"] [--layer L] [--canvas C] [--dir PATH] [--model ID] [--effort LEVEL] [--connect Peer]
  mao dismiss "Name" | start "Name" | connect "From" "To" [--layer L | --canvas C]
  mao sleep <agent> [--now] | sleep --canvas [<canvas>] [--now] | wake <agent> | wake --canvas [<canvas>]
  mao preset list
  mao role list | show "Name" | create "Name" "Prompt" [--scope current|global] | edit "Name" "old" "new" | write "Name" "Prompt" | assign "Agent" "Role"|--none
  mao workspace list | create "Name" | rename "Old" "New"
  mao canvas create "Name" --dir PATH [--workspace W] [--folder F | --root] [--from Source] [--icon NAME] | move "Name" (--folder F | --root) | rename "Old" "New"
  mao layer list | status ["Text"] [--state working|blocked|review|done] [--progress 2/5] [--layer L] [--clear]
  mao layer create "Name" [--branch B] [--existing-branch] [--copy-main] | archive "Name" [--save-changes] [--force] | restore "Name" | merge "Name" [--into B] [--keep-layer] [--dry-run]
  mao layer repos | repo add PATH [--name N] | repo remove N
  mao routine list | show "Name" | create "Name" --command "..." <--every|--daily|--weekly|--once|--github REPO --on EVENT> [options] | edit ... | enable "Name" | disable "Name" | run "Name" | delete "Name"
  mao notify "Message"
  mao backup create [--workspace "Name"] [--out PATH.mao-backup] | list

Portals (Browser CDP, Native Desktop Apps & Android / Xcode Simulators):
  mao portal create <url> ["Name"] [--size WxH] | create --simulator <id> ["Name"] | create --app [--name N] [--size WxH] [--] <program> [args...]
  mao portal devices | apps [--available] | list --all | close "Portal"
  mao portal snapshot | screenshot | info | navigate | edit | click | doubleclick | rightclick | fill | type | paste | key | hover | focus | select | check | uncheck | clear | selectall | scroll | scrollintoview | drag | swipe | wait | text | html | evaluate | logs-start | logs | resize | ua | button | launch | terminate | rotate | boot | shutdown | relaunch | hold | run | adb

Packs, Sources & Agent Hooks:
  mao pack init <dir> [--from <slug>] | check <dir> | add <dir|id> [--yes] [--approve-commands] | search [query] | update [<id>] [--yes] | list | remove <id> | publish <dir> --dry-run
  mao source list | add <url|folder> [--name N] | remove <id> | refresh [<id>] | enable <id> | disable <id> | set-url <id> <url>
  mao hooks remove kimi|codex
"#;

pub fn run_cli(args: Vec<String>) -> i32 {
    match dispatch_cli(&args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("mao: {e}");
            1
        }
    }
}

fn dispatch_cli(args: &[String]) -> Result<i32> {
    let cmd = args[0].as_str();
    let rest = &args[1..];

    match cmd {
        "--version" | "-V" | "version" => {
            let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("mao"));
            println!("mao {} ({})", openmao_protocol::VERSION, exe.display());
            Ok(0)
        }
        "--help" | "-h" | "help" => {
            print!("{CLI_HELP}");
            Ok(0)
        }
        "skills" => {
            if rest.first().map(String::as_str) == Some("install") {
                let custom_dir = rest
                    .windows(2)
                    .find(|w| w[0] == "--dir")
                    .map(|w| expand_tilde(&w[1]));
                let global = rest.iter().any(|a| a == "--global");
                let out = crate::skills::install_bundled_agent_skills_scoped(
                    custom_dir.as_deref(),
                    global,
                )?;
                println!("Installed 9 OpenMAO agent skills into {}.", out.display());
                Ok(0)
            } else {
                bail!("Usage: mao skills install [--dir <path>] [--global]");
            }
        }
        "list" => {
            let all = rest.iter().any(|a| a == "--all");
            call_bridge(BridgeRequest::List { all })
        }
        "peers" => call_bridge(BridgeRequest::PeersJson),
        "tasks" => call_bridge(BridgeRequest::TasksJson),
        "wait" => {
            let id: u64 = rest
                .first()
                .ok_or_else(|| anyhow::anyhow!("Usage: mao wait <task-id>"))?
                .parse()?;
            call_bridge(BridgeRequest::WaitTask { task_id: id })
        }
        "check" => {
            let agent = rest
                .first()
                .ok_or_else(|| anyhow::anyhow!("Usage: mao check <agent>"))?
                .clone();
            call_bridge(BridgeRequest::CheckAgent { agent })
        }
        "next" => {
            let timeout_ms = rest.first().and_then(|s| s.parse::<u64>().ok());
            call_bridge(BridgeRequest::NextTask { timeout_ms })
        }
        "send" | "ask" => parse_send_or_ask(cmd == "ask", rest),
        "result" => parse_result(rest),
        "progress" => parse_progress(rest),
        "agent" => {
            if rest.first().map(String::as_str) == Some("state") {
                let st = rest
                    .get(1)
                    .ok_or_else(|| anyhow::anyhow!("Usage: mao agent state working|waiting|done"))?
                    .clone();
                call_bridge(BridgeRequest::AgentState { state: st })
            } else {
                bail!("Usage: mao agent state working|waiting|done");
            }
        }
        "agent-event" => {
            let permission = rest.iter().any(|a| a == "--permission");
            if rest.iter().any(|a| a == "--if-bridged") && std::env::var("MAO_PEER_ID").is_err() {
                return Ok(0);
            }
            let _ = send_bridge_request_blocking(
                None,
                BridgeRequest::AgentEvent {
                    permission,
                    payload: None,
                },
            );
            Ok(0)
        }
        "say" => parse_say(rest),
        "chat" => parse_chat(rest),
        "ask-person" => parse_ask_person(rest),
        "workstream" => parse_workstream(rest),
        "note" => parse_note(rest),
        "flow" => parse_flow(rest),
        "recruit" => parse_recruit(rest),
        "dismiss" => {
            let name = rest
                .first()
                .ok_or_else(|| anyhow::anyhow!("Usage: mao dismiss \"Name\""))?
                .clone();
            call_bridge(BridgeRequest::Dismiss { name })
        }
        "start" => {
            let name = rest
                .first()
                .ok_or_else(|| anyhow::anyhow!("Usage: mao start \"Name\""))?
                .clone();
            call_bridge(BridgeRequest::StartDraft { name })
        }
        "sleep" => parse_sleep_wake(true, rest),
        "wake" => parse_sleep_wake(false, rest),
        "connect" => parse_connect(rest),
        "preset" => {
            if rest.first().map(String::as_str) == Some("list") {
                call_bridge(BridgeRequest::PresetList)
            } else {
                bail!("Usage: mao preset list");
            }
        }
        "role" => parse_role(rest),
        "notify" => {
            let msg = rest.join(" ");
            if msg.trim().is_empty() {
                bail!("Usage: mao notify \"Message\"");
            }
            call_bridge(BridgeRequest::Notify { message: msg })
        }
        "workspace" => parse_workspace(rest),
        "canvas" => parse_canvas(rest),
        "layer" => parse_layer(rest),
        "routine" => parse_routine(rest),
        "backup" => parse_backup(rest),
        "portal" => parse_portal(rest),
        "pack" => parse_pack(rest),
        "source" => parse_source(rest),
        "hooks" => parse_hooks(rest),
        _ => bail!("unknown command `{cmd}`; run `mao help` to see available commands"),
    }
}

fn call_bridge(req: BridgeRequest) -> Result<i32> {
    let resp: BridgeResponse = send_bridge_request_blocking(None, req)?;
    if resp.ok {
        if !resp.output.is_empty() {
            println!("{}", resp.output);
        }
        Ok(0)
    } else {
        eprintln!("mao: {}", resp.output);
        Ok(resp.exit_code.max(1))
    }
}

fn parse_send_or_ask(wait: bool, args: &[String]) -> Result<i32> {
    let mut workstream = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--workstream" => {
                workstream = Some(
                    args.get(i + 1)
                        .ok_or_else(|| anyhow::anyhow!("--workstream requires an ID like W1"))?
                        .clone(),
                );
                i += 2;
            }
            "--batch" if wait => {
                let raw = args
                    .get(i + 1)
                    .ok_or_else(|| anyhow::anyhow!("--batch requires a JSON object"))?;
                let targets: BTreeMap<String, String> = serde_json::from_str(raw)?;
                return call_bridge(BridgeRequest::AskBatch {
                    targets,
                    workstream,
                });
            }
            _ => break,
        }
    }
    let remaining = &args[i..];
    if remaining.len() >= 3 && remaining[1] == "--raw" && wait {
        return call_bridge(BridgeRequest::AskRaw {
            recipient: remaining[0].clone(),
            raw_input: remaining[2..].join(" "),
        });
    }
    if remaining.len() < 2 {
        bail!("Usage: mao send [--workstream W3] <agent> <prompt...> (also mao ask)");
    }
    let recipient = remaining[0].clone();
    let prompt = remaining[1..].join(" ");
    call_bridge(BridgeRequest::SendTask {
        recipient,
        prompt,
        workstream,
        wait,
    })
}

fn parse_result(args: &[String]) -> Result<i32> {
    let mut outcome = None;
    let mut failed = false;
    let mut task_id: Option<u64> = None;
    let mut summary_parts = Vec::new();
    let mut literal = false;
    let mut i = 0;
    while i < args.len() {
        if literal {
            summary_parts.push(args[i].clone());
            i += 1;
            continue;
        }
        match args[i].as_str() {
            "--" => {
                literal = true;
                i += 1;
            }
            "--outcome" => {
                outcome = Some(
                    args.get(i + 1)
                        .ok_or_else(|| anyhow::anyhow!("--outcome requires a value"))?
                        .clone(),
                );
                i += 2;
            }
            "--failed" => {
                failed = true;
                i += 1;
            }
            other if task_id.is_none() => {
                task_id = Some(other.parse()?);
                i += 1;
            }
            other => {
                summary_parts.push(other.to_string());
                i += 1;
            }
        }
    }
    let tid = task_id.ok_or_else(|| {
        anyhow::anyhow!("Usage: mao result [--outcome <name> | --failed] <task-id> <summary>")
    })?;
    call_bridge(BridgeRequest::CompleteTask {
        task_id: tid,
        summary: summary_parts.join(" "),
        outcome,
        failed,
    })
}

fn parse_progress(args: &[String]) -> Result<i32> {
    if args.len() < 2 {
        bail!("Usage: mao progress <task-id> <done>/<total> [--title \"...\"] [--now \"...\"]");
    }
    let task_id: u64 = args[0].parse()?;
    let (d_str, t_str) = args[1]
        .split_once('/')
        .ok_or_else(|| anyhow::anyhow!("expected <done>/<total>, e.g. 2/5"))?;
    let done: u32 = d_str.parse()?;
    let total: u32 = t_str.parse()?;
    let mut title = None;
    let mut now = None;
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--title" if i + 1 < args.len() => {
                title = Some(args[i + 1].clone());
                i += 2;
            }
            "--now" if i + 1 < args.len() => {
                now = Some(args[i + 1].clone());
                i += 2;
            }
            _ => i += 1,
        }
    }
    call_bridge(BridgeRequest::TaskProgress {
        task_id,
        done,
        total,
        title,
        now,
    })
}

fn parse_say(args: &[String]) -> Result<i32> {
    let mut progress = false;
    let mut file = None;
    let mut attachments = Vec::new();
    let mut read_path = None;
    let mut ran_cmd = None;
    let mut failed_msg = None;
    let mut asked_peer = None;
    let mut text_parts = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--progress" => {
                progress = true;
                i += 1;
            }
            "--file" if i + 1 < args.len() => {
                file = Some(expand_tilde(&args[i + 1]));
                i += 2;
            }
            "--attach" if i + 1 < args.len() => {
                attachments.push(expand_tilde(&args[i + 1]));
                i += 2;
            }
            "--read" if i + 1 < args.len() => {
                progress = true;
                read_path = Some(args[i + 1].clone());
                i += 2;
            }
            "--ran" if i + 1 < args.len() => {
                progress = true;
                ran_cmd = Some(args[i + 1].clone());
                i += 2;
            }
            "--failed" if i + 1 < args.len() => {
                failed_msg = Some(args[i + 1].clone());
                i += 2;
            }
            "--asked" if i + 1 < args.len() => {
                progress = true;
                asked_peer = Some(args[i + 1].clone());
                i += 2;
            }
            other => {
                text_parts.push(other.to_string());
                i += 1;
            }
        }
    }

    let flags_count =
        usize::from(read_path.is_some()) + usize::from(ran_cmd.is_some()) + usize::from(asked_peer.is_some());
    if flags_count > 1 {
        bail!("Use at most one of --read, --ran or --asked per progress step.");
    }
    if failed_msg.is_some() && ran_cmd.is_none() {
        bail!("--failed goes only with --ran.");
    }

    let progress_kind = if let Some(p) = read_path {
        Some(ChatProgressKind::Read { path: p })
    } else if let Some(c) = ran_cmd {
        Some(ChatProgressKind::Ran {
            command: c,
            failed: failed_msg,
        })
    } else if let Some(peer) = asked_peer {
        Some(ChatProgressKind::Asked { peer })
    } else if progress {
        Some(ChatProgressKind::Plain)
    } else {
        None
    };

    let mut text = if text_parts.is_empty() {
        None
    } else {
        Some(text_parts.join(" "))
    };
    if text.is_none() && file.is_none() && !progress {
        // Read stdin when piped
        let mut buf = String::new();
        std::io::stdin().read_to_string(&mut buf)?;
        text = Some(buf);
    }

    call_bridge(BridgeRequest::ChatSay {
        text,
        file,
        attachments,
        progress,
        progress_kind,
    })
}

fn parse_chat(args: &[String]) -> Result<i32> {
    if args.first().map(String::as_str) != Some("recall") {
        bail!("Usage: mao chat recall [colour|list] [--turns N | --all | --last day|week|month] [--json]");
    }
    let mut color = None;
    let mut list_threads = false;
    let mut turns = None;
    let mut all = false;
    let mut last_span = None;
    let mut from_date = None;
    let mut to_date = None;
    let mut as_json = false;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "list" => {
                list_threads = true;
                i += 1;
            }
            "--turns" if i + 1 < args.len() => {
                turns = Some(args[i + 1].parse()?);
                i += 2;
            }
            "--all" => {
                all = true;
                i += 1;
            }
            "--last" if i + 1 < args.len() => {
                last_span = Some(args[i + 1].clone());
                i += 2;
            }
            "--from" if i + 1 < args.len() => {
                from_date = Some(args[i + 1].clone());
                i += 2;
            }
            "--to" if i + 1 < args.len() => {
                to_date = Some(args[i + 1].clone());
                i += 2;
            }
            "--json" => {
                as_json = true;
                i += 1;
            }
            other if !other.starts_with("--") => {
                color = Some(other.to_string());
                i += 1;
            }
            other => bail!("unknown flag `{other}`"),
        }
    }

    call_bridge(BridgeRequest::ChatRecall {
        color,
        list_threads,
        turns,
        all,
        last_span,
        from_date,
        to_date,
        as_json,
    })
}

fn parse_ask_person(args: &[String]) -> Result<i32> {
    if args.first().map(String::as_str) == Some("--list") {
        let all = args.iter().any(|a| a == "--all");
        return call_bridge(BridgeRequest::AskPersonList { all });
    }
    if args.first().map(String::as_str) == Some("--resolve") {
        let ask_id = args
            .get(1)
            .ok_or_else(|| anyhow::anyhow!("Usage: mao ask-person --resolve P7 [\"reason\"]"))?
            .clone();
        let reason = args.get(2).cloned();
        return call_bridge(BridgeRequest::AskPersonResolve { ask_id, reason });
    }
    if args.first().map(String::as_str) == Some("--withdraw") {
        let ask_id = args
            .get(1)
            .ok_or_else(|| anyhow::anyhow!("Usage: mao ask-person --withdraw P7 \"reason\""))?
            .clone();
        let reason = args
            .get(2)
            .ok_or_else(|| {
                anyhow::anyhow!("--withdraw needs a reason the person reads: mao ask-person --withdraw P7 \"why\"")
            })?
            .clone();
        return call_bridge(BridgeRequest::AskPersonWithdraw { ask_id, reason });
    }

    let mut workstream = None;
    let mut options = Vec::new();
    let mut decision = false;
    let mut blocking = false;
    let mut question = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--workstream" if i + 1 < args.len() => {
                workstream = Some(args[i + 1].clone());
                i += 2;
            }
            "--options" if i + 1 < args.len() => {
                options = args[i + 1]
                    .split('|')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                i += 2;
            }
            "--decision" => {
                decision = true;
                i += 1;
            }
            "--blocking" => {
                blocking = true;
                i += 1;
            }
            other if question.is_none() => {
                question = Some(other.to_string());
                i += 1;
            }
            _ => i += 1,
        }
    }

    let q = question.ok_or_else(|| {
        anyhow::anyhow!(
            "Usage: mao ask-person [--workstream W3] \"question\" [--options \"A|B\"] [--decision] [--blocking]"
        )
    })?;
    call_bridge(BridgeRequest::AskPerson {
        question: q,
        workstream,
        options,
        decision,
        blocking,
    })
}

fn parse_workstream(args: &[String]) -> Result<i32> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    match sub {
        "new" => {
            let title = args[1..].join(" ");
            call_bridge(BridgeRequest::WorkstreamNew { title })
        }
        "list" => {
            let all = args.iter().any(|a| a == "--all");
            call_bridge(BridgeRequest::WorkstreamList { all })
        }
        "show" => {
            let id = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao workstream show W3"))?
                .clone();
            call_bridge(BridgeRequest::WorkstreamShow { id })
        }
        "status" => {
            let id = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao workstream status W3 \"summary\""))?
                .clone();
            let blocked = args.iter().any(|a| a == "--blocked");
            let summary = args[2..]
                .iter()
                .filter(|a| *a != "--blocked")
                .cloned()
                .collect::<Vec<_>>()
                .join(" ");
            call_bridge(BridgeRequest::WorkstreamStatus {
                id,
                summary,
                blocked,
            })
        }
        "rename" => {
            if args.len() < 3 {
                bail!("Usage: mao workstream rename W3 \"Title\"");
            }
            call_bridge(BridgeRequest::WorkstreamRename {
                id: args[1].clone(),
                title: args[2..].join(" "),
            })
        }
        "done" => {
            let id = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao workstream done W3 [\"note\"]"))?
                .clone();
            let note = if args.len() > 2 {
                Some(args[2..].join(" "))
            } else {
                None
            };
            call_bridge(BridgeRequest::WorkstreamDone { id, note })
        }
        "attach" => {
            if args.len() < 3 {
                bail!("name the tasks to link: mao workstream attach W3 <task-id>...");
            }
            let id = args[1].clone();
            let mut tids = Vec::new();
            for s in &args[2..] {
                tids.push(s.parse()?);
            }
            call_bridge(BridgeRequest::WorkstreamAttach { id, task_ids: tids })
        }
        _ => bail!(
            "Usage: mao workstream new \"Title\" | list [--all] | show W3 | status W3 \"summary\" [--blocked] | rename W3 \"Title\" | done W3 [\"note\"] | attach W3 <task-id>..."
        ),
    }
}

fn parse_note(args: &[String]) -> Result<i32> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    match sub {
        "list" => call_bridge(BridgeRequest::NoteListJson),
        "read" => {
            let name = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao note read \"Note Name\" [start [count]]"))?
                .clone();
            let start_line = args.get(2).and_then(|s| s.parse().ok());
            let line_count = args.get(3).and_then(|s| s.parse().ok());
            call_bridge(BridgeRequest::NoteRead {
                name,
                start_line,
                line_count,
            })
        }
        "write" => {
            if args.len() < 3 {
                bail!("Usage: mao note write \"Note Name\" \"content\"");
            }
            let slice = if args.get(2).map(String::as_str) == Some("--content") && args.len() >= 4 {
                &args[3..]
            } else {
                &args[2..]
            };
            call_bridge(BridgeRequest::NoteWrite {
                name: args[1].clone(),
                content: slice.join(" "),
            })
        }
        "edit" => {
            if args.len() < 4 {
                bail!("Usage: mao note edit \"Note Name\" \"old text\" \"new text\"");
            }
            call_bridge(BridgeRequest::NoteEdit {
                name: args[1].clone(),
                old_text: args[2].clone(),
                new_text: args[3].clone(),
            })
        }
        "append" => {
            if args.len() < 3 {
                bail!("Usage: mao note append \"Note Name\" \"content\"");
            }
            let slice = if args.get(2).map(String::as_str) == Some("--content") && args.len() >= 4 {
                &args[3..]
            } else {
                &args[2..]
            };
            call_bridge(BridgeRequest::NoteAppend {
                name: args[1].clone(),
                content: slice.join(" "),
            })
        }
        "create" => {
            let name = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao note create \"Name\" [content...]"))?
                .clone();
            let mut body_words = Vec::new();
            let mut stack = None;
            let mut layer = None;
            let mut canvas = None;
            let mut connect = Vec::new();
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--stack" => {
                        if let Some(next) = args.get(i + 1) {
                            if !next.starts_with("--") {
                                stack = Some(Some(next.clone()));
                                i += 2;
                                continue;
                            }
                        }
                        stack = Some(None);
                        i += 1;
                    }
                    "--layer" if i + 1 < args.len() => {
                        layer = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--canvas" if i + 1 < args.len() => {
                        canvas = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--connect" if i + 1 < args.len() => {
                        connect.push(args[i + 1].clone());
                        i += 2;
                    }
                    "--content" if i + 1 < args.len() => {
                        body_words.push(args[i + 1].clone());
                        i += 2;
                    }
                    w => {
                        body_words.push(w.to_string());
                        i += 1;
                    }
                }
            }
            call_bridge(BridgeRequest::NoteCreate {
                name,
                content: body_words.join(" ").replace("\\n", "\n"),
                stack,
                layer,
                canvas,
                connect,
            })
        }
        "stack" => {
            let note = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao note stack \"Note\" [\"Binder\"]"))?
                .clone();
            let binder = args.get(2).cloned();
            call_bridge(BridgeRequest::NoteStack { note, binder })
        }
        "unstack" => {
            let note = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao note unstack \"Note\""))?
                .clone();
            call_bridge(BridgeRequest::NoteUnstack { note })
        }
        "delete" => {
            let note = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao note delete \"Note\""))?
                .clone();
            call_bridge(BridgeRequest::NoteDelete { note })
        }
        _ => bail!("Usage: mao note list|read|write|edit|append|create|stack|unstack|delete"),
    }
}

fn parse_flow(args: &[String]) -> Result<i32> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    match sub {
        "new" => {
            let name = if args.len() > 1 {
                Some(args[1..].join(" "))
            } else {
                None
            };
            print!("{}", starter_flow_markdown(name.as_deref()));
            Ok(0)
        }
        "check" => {
            // Works completely offline without MAO running!
            let as_json = args.iter().any(|a| a == "--json");
            let target = args
                .iter()
                .skip(1)
                .find(|a| *a != "--json")
                .ok_or_else(|| anyhow::anyhow!("Usage: mao flow check <note.md|-> [--json]"))?;
            let (raw_result, title) = if target == "-" {
                let mut buf = String::new();
                let res = std::io::stdin().read_to_string(&mut buf).map(|_| buf);
                (res, "stdin".to_string())
            } else {
                let p = expand_tilde(target);
                let t = p
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "flow".to_string());
                (std::fs::read_to_string(p), t)
            };
            let report = match raw_result {
                Ok(md) => parse_and_check_flow_markdown(&md, &title),
                Err(e) => openmao_orchestration::flow::FlowCheckReport::fatal(e.to_string()),
            };
            if as_json {
                println!("{}", report.format_json());
            } else {
                println!("{}", report.format_outline());
            }
            Ok(report.exit_code)
        }
        "status" => call_bridge(BridgeRequest::FlowStatus),
        "start" => {
            let mut name_words = Vec::new();
            let mut input = None;
            let mut i = 1;
            while i < args.len() {
                if args[i] == "--input" && i + 1 < args.len() {
                    input = Some(args[i + 1..].join(" "));
                    break;
                } else {
                    name_words.push(args[i].clone());
                    i += 1;
                }
            }
            let name = name_words.join(" ");
            if name.is_empty() {
                bail!("Usage: mao flow start <flow...> [--input <text...>]");
            }
            call_bridge(BridgeRequest::FlowStart { name, input })
        }
        "stop" => {
            let name = args[1..].join(" ");
            if name.is_empty() {
                bail!("Usage: mao flow stop <flow...>");
            }
            call_bridge(BridgeRequest::FlowStop { name })
        }
        "runs" => {
            let name = args[1..].join(" ");
            if name.is_empty() {
                bail!("Usage: mao flow runs <flow...>");
            }
            call_bridge(BridgeRequest::FlowRuns { name })
        }
        "show" => {
            let mut name_words = Vec::new();
            let mut run_back = None;
            let mut i = 1;
            while i < args.len() {
                if args[i] == "--run" && i + 1 < args.len() {
                    run_back = Some(args[i + 1].parse()?);
                    i += 2;
                } else {
                    name_words.push(args[i].clone());
                    i += 1;
                }
            }
            call_bridge(BridgeRequest::FlowShow {
                name: name_words.join(" "),
                run_back,
            })
        }
        _ => bail!("Usage: mao flow check|new|status|start|stop|runs|show"),
    }
}

fn parse_recruit(args: &[String]) -> Result<i32> {
    let mut name = None;
    let mut preset = None;
    let mut role = None;
    let mut replace = None;
    let mut layer = None;
    let mut canvas = None;
    let mut dir = None;
    let mut model = None;
    let mut effort = None;
    let mut connect = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--preset" if i + 1 < args.len() => {
                preset = Some(args[i + 1].clone());
                i += 2;
            }
            "--role" if i + 1 < args.len() => {
                role = Some(args[i + 1].clone());
                i += 2;
            }
            "--replace" if i + 1 < args.len() => {
                replace = Some(args[i + 1].clone());
                i += 2;
            }
            "--layer" if i + 1 < args.len() => {
                layer = Some(args[i + 1].clone());
                i += 2;
            }
            "--canvas" if i + 1 < args.len() => {
                canvas = Some(args[i + 1].clone());
                i += 2;
            }
            "--dir" if i + 1 < args.len() => {
                dir = Some(args[i + 1].clone());
                i += 2;
            }
            "--model" if i + 1 < args.len() => {
                model = Some(args[i + 1].clone());
                i += 2;
            }
            "--effort" if i + 1 < args.len() => {
                effort = Some(args[i + 1].clone());
                i += 2;
            }
            "--connect" if i + 1 < args.len() => {
                connect.push(args[i + 1].clone());
                i += 2;
            }
            "--command" => bail!("`--command` is not supported on recruit"),
            other if !other.starts_with("--") && name.is_none() => {
                name = Some(other.to_string());
                i += 1;
            }
            other => bail!("unknown recruit argument `{other}`"),
        }
    }
    call_bridge(BridgeRequest::Recruit {
        name,
        preset,
        role,
        replace,
        layer,
        canvas,
        dir,
        model,
        effort,
        connect,
    })
}

fn parse_sleep_wake(sleep: bool, args: &[String]) -> Result<i32> {
    let mut agent = None;
    let mut canvas = None;
    let mut now = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--now" => {
                now = true;
                i += 1;
            }
            "--canvas" => {
                if let Some(nx) = args.get(i + 1) {
                    if !nx.starts_with("--") {
                        canvas = Some(Some(nx.clone()));
                        i += 2;
                        continue;
                    }
                }
                canvas = Some(None);
                i += 1;
            }
            other if agent.is_none() => {
                agent = Some(other.to_string());
                i += 1;
            }
            _ => i += 1,
        }
    }
    if sleep {
        call_bridge(BridgeRequest::Sleep { agent, canvas, now })
    } else {
        call_bridge(BridgeRequest::Wake { agent, canvas })
    }
}

fn parse_connect(args: &[String]) -> Result<i32> {
    if args.len() < 2 {
        bail!("Usage: mao connect \"From\" \"To\" [--layer \"Name\" | --canvas \"Name\"]");
    }
    let from = args[0].clone();
    let to = args[1].clone();
    let mut layer = None;
    let mut canvas = None;
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--layer" if i + 1 < args.len() => {
                layer = Some(args[i + 1].clone());
                i += 2;
            }
            "--canvas" if i + 1 < args.len() => {
                canvas = Some(args[i + 1].clone());
                i += 2;
            }
            _ => i += 1,
        }
    }
    if layer.is_some() && canvas.is_some() {
        bail!("--layer and --canvas cannot be given together");
    }
    call_bridge(BridgeRequest::Connect {
        from,
        to,
        layer,
        canvas,
    })
}

fn parse_role(args: &[String]) -> Result<i32> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    match sub {
        "list" => call_bridge(BridgeRequest::RoleList),
        "show" => {
            let name = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao role show \"Name\""))?
                .clone();
            call_bridge(BridgeRequest::RoleShow { name })
        }
        "create" => {
            if args.len() < 3 {
                bail!("Usage: mao role create \"Name\" \"Prompt\" [--scope current|global]");
            }
            let global = args
                .windows(2)
                .any(|w| w[0] == "--scope" && w[1] == "global");
            call_bridge(BridgeRequest::RoleCreate {
                name: args[1].clone(),
                prompt: args[2].clone(),
                global,
            })
        }
        "edit" => {
            if args.len() < 2 {
                bail!("Usage: mao role edit \"Name\" \"old\" \"new\"");
            }
            let global = args
                .windows(2)
                .any(|w| w[0] == "--scope" && w[1] == "global");
            call_bridge(BridgeRequest::RoleEdit {
                name: args[1].clone(),
                old_text: args.get(2).cloned(),
                new_text: args.get(3).cloned(),
                global,
            })
        }
        "write" => {
            if args.len() < 3 {
                bail!("Usage: mao role write \"Name\" \"Prompt\"");
            }
            call_bridge(BridgeRequest::RoleWrite {
                name: args[1].clone(),
                prompt: args[2..].join(" "),
            })
        }
        "assign" => {
            if args.len() < 3 {
                bail!("Usage: mao role assign \"Agent\" \"Role\"|--none");
            }
            let role = if args[2] == "--none" {
                None
            } else {
                Some(args[2].clone())
            };
            call_bridge(BridgeRequest::RoleAssign {
                agent: args[1].clone(),
                role,
            })
        }
        _ => bail!("Usage: mao role list|show|create|edit|write|assign"),
    }
}

fn parse_workspace(args: &[String]) -> Result<i32> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    match sub {
        "list" => call_bridge(BridgeRequest::WorkspaceList),
        "create" => {
            if args.iter().any(|a| a == "--dir") {
                bail!("a workspace is an empty container with no directory; to add a project, use `mao canvas create \"Name\" --dir PATH`");
            }
            let name = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao workspace create \"Name\""))?
                .clone();
            call_bridge(BridgeRequest::WorkspaceCreate { name })
        }
        "rename" => {
            if args.len() < 3 {
                bail!("Usage: mao workspace rename \"Old\" \"New\"");
            }
            call_bridge(BridgeRequest::WorkspaceRename {
                old_name: args[1].clone(),
                new_name: args[2].clone(),
            })
        }
        _ => bail!("Usage: mao workspace list | create \"Name\" | rename \"Old\" \"New\""),
    }
}

fn parse_canvas(args: &[String]) -> Result<i32> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    match sub {
        "create" => {
            let name = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao canvas create \"Name\" --dir PATH"))?
                .clone();
            let mut dir = None;
            let mut workspace = None;
            let mut folder = None;
            let mut root = false;
            let mut from = None;
            let mut icon = None;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--dir" if i + 1 < args.len() => {
                        dir = Some(PathBuf::from(&args[i + 1]));
                        i += 2;
                    }
                    "--workspace" if i + 1 < args.len() => {
                        workspace = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--folder" if i + 1 < args.len() => {
                        folder = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--root" => {
                        root = true;
                        i += 1;
                    }
                    "--from" if i + 1 < args.len() => {
                        from = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--icon" if i + 1 < args.len() => {
                        icon = Some(args[i + 1].clone());
                        i += 2;
                    }
                    _ => i += 1,
                }
            }
            let dir = dir.ok_or_else(|| anyhow::anyhow!("`mao canvas create` requires `--dir PATH`"))?;
            call_bridge(BridgeRequest::CanvasCreate {
                name,
                dir,
                workspace,
                folder,
                root,
                from,
                icon,
            })
        }
        "move" => {
            let name = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao canvas move \"Name\" (--folder F | --root)"))?
                .clone();
            let mut folder = None;
            let mut root = false;
            let mut workspace = None;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--folder" if i + 1 < args.len() => {
                        folder = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--root" => {
                        root = true;
                        i += 1;
                    }
                    "--workspace" if i + 1 < args.len() => {
                        workspace = Some(args[i + 1].clone());
                        i += 2;
                    }
                    _ => i += 1,
                }
            }
            call_bridge(BridgeRequest::CanvasMove {
                name,
                folder,
                root,
                workspace,
            })
        }
        "rename" => {
            if args.len() < 3 {
                bail!("Usage: mao canvas rename \"Old\" \"New\"");
            }
            call_bridge(BridgeRequest::CanvasRename {
                old_name: args[1].clone(),
                new_name: args[2].clone(),
            })
        }
        _ => bail!("Usage: mao canvas create|move|rename"),
    }
}

fn parse_layer(args: &[String]) -> Result<i32> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    match sub {
        "list" => call_bridge(BridgeRequest::LayerList),
        "status" => {
            let mut text = None;
            let mut state = None;
            let mut progress = None;
            let mut layer = None;
            let mut clear = false;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--state" if i + 1 < args.len() => {
                        state = Some(LayerWorkState::from_name(&args[i + 1]).ok_or_else(|| {
                            anyhow::anyhow!("expected --state working|blocked|review|done")
                        })?);
                        i += 2;
                    }
                    "--progress" if i + 1 < args.len() => {
                        let (a, b) = args[i + 1]
                            .split_once('/')
                            .ok_or_else(|| anyhow::anyhow!("expected --progress a/b"))?;
                        progress = Some((a.parse()?, b.parse()?));
                        i += 2;
                    }
                    "--layer" if i + 1 < args.len() => {
                        layer = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--clear" => {
                        clear = true;
                        i += 1;
                    }
                    other if !other.starts_with("--") && text.is_none() => {
                        text = Some(other.to_string());
                        i += 1;
                    }
                    _ => i += 1,
                }
            }
            call_bridge(BridgeRequest::LayerStatus {
                text,
                state,
                progress,
                layer,
                clear,
            })
        }
        "create" => {
            let name = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao layer create \"Name\""))?
                .clone();
            let mut branch = None;
            let mut existing_branch = false;
            let mut copy_main = false;
            let mut repos = Vec::new();
            let mut only_main = false;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--branch" if i + 1 < args.len() => {
                        branch = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--existing-branch" => {
                        existing_branch = true;
                        i += 1;
                    }
                    "--copy-main" => {
                        copy_main = true;
                        i += 1;
                    }
                    "--repo" if i + 1 < args.len() => {
                        repos.push(args[i + 1].clone());
                        i += 2;
                    }
                    "--only-main" => {
                        only_main = true;
                        i += 1;
                    }
                    _ => i += 1,
                }
            }
            call_bridge(BridgeRequest::LayerCreate {
                name,
                branch,
                existing_branch,
                copy_main,
                repos,
                only_main,
            })
        }
        "archive" => {
            let name = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao layer archive \"Name\""))?
                .clone();
            let save_changes = args.iter().any(|a| a == "--save-changes");
            let force = args.iter().any(|a| a == "--force" || a == "--dismiss-agents");
            call_bridge(BridgeRequest::LayerArchive {
                name,
                save_changes,
                force,
            })
        }
        "restore" => {
            let name = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao layer restore \"Name\""))?
                .clone();
            call_bridge(BridgeRequest::LayerRestore { name })
        }
        "merge" => {
            let name = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao layer merge \"Name\""))?
                .clone();
            let mut into_branch = None;
            let mut keep_layer = false;
            let mut dry_run = false;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--into" if i + 1 < args.len() => {
                        into_branch = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--keep-layer" => {
                        keep_layer = true;
                        i += 1;
                    }
                    "--dry-run" => {
                        dry_run = true;
                        i += 1;
                    }
                    _ => i += 1,
                }
            }
            call_bridge(BridgeRequest::LayerMerge {
                name,
                into_branch,
                keep_layer,
                dry_run,
            })
        }
        "repos" => call_bridge(BridgeRequest::LayerRepos),
        "repo" => match args.get(1).map(String::as_str) {
            Some("add") => {
                let p = args
                    .get(2)
                    .ok_or_else(|| anyhow::anyhow!("Usage: mao layer repo add PATH [--name N]"))?;
                let name = args
                    .windows(2)
                    .find(|w| w[0] == "--name")
                    .map(|w| w[1].clone());
                call_bridge(BridgeRequest::LayerRepoAdd {
                    path: PathBuf::from(p),
                    name,
                })
            }
            Some("remove") => {
                let name = args
                    .get(2)
                    .ok_or_else(|| anyhow::anyhow!("Usage: mao layer repo remove NAME"))?
                    .clone();
                call_bridge(BridgeRequest::LayerRepoRemove { name })
            }
            _ => bail!("Usage: mao layer repo add PATH [--name N] | remove NAME"),
        },
        _ => bail!("Usage: mao layer list|status|create|archive|restore|merge|repos|repo"),
    }
}

fn parse_routine(args: &[String]) -> Result<i32> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    let id_prefix = args
        .windows(2)
        .find(|w| w[0] == "--id")
        .map(|w| w[1].clone());
    match sub {
        "list" => call_bridge(BridgeRequest::RoutineList),
        "show" => {
            let name = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao routine show \"Name\""))?
                .clone();
            call_bridge(BridgeRequest::RoutineShow { name, id_prefix })
        }
        "enable" | "disable" => {
            let name = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao routine {sub} \"Name\""))?
                .clone();
            call_bridge(BridgeRequest::RoutineSetEnabled {
                name,
                id_prefix,
                enabled: sub == "enable",
            })
        }
        "run" => {
            let name = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao routine run \"Name\""))?
                .clone();
            call_bridge(BridgeRequest::RoutineRun { name, id_prefix })
        }
        "delete" => {
            let name = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao routine delete \"Name\""))?
                .clone();
            call_bridge(BridgeRequest::RoutineDelete { name, id_prefix })
        }
        "create" => {
            let name = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao routine create \"Name\" ..."))?
                .clone();
            let mut command = String::new();
            let mut schedule: Option<RoutineSchedule> = None;
            let mut target = RoutineTarget::SelfTerminal(String::new());
            let mut pre_run = None;
            let mut max_count = None;
            let mut until_date = None;
            let mut skip_if_busy = true;
            let mut notify = true;
            let mut enabled = true;
            let mut gh_repo = None;
            let mut gh_event = None;
            let mut cooldown_secs = 300u64;
            let mut max_per_hour = 3u32;

            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--command" | "--prompt" if i + 1 < args.len() => {
                        command = args[i + 1].clone();
                        i += 2;
                    }
                    "--every" if i + 1 < args.len() => {
                        let secs = parse_interval_seconds(&args[i + 1])?;
                        schedule = Some(RoutineSchedule::Every {
                            seconds: secs,
                            spec: args[i + 1].clone(),
                        });
                        i += 2;
                    }
                    "--daily" if i + 1 < args.len() => {
                        schedule = Some(RoutineSchedule::Daily {
                            hhmm: args[i + 1].clone(),
                        });
                        i += 2;
                    }
                    "--weekly" if i + 1 < args.len() => {
                        let (d_part, t_part) = args[i + 1]
                            .split_once('@')
                            .ok_or_else(|| anyhow::anyhow!("expected --weekly mon,wed,fri@09:00"))?;
                        schedule = Some(RoutineSchedule::Weekly {
                            days: d_part.split(',').map(|s| s.to_string()).collect(),
                            hhmm: t_part.to_string(),
                        });
                        i += 2;
                    }
                    "--once" if i + 1 < args.len() => {
                        schedule = Some(RoutineSchedule::Once {
                            datetime: args[i + 1].clone(),
                        });
                        i += 2;
                    }
                    "--github" if i + 1 < args.len() => {
                        gh_repo = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--on" if i + 1 < args.len() => {
                        gh_event = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--cooldown" if i + 1 < args.len() => {
                        cooldown_secs = parse_interval_seconds(&args[i + 1])?;
                        i += 2;
                    }
                    "--max-per-hour" if i + 1 < args.len() => {
                        max_per_hour = args[i + 1].parse()?;
                        i += 2;
                    }
                    "--terminal" | "--to" if i + 1 < args.len() => {
                        target = RoutineTarget::Terminal(args[i + 1].clone());
                        i += 2;
                    }
                    "--reminder" => {
                        target = RoutineTarget::Reminder;
                        i += 1;
                    }
                    "--flow" if i + 1 < args.len() => {
                        target = RoutineTarget::Flow(args[i + 1].clone());
                        i += 2;
                    }
                    "--agent" if i + 1 < args.len() => {
                        target = RoutineTarget::SpawnAgent(args[i + 1].clone());
                        i += 2;
                    }
                    "--sleep-agents" => {
                        target = RoutineTarget::SleepAgents;
                        i += 1;
                    }
                    "--wake-agents" => {
                        target = RoutineTarget::WakeAgents;
                        i += 1;
                    }
                    "--pre-run" if i + 1 < args.len() => {
                        pre_run = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--count" if i + 1 < args.len() => {
                        max_count = Some(args[i + 1].parse()?);
                        i += 2;
                    }
                    "--until" if i + 1 < args.len() => {
                        until_date = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--no-skip-if-busy" => {
                        skip_if_busy = false;
                        i += 1;
                    }
                    "--no-notify" => {
                        notify = false;
                        i += 1;
                    }
                    "--disabled" => {
                        enabled = false;
                        i += 1;
                    }
                    _ => i += 1,
                }
            }
            if let (Some(repo), Some(event)) = (gh_repo, gh_event) {
                schedule = Some(RoutineSchedule::GitHub {
                    repo,
                    event,
                    cooldown_secs,
                    max_per_hour,
                });
            }
            let sch = schedule
                .ok_or_else(|| anyhow::anyhow!("routine create requires one schedule (--every, --daily, --weekly, --once, or --github)"))?;
            if command.is_empty()
                && !matches!(
                    target,
                    RoutineTarget::SleepAgents | RoutineTarget::WakeAgents
                )
            {
                bail!("routine create requires `--command \"...\"`");
            }
            call_bridge(BridgeRequest::RoutineCreate {
                name,
                command,
                schedule: sch,
                target,
                pre_run,
                max_count,
                until_date,
                skip_if_busy,
                notify,
                enabled,
            })
        }
        "edit" => {
            let name = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao routine edit \"Name\" ..."))?
                .clone();
            let mut new_name = None;
            let mut command = None;
            let mut schedule = None;
            let mut target = None;
            let mut pre_run = None;
            let mut max_count = None;
            let mut until_date = None;
            let mut skip_if_busy = None;
            let mut notify = None;
            let mut enabled = None;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--name" if i + 1 < args.len() => {
                        new_name = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--command" if i + 1 < args.len() => {
                        command = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--every" if i + 1 < args.len() => {
                        let secs = parse_interval_seconds(&args[i + 1])?;
                        schedule = Some(RoutineSchedule::Every {
                            seconds: secs,
                            spec: args[i + 1].clone(),
                        });
                        i += 2;
                    }
                    "--daily" if i + 1 < args.len() => {
                        schedule = Some(RoutineSchedule::Daily {
                            hhmm: args[i + 1].clone(),
                        });
                        i += 2;
                    }
                    "--self" => {
                        target = Some(RoutineTarget::SelfTerminal(String::new()));
                        i += 1;
                    }
                    "--terminal" if i + 1 < args.len() => {
                        target = Some(RoutineTarget::Terminal(args[i + 1].clone()));
                        i += 2;
                    }
                    "--reminder" => {
                        target = Some(RoutineTarget::Reminder);
                        i += 1;
                    }
                    "--no-pre-run" => {
                        pre_run = Some(None);
                        i += 1;
                    }
                    "--pre-run" if i + 1 < args.len() => {
                        pre_run = Some(Some(args[i + 1].clone()));
                        i += 2;
                    }
                    "--forever" => {
                        max_count = Some(None);
                        until_date = Some(None);
                        i += 1;
                    }
                    "--skip-if-busy" => {
                        skip_if_busy = Some(true);
                        i += 1;
                    }
                    "--no-skip-if-busy" => {
                        skip_if_busy = Some(false);
                        i += 1;
                    }
                    "--notify" => {
                        notify = Some(true);
                        i += 1;
                    }
                    "--no-notify" => {
                        notify = Some(false);
                        i += 1;
                    }
                    "--enabled" => {
                        enabled = Some(true);
                        i += 1;
                    }
                    "--disabled" => {
                        enabled = Some(false);
                        i += 1;
                    }
                    "--id" => i += 2,
                    _ => i += 1,
                }
            }
            call_bridge(BridgeRequest::RoutineEdit {
                name,
                id_prefix,
                new_name,
                command,
                schedule,
                target,
                pre_run,
                max_count,
                until_date,
                skip_if_busy,
                notify,
                enabled,
            })
        }
        _ => bail!("Usage: mao routine list|show|create|edit|enable|disable|run|delete"),
    }
}

fn parse_backup(args: &[String]) -> Result<i32> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    match sub {
        "list" => call_bridge(BridgeRequest::BackupList),
        "create" => {
            let mut workspace = None;
            let mut out = None;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--workspace" if i + 1 < args.len() => {
                        workspace = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--out" if i + 1 < args.len() => {
                        out = Some(PathBuf::from(&args[i + 1]));
                        i += 2;
                    }
                    _ => i += 1,
                }
            }
            call_bridge(BridgeRequest::BackupCreate { workspace, out })
        }
        _ => bail!("Usage: mao backup create [--workspace \"Name\"] [--out PATH.mao-backup] | list"),
    }
}

fn parse_portal(args: &[String]) -> Result<i32> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    match sub {
        "devices" => call_bridge(BridgeRequest::PortalDevices),
        "apps" => {
            let available = args.iter().any(|a| a == "--available");
            call_bridge(BridgeRequest::PortalApps { available })
        }
        "list" => call_bridge(BridgeRequest::PortalListAll),
        "create" => parse_portal_create(&args[1..]),
        "" => bail!("Usage: mao portal <verb> <portal> [args...]"),
        verb => {
            let portal = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("portal name is required for `mao portal {verb}`"))?
                .clone();
            call_bridge(BridgeRequest::PortalOp {
                verb: verb.to_string(),
                portal,
                args: args[2..].to_vec(),
            })
        }
    }
}

fn parse_portal_create(args: &[String]) -> Result<i32> {
    let mut is_sim = false;
    let mut is_app = false;
    let mut name = None;
    let mut size = None;
    let mut layer = None;
    let mut canvas = None;
    let mut connect = Vec::new();
    let mut positional = Vec::new();
    let mut after_double_dash = false;

    let mut i = 0;
    while i < args.len() {
        if after_double_dash {
            positional.push(args[i].clone());
            i += 1;
            continue;
        }
        match args[i].as_str() {
            "--" => {
                after_double_dash = true;
                i += 1;
            }
            "--simulator" => {
                is_sim = true;
                i += 1;
            }
            "--app" => {
                is_app = true;
                i += 1;
            }
            "--name" if i + 1 < args.len() => {
                if is_app && !positional.is_empty() {
                    bail!("`--name` must come before the program of `--app` (or pass `--` before the program)");
                }
                name = Some(args[i + 1].clone());
                i += 2;
            }
            "--size" if i + 1 < args.len() => {
                if is_app && !positional.is_empty() {
                    bail!("`--size` must come before the program of `--app`");
                }
                let (w, h) = args[i + 1]
                    .split_once('x')
                    .ok_or_else(|| anyhow::anyhow!("expected --size WxH"))?;
                size = Some((w.parse()?, h.parse()?));
                i += 2;
            }
            "--layer" if i + 1 < args.len() => {
                layer = Some(args[i + 1].clone());
                i += 2;
            }
            "--canvas" if i + 1 < args.len() => {
                canvas = Some(args[i + 1].clone());
                i += 2;
            }
            "--connect" if i + 1 < args.len() => {
                connect.push(args[i + 1].clone());
                i += 2;
            }
            other => {
                positional.push(other.to_string());
                i += 1;
            }
        }
    }

    if is_sim {
        let dev_id = positional
            .first()
            .ok_or_else(|| anyhow::anyhow!("Usage: mao portal create --simulator <id> [\"Name\"]"))?
            .clone();
        let nm = name.or_else(|| positional.get(1).cloned());
        return call_bridge(BridgeRequest::PortalCreateSimulator {
            device_id: dev_id,
            name: nm,
            layer,
            canvas,
            connect,
        });
    }
    if is_app {
        let prog = positional
            .first()
            .ok_or_else(|| anyhow::anyhow!("Usage: mao portal create --app [--name N] [--size WxH] <program> [args...]"))?
            .clone();
        let prog_args = positional[1..].to_vec();
        return call_bridge(BridgeRequest::PortalCreateApp {
            program: prog,
            args: prog_args,
            name,
            size,
            layer,
            canvas,
            connect,
        });
    }

    let url = positional
        .first()
        .ok_or_else(|| anyhow::anyhow!("Usage: mao portal create <url> [\"Name\"] [--size WxH]"))?
        .clone();
    let nm = name.or_else(|| positional.get(1).cloned());
    call_bridge(BridgeRequest::PortalCreateBrowser {
        url,
        name: nm,
        size,
        layer,
        canvas,
        connect,
    })
}

fn parse_pack(args: &[String]) -> Result<i32> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    match sub {
        "init" => {
            let dir = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao pack init <dir> [--from <slug>]"))?;
            let from_slug = args
                .windows(2)
                .find(|w| w[0] == "--from")
                .map(|w| w[1].as_str());
            println!("{}", init_pack_dir(&expand_tilde(dir), from_slug)?);
            Ok(0)
        }
        "check" => {
            let dir = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao pack check <dir>"))?;
            let summary = check_pack_dir(&expand_tilde(dir))?;
            println!("{}", summary.format_review());
            Ok(if summary.errors.is_empty() { 0 } else { 1 })
        }
        "add" => {
            let target = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao pack add <dir|id> [--yes]"))?;
            let yes = args.iter().any(|a| a == "--yes");
            let approve_cmds = args.iter().any(|a| a == "--approve-commands");
            if approve_cmds && std::env::var("MAO_PEER_ID").is_ok() {
                eprintln!("mao: `--approve-commands` is refused in an agent terminal; nothing was installed or approved.");
                return Ok(1);
            }
            let dir = expand_tilde(target);
            if !yes {
                let summary = check_pack_dir(&dir)?;
                println!("{}", summary.format_review());
                println!(
                    "\nReview complete (nothing installed). Run `mao pack add {target} --yes` to install."
                );
                return Ok(2); // Exact MAO spec exit code 2 for review-only!
            }
            let (installed, summary) = install_pack_from_dir(&dir, "local", approve_cmds)?;
            if let Ok(raw) = std::fs::read_to_string(state_file_path()) {
                if let Ok(mut nav) = serde_json::from_str::<NavigatorState>(&raw) {
                    nav.installed_packs.retain(|p| p.id != installed.id);
                    nav.installed_packs.push(installed);
                    let _ = std::fs::write(state_file_path(), serde_json::to_string_pretty(&nav)?);
                }
            }
            println!(
                "Installed pack `{}` v{}.",
                summary.manifest.id, summary.manifest.version
            );
            Ok(0)
        }
        "list" => {
            let nav: Option<NavigatorState> = std::fs::read_to_string(state_file_path())
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok());
            let packs = nav.map(|n| n.installed_packs).unwrap_or_default();
            if packs.is_empty() {
                println!("(no packs installed)");
            } else {
                for p in packs {
                    println!(
                        "{} v{} (source={}, commands_approved={})",
                        p.id, p.version, p.source_id, p.commands_approved
                    );
                }
            }
            Ok(0)
        }
        "remove" => {
            let id = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao pack remove <id>"))?;
            if let Ok(raw) = std::fs::read_to_string(state_file_path()) {
                if let Ok(mut nav) = serde_json::from_str::<NavigatorState>(&raw) {
                    if let Some(pos) = nav.installed_packs.iter().position(|p| p.id == *id) {
                        let removed = nav.installed_packs.remove(pos);
                        let _ = std::fs::remove_dir_all(&removed.local_path);
                        let _ =
                            std::fs::write(state_file_path(), serde_json::to_string_pretty(&nav)?);
                        println!("Removed pack `{id}`.");
                        return Ok(0);
                    }
                }
            }
            bail!("pack `{id}` is not installed")
        }
        "search" => {
            let q = args.get(1).map(|s| s.to_ascii_lowercase()).unwrap_or_default();
            let items = [
                ("official/rust-team", "Builder + Reviewer + Git worktree layer starter"),
                ("official/web-qa-portal", "Frontend builder wired to live browser portal"),
                ("official/bugfix-flow", "Deterministic reproduce -> fix -> verify flow"),
            ];
            for (id, desc) in items {
                if q.is_empty() || id.contains(&q) || desc.to_ascii_lowercase().contains(&q) {
                    println!("{id:<26} {desc}");
                }
            }
            Ok(0)
        }
        "publish" => {
            if !args.iter().any(|a| a == "--dry-run") && std::env::var("MAO_PEER_ID").is_ok() {
                bail!("`mao pack publish` without `--dry-run` is refused in an agent terminal");
            }
            let dir = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao pack publish <dir> --dry-run"))?;
            let summary = check_pack_dir(&expand_tilde(dir))?;
            println!("{}", summary.format_review());
            println!(
                "\n[dry-run] Registry TOML entry:\n[[pack]]\nid = \"{}\"\nversion = \"{}\"\nsha256 = \"{}\"",
                summary.manifest.id, summary.manifest.version, summary.sha256
            );
            Ok(0)
        }
        _ => bail!("Usage: mao pack init|check|add|search|list|remove|publish"),
    }
}

fn parse_source(args: &[String]) -> Result<i32> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    let mut nav: NavigatorState = std::fs::read_to_string(state_file_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .ok_or_else(|| anyhow::anyhow!("OpenMAO state not initialized yet; launch `mao` once first"))?;

    match sub {
        "list" => {
            for s in &nav.pack_sources {
                println!(
                    "{} ({}) — {} [{}]",
                    s.id,
                    s.name,
                    s.url,
                    if s.enabled { "enabled" } else { "disabled" }
                );
            }
            Ok(0)
        }
        "add" => {
            let url = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("Usage: mao source add <url|folder> [--name <name>]"))?
                .clone();
            let name = args
                .windows(2)
                .find(|w| w[0] == "--name")
                .map(|w| w[1].clone())
                .unwrap_or_else(|| url.clone());
            let id = name
                .to_ascii_lowercase()
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
                .collect::<String>();
            nav.pack_sources.push(PackSource {
                id: if id.is_empty() { "custom".to_string() } else { id.clone() },
                name,
                url,
                enabled: true,
                official: false,
                last_refreshed: Some(chrono::Utc::now().timestamp()),
            });
            std::fs::write(state_file_path(), serde_json::to_string_pretty(&nav)?)?;
            println!("Added pack source.");
            Ok(0)
        }
        "enable" | "disable" => {
            let id = args.get(1).ok_or_else(|| anyhow::anyhow!("source id required"))?;
            let Some(src) = nav.pack_sources.iter_mut().find(|s| s.id == *id) else {
                bail!("source `{id}` not found");
            };
            src.enabled = sub == "enable";
            std::fs::write(state_file_path(), serde_json::to_string_pretty(&nav)?)?;
            println!("ok");
            Ok(0)
        }
        "remove" => {
            let id = args.get(1).ok_or_else(|| anyhow::anyhow!("source id required"))?;
            if nav.pack_sources.iter().any(|s| s.id == *id && s.official) {
                bail!("the official source can only be disabled (`mao source disable official`), not removed");
            }
            nav.pack_sources.retain(|s| s.id != *id);
            std::fs::write(state_file_path(), serde_json::to_string_pretty(&nav)?)?;
            println!("Removed source `{id}`.");
            Ok(0)
        }
        "refresh" => {
            let now = chrono::Utc::now().timestamp();
            for s in &mut nav.pack_sources {
                s.last_refreshed = Some(now);
            }
            std::fs::write(state_file_path(), serde_json::to_string_pretty(&nav)?)?;
            println!("Refreshed pack sources.");
            Ok(0)
        }
        "set-url" => {
            if args.len() < 3 {
                bail!("Usage: mao source set-url <id> <url|folder>");
            }
            let Some(src) = nav.pack_sources.iter_mut().find(|s| s.id == args[1]) else {
                bail!("source `{}` not found", args[1]);
            };
            src.url = args[2].clone();
            std::fs::write(state_file_path(), serde_json::to_string_pretty(&nav)?)?;
            println!("Updated source URL.");
            Ok(0)
        }
        _ => bail!("Usage: mao source list|add|remove|refresh|enable|disable|set-url"),
    }
}

fn parse_hooks(args: &[String]) -> Result<i32> {
    if args.first().map(String::as_str) != Some("remove") {
        bail!("Usage: mao hooks remove kimi|codex");
    }
    let home = dirs::home_dir().unwrap_or_default();
    match args.get(1).map(String::as_str) {
        Some("kimi") => {
            let p = home.join(".kimi-code/config.toml");
            if let Ok(body) = std::fs::read_to_string(&p) {
                let mut cleaned = Vec::new();
                let mut skip = false;
                for line in body.lines() {
                    if line.contains("# >>> MAO managed block") {
                        skip = true;
                        continue;
                    }
                    if line.contains("# <<< end of MAO managed block") {
                        skip = false;
                        continue;
                    }
                    if !skip {
                        cleaned.push(line);
                    }
                }
                std::fs::write(&p, cleaned.join("\n"))?;
            }
            println!("Removed MAO managed block from ~/.kimi-code/config.toml.");
            Ok(0)
        }
        Some("codex") => {
            let p = home.join(".codex/rules/mao.rules");
            if p.exists() {
                std::fs::remove_file(&p)?;
            }
            println!("Removed Codex mao.rules.");
            Ok(0)
        }
        _ => bail!("Usage: mao hooks remove kimi|codex"),
    }
}
