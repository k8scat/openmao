# OpenMAO

**OpenMAO** (`v0.18.26`) is a clean-room, pure-Rust native macOS Spatial Multi-Agent Development Workspace & Orchestration CLI inspired by MAO (`eframe` / `egui` + `wgpu` Apple Metal backend).

All local capabilities (unlimited canvases, Git worktree layers, multi-stage `flow` pipelines, scheduled routines, browser/desktop/mobile portals, `.mao-backup` workspace archives, team packs, and mobile companion pairing) are unlocked locally with zero telemetry.

---

## Runtime Isolation (`~/.openmao`)

OpenMAO keeps all state, sockets, shims, skills, and SQLite databases strictly isolated under `~/.openmao` (overridable via `OPENMAO_HOME`), so it can coexist side-by-side with `/Applications/MAO.app` without touching `~/.mao` or `~/Library/Application Support/MAO`:

- `~/.openmao/state/navigator.json` & `~/.openmao/state/openmao.sqlite` — workspaces, folders, canvases, layers, tasks, chat threads, flow runs, routines
- `~/.openmao/run/bridge.sock` — Unix domain RPC socket connecting terminal agents and `mao` CLI commands to the live canvas
- `~/.openmao/bin/mao` — auto-generated CLI shim prepended to `PATH` inside every spawned PTY terminal (`MAO_CLI`, `MAO_SOCKET`, `MAO_PEER_ID`, `MAO_PEER_TOKEN`, `MAO_LAYER_NAME`, `MAO_LAYER_PATH`, `MAO_PORT_BASE`)
- `~/.openmao/agent-skills/` — 9 clean-room agent skills (`mao`, `mao-chat`, `mao-flows`, `mao-manager`, `mao-portal`, `mao-portal-apps`, `mao-portal-devices`, `mao-routines`, `mao-workspace`)

---

## Workspace Architecture

| Crate | Binary / Lib | Responsibility |
| --- | --- | --- |
| `crates/protocol` | `openmao-protocol` | Satin v2 Dark/Light room tokens, 19 official swatches, 7 Chat Thread colours, WCAG 4.5:1 contrast helpers, 14 canvas node schemas, and Bridge RPC types |
| `crates/orchestration` | `openmao-orchestration` | ```` ```flow ```` parser/static analyzer & runtime state machine, Git worktree layer manager, `mao-pack.toml` validator/installer, `.mao-backup` archives, routine scheduler, SQLite store, and Unix socket bridge server |
| `crates/pty` | `openmao-pty` | `portable-pty` process manager + `vt100` ANSI/256/TrueColor terminal screen parser & ACP JSON-RPC trace observer |
| `crates/portals` | `openmao-portals` | Headless Chrome/Chromium CDP browser portal (`@e` accessibility refs), macOS desktop app portal (`System Events` accessibility + 10s agent pointer overlay), Android (`adb` + `uiautomator`) & Xcode iOS Simulator (`xcrun simctl` + UIKit accessibility injector dylib) |
| `crates/companion` | `openmao-companion` | Ed25519 identity keypair, QR pairing code generator, `axum` mobile companion Web UI, and local AI CLI preset detector |
| `crates/remote_server` | `mao-server` | Headless remote agent daemon (`--stdio` over SSH or `--listen` over TCP) + Ed25519 artifact signing (`--sign-artifact` / `--verify-artifact`) |
| `crates/app` | `mao` | Single-binary dual-role executable: launches the Apple Metal infinite spatial canvas GUI with no arguments, `--headless-bridge` for daemon mode, or full `mao <command>` CLI |

---

## Spatial Canvas Features

- **14 Canvas Node Kinds**: Live PTY/Chat `Terminal` (`Claude Code`, `Codex`, `OpenCode`, `Grok`, `Antigravity`, `Kimi Code`, `Gemini`, `Aider`, `Shell`), Markdown/Flow `Note`, Tabbed `Binder`, Browser `Portal`, `HostedApp`, Mobile `Device`, `FileTree`, `ProjectFile` editor, Git `Changes` diff/stage/commit viewer, `Team` matrix, `Rectangle` backdrop, freehand `Stroke`, floating `Label`, and `TextBlock`.
- **Infinite Pan & Semantic Zoom**: Smooth pan/zoom (`0.18x`–`2.50x`), architectural bird's-eye overview tiles below `0.42x`, cubic Bézier agent wires with animated task-in-flight pulses, interactive `✂ Grab` portal crop-to-composer tool, and bottom-right minimap HUD.
- **Orchestrator & Attention Rail**: Graph-scoped peer messaging (`mao ask`, `mao send`, `mao check`, `mao progress`, `mao result`), 7-colour `mao say` / `mao chat recall` threads, `W1..Wn` workstreams, and `P1..Pn` `Needs You` decision cards (`mao ask-person`).
- **Deterministic Flows (`mao-flows`)**: Author multi-stage pipelines inside ```` ```flow ```` blocks in Markdown notes; static verification via `mao flow check <file.md|-> [--json]` catches unbounded cycles, unreachable forward `{{stage.output}}` references, and stage typos; flows containing `script` stages require human authorization to start.

---

## Build, Test & Package (`OpenMAO.app`)

### 1. Run Unit Tests

```bash
cargo test --workspace
```

### 2. Launch Spatial GUI (Apple Metal / `wgpu`)

```bash
cargo run --release -p openmao-app --bin mao
```

### 3. Build Native macOS Application Bundle (`dist/OpenMAO.app`)

```bash
./scripts/bundle-macos-app.sh
open dist/OpenMAO.app
```

`scripts/bundle-macos-app.sh` compiles optimized release binaries, signs and verifies `Contents/Resources/remote-server/darwin-arm64/mao-server` (`mao-server.sig.json`), installs all 9 agent skills into `Contents/Resources/agent-skills/`, generates `OpenMAO.icns`, writes `Contents/Info.plist`, and ad-hoc signs `dist/OpenMAO.app`.

### 4. CLI Quick Reference

```bash
mao --version
mao help
mao list [--all]
mao peers
mao flow new release-pipeline > release.md
mao flow check release.md --json
mao ask --workstream W1 "Builder" "Implement feature and run cargo test"
mao say --progress --ran "cargo test"
mao say "All tests green."
mao layer create "feat-auth" --branch feat/auth
mao layer merge "feat-auth" --dry-run
mao portal create https://example.com "Docs"
mao pack init ./my-team-pack
mao pack check ./my-team-pack
mao backup create
```
