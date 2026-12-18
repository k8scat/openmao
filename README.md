# OpenMAO

<p align="center">
  <strong>Open-source Spatial Multi-Agent Development Workspace &amp; Orchestration CLI</strong><br/>
  Built natively in pure Rust with Apple Metal (<code>eframe</code> / <code>egui</code> + <code>wgpu</code>) · Local-first · Zero telemetry
</p>

<p align="center">
  <a href="./README.md">English</a> · <a href="./README_CN.md">简体中文</a>
</p>

<p align="center">
  <img alt="Rust" src="https://img.shields.io/badge/Rust-2021_Edition-DEA584?logo=rust&logoColor=white" />
  <img alt="Renderer" src="https://img.shields.io/badge/Renderer-Apple_Metal_(wgpu)-0A84FF?logo=apple&logoColor=white" />
  <img alt="Telemetry" src="https://img.shields.io/badge/Telemetry-Zero-2EA043" />
  <img alt="License" src="https://img.shields.io/badge/License-MIT-blue.svg" />
</p>

<p align="center">
  <img src="./docs/assets/openmao-demo.gif" alt="OpenMAO Spatial Multi-Agent Workspace Demo" width="100%" />
  <br/>
  <sub>Live Apple Metal capture: Multi-agent PTY &amp; 7-colour Chat · Flow Pipeline Gate · Chrome CDP <code>@e</code> Portal · Command Palette · Semantic Overview · Satin Light Room (<a href="./docs/assets/openmao-demo.mp4">HD 1080p MP4</a>)</sub>
</p>

---

**OpenMAO** puts your AI coding agents (`Claude Code`, `Codex`, `OpenCode`, `Grok`, `Antigravity`, `Kimi Code`, `Gemini`, `Aider`, and `Shell`), Markdown notes, deterministic `flow` pipelines, isolated Git worktree layers, and live Browser / Desktop / Mobile portals onto a single GPU-accelerated infinite spatial canvas.

Instead of juggling a dozen disconnected terminal tabs, you wire agents together visually—or let an **Orchestrator** agent recruit, wire, delegate tasks, inspect live screens, and coordinate multi-stage workflows through a single unified `mao` binary.

## Highlights

- **Pure Rust + Metal Single Binary (`mao`)**: Launches the native GPU spatial canvas when invoked with no arguments, runs as a headless orchestration daemon with `--headless-bridge`, and acts as the zero-startup-overhead `mao` CLI inside every agent terminal.
- **14 Spatial Canvas Node Types**: Live PTY / Chat `Terminal`, Markdown / Flow `Note`, tabbed `Binder`, headless CDP Browser `Portal`, macOS `HostedApp`, Android / iOS `Device`, `FileTree`, `ProjectFile` editor, Git `Changes` viewer, `Team` matrix, `Rectangle` backdrop, freehand `Stroke`, floating `Label`, and `TextBlock`.
- **Graph-Scoped Multi-Agent RPC**: Agents can only message, inspect (`mao check`), or edit notes connected to them on the canvas—while Orchestrator terminals can dynamically `recruit`, `connect`, `sleep`, `wake`, and manage `W1..Wn` workstreams and `P1..Pn` human decision cards (`mao ask-person`).
- **Deterministic Markdown `flow` Engine**: Author multi-stage agent/script/human pipelines inside fenced ```` ```flow ```` blocks in Markdown notes, with offline static verification (`mao flow check`) for unbounded loops, unreachable forward `{{stage.output}}` references, and stage name typos.
- **True Git Worktree Layers**: Spin up parallel feature layers (`mao layer create`) backed by real Git worktrees, track live layer progress, and dry-run or fast-forward/merge back into `Main` (`mao layer merge --dry-run`).
- **Unified `@e` Accessibility Portals + `✂ Grab` Tool**: Drive headless Chrome/Chromium via CDP, macOS desktop windows via `System Events` (with 10s visual agent pointer overlays), Android devices via `adb`/`uiautomator`, and Xcode iOS Simulators via `simctl` + on-demand UIKit accessibility dylib injection. Drag `✂ Grab` across any portal viewport to crop screenshots and auto-attach matching `@e` element refs into the Prompt Composer.
- **100% Local & Isolated (`~/.openmao`)**: All Pro-equivalent capabilities (unlimited canvases, layers, flows, routines, `.mao-backup` archives, team packs, mobile QR companion UI, and SSH `mao-server`) are unlocked locally with zero cloud dependency and zero telemetry.

## Visual Tour

| Spatial Multi-Agent Canvas (Satin Dark) | Flow Pipeline & Live Chrome CDP `@e` Portal |
| --- | --- |
| ![Spatial Canvas Dark](./docs/assets/01-spatial-canvas-dark.png) | ![Flow and CDP Portal](./docs/assets/02-flow-and-cdp-portal.png) |
| **Command Palette (`⌘K`)** | **Mobile Companion Pairing (Ed25519 QR)** |
| ![Command Palette](./docs/assets/03-command-palette.png) | ![Mobile Companion QR](./docs/assets/04-mobile-companion-qr.png) |
| **Semantic Bird's-Eye Overview (`< 0.42x`)** | **Satin Light Room (WCAG 4.5:1 AA)** |
| ![Semantic Zoom Overview](./docs/assets/05-semantic-zoom-overview.png) | ![Satin Light Theme](./docs/assets/06-satin-light-theme.png) |

---

## Architecture

```mermaid
flowchart TB
    subgraph GUI["mao (Single Binary: Metal GUI · CLI · Headless Daemon)"]
        Canvas["Infinite Spatial Canvas (egui + wgpu Metal)"]
        CLI["mao CLI & ~/.openmao/bin/mao Shim"]
    end

    subgraph Core["openmao-orchestration"]
        Bridge["Unix Socket RPC Server (~/.openmao/run/bridge.sock)"]
        Hub["Orchestration Hub (Graph ACL · Tasks · Workstreams · Chat)"]
        Flow["Flow Parser, Static Checker & State Machine"]
        Layer["Git Worktree Layer Manager & Pack / Backup Engine"]
        Routine["Interval / Daily / Weekly / GitHub Routine Scheduler"]
        Store[("SQLite + Atomic JSON State")]
    end

    subgraph Runtime["Execution & Portals"]
        PTY["openmao-pty (portable-pty + vt100 ANSI/TrueColor + ACP Observer)"]
        Browser["Browser Portal (Headless Chrome CDP @e Snapshot)"]
        Desktop["Desktop App Portal (macOS Accessibility + Pointer Overlay)"]
        Mobile["Mobile Device Portal (Android ADB + iOS Simulator UIKit Dylib)"]
    end

    subgraph Remote["Companion & Remote"]
        Comp["openmao-companion (Ed25519 Identity · QR Pairing · Mobile Web UI)"]
        Srv["mao-server (SSH --stdio / TCP Remote Daemon + Artifact Signing)"]
    end

    Canvas <--> Hub
    CLI <-->|JSON-RPC| Bridge
    Bridge <--> Hub
    Hub <--> Flow
    Hub <--> Layer
    Hub <--> Routine
    Hub <--> Store
    Hub <--> PTY
    Hub <--> Browser
    Hub <--> Desktop
    Hub <--> Mobile
    Comp <--> Hub
    Srv <--> Hub
```

### Workspace Crates

| Crate | Target | Purpose |
| --- | --- | --- |
| `crates/protocol` | `openmao-protocol` | Satin v2 Dark/Light room tokens, 19 official swatches, 7 Chat Thread colours, WCAG 4.5:1 contrast helpers, 14 canvas node schemas, and Bridge RPC contracts |
| `crates/orchestration` | `openmao-orchestration` | `flow` parser/checker & runtime engine, Git worktree layer lifecycle, `mao-pack.toml` validator/installer, `.mao-backup` archives, routine scheduler, SQLite persistence, and Unix socket bridge |
| `crates/pty` | `openmao-pty` | `portable-pty` process spawner, `vt100` ANSI 16/256/TrueColor screen grid, environment injection, and ACP JSON-RPC trace observer |
| `crates/portals` | `openmao-portals` | Headless Chrome/Chromium CDP browser controller, macOS desktop app accessibility controller, and Android / Xcode iOS Simulator device controller |
| `crates/companion` | `openmao-companion` | Ed25519 keypair, QR pairing code generator, `axum` mobile companion Web UI, and local AI CLI availability detector |
| `crates/remote_server` | `mao-server` | Standalone remote daemon (`--stdio` over SSH or `--listen` over TCP) + Ed25519 release artifact signing & verification |
| `crates/app` | `mao` | Apple Metal spatial GUI, top/left/right/bottom Satin panels, unified CLI dispatcher, and 9 bundled clean-room Agent Skills |

---

## Deterministic Markdown Flows

Write repeatable multi-agent pipelines directly inside a Markdown note using a fenced ```` ```flow ```` block:

````markdown
# Release Pipeline

```flow
name: release-check

on error -> escalate
on abort -> cancelled

build: Builder -> verify
verify: Reviewer (within 20m) -> approved: land | changes: build (at most 3 times, then escalate)
land: ask the person -> ship: done | revise: build (at most 2 times, then cancelled)
escalate: notify the person -> cancelled
done: end
cancelled: end
```

## build
Implement {{input}} and incorporate any prior review notes: {{verify.output?}}

## verify
Review the changes from Builder ({{build.output}}) and run `cargo test --workspace`.
Reply with `mao result --outcome approved <task-id> "..."` or `--outcome changes`.

## land
Builder and Reviewer signed off:
{{verify.output}}
````

Validate any flow offline—before running a single agent:

```bash
mao flow new release-check > release.md
mao flow check release.md
mao flow check release.md --json
```

**Built-in Flow Safety Guardrails:**
1. Static analysis rejects unbounded loops (cycles without `(at most N times, then ...)`), unconditional forward `{{stage.output}}` references (unless marked optional with `?`), and unknown stage targets (with Levenshtein suggestions).
2. Agents are prohibited from writing to or modifying notes containing ```` ```flow ```` definitions.
3. Any flow containing a `script` stage can **only** be started by a human clicking **▶ Start** on the canvas—never autonomously by an agent.

---

## Quick Start

### Prerequisites

- **macOS 12.0+** (Apple Silicon or Intel; Metal GPU backend via `wgpu`)
- **Rust toolchain** (`cargo` / `rustc`)
- Optional for Portals: Google Chrome / Chromium (Browser Portal), Xcode Command Line Tools / Simulator (iOS Portal), Android Platform Tools `adb` (Android Portal)

### 1. Build & Run From Source

```bash
git clone https://github.com/k8scat/openmao.git
cd openmao

# Run workspace unit tests
cargo test --workspace

# Launch the native Apple Metal Spatial Canvas GUI
cargo run --release -p openmao-app --bin mao
```

### 2. Package Native macOS `OpenMAO.app` Bundle

```bash
./scripts/bundle-macos-app.sh
open dist/OpenMAO.app
```

`scripts/bundle-macos-app.sh` compiles optimized release binaries (`mao` and `mao-server`), signs and verifies `Contents/Resources/remote-server/darwin-arm64/mao-server` (`mao-server.sig.json`), installs all 9 clean-room agent skills into `Contents/Resources/agent-skills/`, generates `OpenMAO.icns`, writes `Contents/Info.plist`, and ad-hoc signs `dist/OpenMAO.app`.

---

## CLI Cheat Sheet

Every terminal spawned inside OpenMAO automatically prepends `~/.openmao/bin` to `PATH` and injects `MAO_CLI`, `MAO_SOCKET`, `MAO_PEER_ID`, `MAO_PEER_TOKEN`, `MAO_LAYER_NAME`, `MAO_LAYER_PATH`, and `MAO_PORT_BASE`.

```bash
# Discovery & Peer Messaging
mao list [--all]                                   # Inspect identity, connected peers, notes & portals
mao peers                                          # Connected peers as JSON
mao ask --workstream W1 "Builder" "Run cargo test" # Delegate task & wait for `mao result`
mao send "Reviewer" "Audit crates/orchestration"   # Queue async task & print task ID
mao check "Builder"                                # Read connected agent's live terminal screen
mao progress <task-id> 2/4 --title "Testing"       # Publish live task progress
mao result --outcome approved <task-id> "LGTM"     # Complete assigned task

# 7-Colour MAO Chat & Human Attention Queue
mao say --progress --ran "cargo test --workspace"  # Post structured execution trace step
mao say "All tests passed." --attach report.md     # Reply in active colour thread & close turn
mao chat recall [blue|list] --turns 10             # Recover thread history
mao ask-person "Ship v0.18.26?" --options "Ship|Hold" --decision

# Orchestrator Team Management & Notes
mao preset list
mao role create "Auditor" --body "Focus on safety boundaries and tests"
mao recruit "Auditor-1" --preset "Codex" --role "Auditor"
mao connect "Lead" "Auditor-1"
mao note create "Architecture" "# Core Decisions"
mao note append "Architecture" "- Satin v2 tokens"

# Workspaces, Canvases & Git Worktree Layers
mao workspace create "Platform"
mao canvas create "openmao" --dir ~/code/openmao --workspace "Platform"
mao layer create "feat-portals" --branch feat/portals
mao layer status "Implementing CDP snapshot" --state working --progress 3/5
mao layer merge "feat-portals" --dry-run

# Portals, Routines, Packs & Backups
mao portal create https://example.com "Docs"
mao portal snapshot "Docs"                         # Dump @e1..@eN accessibility refs
mao portal devices                                 # List Android ADB & Xcode iOS Simulators
mao routine create "Health" --every 30m --to "Reviewer" --command "Check CI"
mao pack init ./my-team-pack && mao pack check ./my-team-pack
mao pack add ./my-team-pack --yes
mao backup create
```

---

## Runtime Isolation

OpenMAO stores all state under `~/.openmao` (overridable via `OPENMAO_HOME`) so it never touches `~/.mao` or other tools on your machine:

```text
~/.openmao/
├── agent-skills/   # 9 bundled agent SKILL.md definitions
├── backups/        # .mao-backup tar.gz workspace snapshots
├── bin/mao         # Auto-generated CLI shim placed first on terminal PATH
├── packs/          # Installed team & arrangement packs
├── run/bridge.sock # Local Unix domain RPC socket
└── state/          # navigator.json, openmao.sqlite & Ed25519 companion identity
```

## License

Released under the [MIT License](./LICENSE).
