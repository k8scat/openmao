# OpenMAO

<p align="center">
  <strong>开源空间化多智能体开发工作台与编排 CLI（Spatial Multi-Agent Workspace）</strong><br/>
  基于纯 Rust + Apple Metal (<code>eframe</code> / <code>egui</code> + <code>wgpu</code>) 原生构建 · 本地优先 · 零遥测
</p>

<p align="center">
  <a href="./README.md">English</a> · <a href="./README_CN.md">简体中文</a>
</p>

<p align="center">
  <img src="./docs/assets/openmao-demo.gif" alt="OpenMAO 空间化多智能体开发工作台实机演示" width="100%" />
  <br/>
  <sub>Apple Metal 实机录制：多 Agent 实时 PTY 与 7 色对话 · Flow 审批门禁 · Chrome CDP <code>@e</code> 门户 · <code>⌘K</code> 命令面板 · 语义鸟瞰总览 · Satin 亮色主题（<a href="./docs/assets/openmao-demo.mp4">1080p 高清 MP4 视频</a>）</sub>
</p>

---

**OpenMAO** 将各类 AI 编程智能体（`Claude Code`、`Codex`、`OpenCode`、`Grok`、`Antigravity`、`Kimi Code`、`Gemini`、`Aider` 与 `Shell`）、Markdown 协作笔记、确定性 `flow` 流水线、Git Worktree 隔离图层以及浏览器 / 桌面应用 / 移动设备门户（Portal）统一呈现在一块 GPU 加速的无限空间画布上。

无需在十几个割裂的终端标签页之间来回切换，你可以通过可视化连线组建智能体团队，或将主终端设为 **Orchestrator**，由它通过统一的 `mao` 命令自动招募节点、建立拓扑连线、分发任务、巡检终端屏幕并推进多阶段工作流。

## 核心特性

- **纯 Rust + Metal 单二进制架构 (`mao`)**：无参数直接启动 Apple Metal 无限空间画布 GUI；`--headless-bridge` 启动无头后台编排守护进程；带子命令则作为零启动开销的 `mao` CLI 运行。
- **14 种空间画布节点**：实时 PTY / Chat `Terminal`、Markdown / Flow `Note`、多标签 `Binder`、Headless CDP 浏览器 `Portal`、macOS 桌面应用 `HostedApp`、Android / iOS `Device`、`FileTree`、`ProjectFile` 代码编辑器、Git `Changes` 变更检视提交器、`Team` 矩阵、`Rectangle` 分区背景、自由画笔 `Stroke`、`Label` 与 `TextBlock`。
- **基于连线拓扑的权限隔离与 7 色对话**：普通智能体仅能与画布上连线的节点通信、查看屏幕（`mao check`）或读写连线笔记；Orchestrator 节点可动态执行 `recruit`、`connect`、`sleep`、`wake`，管理 `W1..Wn` 工作流（Workstreams）与 `P1..Pn` 人工决策卡片（`mao ask-person`）。
- **确定性 Markdown `flow` 引擎**：在笔记的 ```` ```flow ```` 代码块中声明多阶段智能体/脚本/人工审批流水线；`mao flow check` 支持离线静态检测无界死循环、未就绪前置 `{{stage.output}}` 引用与阶段拼写错误；含 `script` 阶段的流水线强制要求人工点击启动且对智能体只读防篡改。
- **原生 Git Worktree 并行图层（Layers）**：一键创建底层绑定真实 Git Worktree 的并行开发图层（`mao layer create`），支持进度追踪与合并预检（`mao layer merge --dry-run`）。
- **统一 `@e` 无障碍快照门户与 `✂ Grab` 框选工具**：支持 Headless Chrome CDP、macOS `System Events`（含 10 秒智能体鼠标轨迹叠加）、Android `adb`/`uiautomator` 以及 Xcode iOS Simulator（按需编译注入 UIKit 无障碍快照 dylib）。使用顶部 `✂ Grab` 工具框选门户画面即可自动裁剪截图并提取对应 `@e` 元素注入底部输入框。
- **完全本地解锁与目录隔离 (`~/.openmao`)**：无限画布、图层、Flow、Routine 定时任务、`.mao-backup` 备份、Team Packs、手机扫码 Companion Web 面板及 SSH 远程 `mao-server` 全部本地开放，状态严格隔离于 `~/.openmao`（可通过 `OPENMAO_HOME` 覆盖），零云端依赖、零遥测。

## 界面实拍

| 无限空间多智能体画布（Satin Dark） | Flow 流水线与 Chrome CDP `@e` 门户 |
| --- | --- |
| ![Spatial Canvas Dark](./docs/assets/01-spatial-canvas-dark.png) | ![Flow and CDP Portal](./docs/assets/02-flow-and-cdp-portal.png) |
| **全局命令面板（`⌘K`）** | **手机端 Companion Ed25519 扫码配对** |
| ![Command Palette](./docs/assets/03-command-palette.png) | ![Mobile Companion QR](./docs/assets/04-mobile-companion-qr.png) |
| **语义化鸟瞰架构视图（`< 0.42x`）** | **Satin Light 亮色主题（WCAG 4.5:1 AA）** |
| ![Semantic Zoom Overview](./docs/assets/05-semantic-zoom-overview.png) | ![Satin Light Theme](./docs/assets/06-satin-light-theme.png) |

## 快速开始

### 1. 源码编译与运行

```bash
git clone https://github.com/k8scat/openmao.git
cd openmao

# 运行工作区单元测试
cargo test --workspace

# 启动原生 Apple Metal 空间画布 GUI
cargo run --release -p openmao-app --bin mao
```

### 2. 打包原生 macOS 应用 (`dist/OpenMAO.app`)

```bash
./scripts/bundle-macos-app.sh
open dist/OpenMAO.app
```

打包脚本会自动完成 Release 编译、`mao-server` Ed25519 产物签名与验签、内置 9 套 Agent Skills 安装、`OpenMAO.icns` 图标生成、`Info.plist` 写入以及 `codesign` 签名校验。

## 开源协议

基于 [MIT License](./LICENSE) 开源。
