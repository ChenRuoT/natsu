# Natsu GPUI 迁移与切换路线图（Shift to GPUI）

> **分支**：`feat/gpui-migration`
> **Worktree**：`E:\natsu-worktrees\gpui-migration`
> **基线提交**：`main` @ `8c41327b`（2026-12-08，已包含 PR #33 `feat/dsh-gpui-mobile` 与 PR #34 `fix/harness-idle-prompt-timeout`）
> **目标**：将 Rust + GPUI 原生桌面端（`crates/natsu-core` + `crates/natsu-gpui`）推进至 **Windows 11 + macOS 双主力生产可用（Linux 次优先）**，正式替代 React + Tauri v2 桌面端成为 Natsu 生产主力应用。
> **当前进度（2026-12-11）**：M0–M4 已全部完成（含 PR #69 手工核对通过），ADR-1 至 ADR-4 已最终拍板，正式进入 **M5（用量统计页移植、ADR-2 直接接管、打包自更新、端到端回归与 Cutover）**。
> **更新（2026-12-23）**：用户决定提前启动 Tauri 移除，不再等 M5 签收。GPUI 是唯一的桌面端，Tauri 待删除，不再接受任何改动，缺陷修复也不例外（[规则与两种例外](../../AGENTS.md#desktop-policy-gpui-only-tauri-pending-removal)）。M5 验收与试用条件尚未满足，下文清单仍然有效；代码尚未删除，移除工作另开 issue 规划。下文与此不一致的 Tauri 安排以本条为准。

---

## 1. 背景与战略判断

### 1.1 为什么 GPUI 迁移是必做项

1. **多 Agent 工作台的性能天花板**：Natsu 的核心场景是同时运行多个 CLI Agent、多终端 ConPTY、大体积 Diff 和长对话流。Tauri（WebView2 / WKWebView）在并发流式渲染、万行对话滚动、终端 IPC 序列化与常驻内存占用上存在天然的 DOM/WebView 瓶颈；GPUI 将 UI 绘制、终端仿真（`alacritty_terminal`）、语法高亮（`tree-sitter`）和状态管理全部收进单一 Rust 进程、零 IPC 走 GPU 渲染，长期来看是该品类的终极形态。
2. **绝大部分基础重写工作已完成**：当前原生底座已达 **~27.5 万行 Rust**（`crates/natsu-core` 169 个文件约 7.8 万行、`crates/natsu-gpui` 300 个文件约 19.7 万行），已涵盖虚拟化对话流、Markdown/Mermaid、Tree-sitter 编辑器、终端、Git/Diff/Worktree、全部 12 个 Provider（含已合入 `main` 的 `dsh`）、Remote SSH、Mobile QUIC、Monos、Notes、Inbox、Automations 与原生 Visuals。本次任务不是从 0 重写，而是 **“补齐 Windows/Linux 平台短板 + 同步 Natsu 增量特性 + 真机验收与发布切换”**。
3. **尽早结束双端维护税**：只要 Tauri 与 GPUI 长期并存，每个新特性（如 `/swarm`、Worktree Lifecycle Hooks、新 Provider 扩展）都要实现两套代码、维护两套 SQLite Schema 和两套测试。既然确认迁移必做，应当尽早跨过切换点（Cutover）。

### 1.2 四条核心执行原则

1. **停止 Tauri 侧开发**：Tauri 桌面端待删除，不接受任何改动（2026-12-23 起；此前为只接受关键 Bug 修复与安全补丁）。
2. **Windows 11 优先探底**：业务模块搬运（Job Object、托盘、通知、Swarm 等）工作量明确且有 `src-tauri/` 现成代码参考；唯一不可控变量是 `vendor/gpui-pre-windows` 在 Windows 11 真机上的 **DirectX 渲染、中文 IME、高 DPI 与显存稳定性**，必须在 M0 最先验证。
3. **区分“Cutover 达标线”与“Post-Cutover 长尾项”**：Cutover 阶段以 **Windows 11 + macOS 日常主力可用、数据零丢失、核心功能无回退** 为准；不因追求 100% 边缘能力对齐（如全量 12 Provider 冷门特性、Linux 全发行版打磨、屏幕阅读器完整覆盖）无限期推迟切换。
4. **守住工程与合规底线**：
   - `natsu-core` 保持零 Tauri / 零 GPUI 依赖，业务逻辑下沉至 core，UI 视图留在 `natsu-gpui`。
   - 共用 `natsu.db` 时保持向前/向后 Schema 兼容，绝不破坏用户既有会话数据。
   - 严格遵守 `AGENTS.md` 中的 MIT 双版权、`NOTICE` 第三方归属、不捆绑闭源 CLI 二进制、不重新引入 `zed-scap` 等规则。

---

## 2. 现状基线与全景缺口盘点（基于 `main` @ `8c41327b`）

> 相比上游 `0.16.0-preview.14` 快照，`main` 已通过 PR #33（`c6d4e4d9`）将 DeepSeek Harness（`dsh`）接入 `natsu-core` / `natsu-gpui` / `mobile`（Provider 枚举已齐 12 个）。另有一条未合入分支 `fix/gpui-idle-prompt-timeout`（`10d451da`）修复了 GPUI 侧 ACP/OMP 闲置超时问题，需在本迁移中合入。

### 2.1 平台与 CI 缺口（P0）

| 领域 | 当前 GPUI 状态 | 参考实现 / 位置 | 影响 |
| --- | --- | --- | --- |
| **Windows / Linux GUI CI** | `.github/workflows/native.yml` 的 `desktop` 任务仅跑 `macos-latest`；Windows/Linux 只跑 `natsu-core` | `.github/workflows/native.yml` | 非 macOS 回归无法自动拦截 |
| **Windows 测试与 Clippy** | 历史记录（`docs/native/verification.md`）显示 Windows 端 GPUI 测试有 16 个失败（file-link / worktree / terminal / pane-layout）且 strict Clippy 有未清告警 | `docs/native/verification.md` | 无法建立 Windows 质量基线 |
| **Windows 进程树隔离** | `crates/natsu-core/src/process.rs` 仅设 `CREATE_NO_WINDOW \| CREATE_NEW_PROCESS_GROUP` + `taskkill /T /F`；无 Job Object；`retire()` 无优雅退出窗口 | `src-tauri/src/windows.rs`、`src-tauri/src/pty.rs` | 崩溃或关闭时可能残留孤儿进程；强杀可能打断凭证写入 |
| **Windows 注册表 PATH 热读取** | `crates/natsu-core/src/scm/shell.rs` 的 `load_login_shell_env()` 在 Windows 只读继承的 `PATH`，不读注册表 | `src-tauri/src/harness.rs`（`login_shell_env`） | 启动后新装 CLI 或 `setx` 配 Key 必须重启 Natsu |
| **Windows 终端前台检测** | `crates/natsu-gpui/src/terminal.rs` 的 `foreground_label()` 在非 Unix 恒返回 `None`；`Drop`/中止仅 Unix 发 `SIGHUP` | `crates/natsu-gpui/src/terminal.rs`、`src-tauri/src/pty.rs` | 终端标签不显示前台命令；关闭运行中终端不提示确认 |
| **Windows 终端 Shell 切换** | `crates/natsu-gpui/src/terminal/shell.rs` 为固定优先级探测，无 UI 选择 `cmd` / `pwsh` 及按标签记忆 | `src-tauri/src/pty.rs`、`localStorage` `natsu.terminalShell` | 相比 Tauri 功能回退 |
| **系统资源压力监控** | `crates/natsu-core/src/resources.rs` 的 CPU/内存采样与 PID birth-time 仅 macOS；`process_snapshot()` 硬编码 `/bin/ps` | `crates/natsu-core/src/resources.rs`、`src-tauri/src/resources.rs` | Windows 上资源压力检测与进程列表直接失效 |

### 2.2 系统级集成与富媒体缺口（P0 / P1）

| 领域 | 当前 GPUI 状态 | 参考实现 / 位置 | 影响 |
| --- | --- | --- | --- |
| **系统托盘 & Close to tray** | `monos/status.rs` 仅实现 macOS `NSStatusBar`；`shell.rs` 的 `close_to_tray` 逻辑被 `#[cfg(target_os = "macos")]` 锁死 | `src-tauri/src/tray.rs`、`crates/natsu-gpui/src/shell.rs` | Windows/Linux 关窗直接退出，中断后台 Agent/Mono/定时任务 |
| **原生通知 & 任务栏角标** | `notifications/platform.rs` 在非 macOS 全为 `Unsupported` 空桩 | `src-tauri/src/notifications.rs` | Agent 完成/需审批无系统级提醒 |
| **提示音** | `sound.rs` 仅在 macOS 调用 `/usr/bin/afplay` | `crates/natsu-gpui/src/sound.rs` | Windows/Linux 静音 |
| **Quick Composer 全局热键与浮窗** | `quick_composer/hotkey.rs` 基于 macOS Carbon HIToolbox；`monos/floating.rs` 的隐藏与拖拽仅 macOS | `src-tauri/src/quick_composer.rs`、`src-tauri/src/mono_chat.rs` | Windows/Linux 无法全局呼出 Quick Composer 与浮窗 |
| **HTML Artifact 面板** | `monos/html.rs` 在 macOS 用 `WKWebView` 沙箱渲染，非 macOS 退化为 `div().child(self.body)` 纯文本输出 | `crates/natsu-gpui/src/monos/html.rs` | Windows/Linux 无法查看 HTML 生成物 |
| **视频与 AVIF 预览** | `file_editor/media.rs` 仅 macOS 有原生视频播放器和 AVIF 解码 | `crates/natsu-gpui/src/file_editor/media.rs` | 文件预览与 Inbox 内联视频在非 macOS 不可用 |
| **显存回收 / 内存诊断 / 拼写检查** | `gpu_trim.rs` 底层 trim、`mimalloc`、`memory_log`、`hang_watchdog`、`input/spelling.rs` 仅 macOS | `crates/natsu-gpui/src/main.rs`、`gpu_trim.rs` | Windows 长时间运行内存/显存表现缺乏保护与观测 |

### 2.3 业务功能与数据层漂移（P1）

| 领域 | 当前 GPUI 状态 | Tauri 参考实现 | 优先级 |
| --- | --- | --- | --- |
| **Swarm（`/swarm`）** | 完全缺失（0 代码支持） | `src/features/swarm/`、`src-tauri/src/swarm.rs`、`src-tauri/src/control_cli/`、`src/features/sessions/model/agentTeam.ts` | **P1（Cutover 必做）** |
| **Worker Checkpoint 越界校验** | `crates/natsu-core/src/checkpoint.rs` 仅有单会话 turn checkpoint，缺 worker 基线对比 | `src-tauri/src/checkpoint/worker.rs` | **P1（Swarm/Orchestrator 依赖）** |
| **SQLite Schema 对齐** | `crates/natsu-core/src/store/shared_schema.sql` 停留在 v19，缺 `swarm_runs`、`worktree_removals`、`orchestration_*` 表 | `src-tauri/src/session_store.rs`、`src-tauri/src/swarm.rs` | **P1（防双端数据漂移）** |
| **Worktree 生命周期守卫** | `crates/natsu-core/src/worktree_management.rs` 缺 `worktree_removals` 持久化与活跃会话保护 | `src-tauri/src/worktree_lifecycle.rs` | **P1** |
| **Antigravity 本地配额** | `crates/natsu-core/src/usage/` 仅含 Claude / Devin / OpenCode / Pi，缺 Antigravity | `src-tauri/src/antigravity_usage.rs` | **P1** |
| **ACP/OMP 闲置超时修复** | 已在独立分支 `fix/gpui-idle-prompt-timeout`（`10d451da`）实现，尚未合入 `main` | `fix/gpui-idle-prompt-timeout` | **P1（直接合入）** |
| **WebView2 配置迁移实测** | `desktop_preferences/webview.rs` 的 Windows 分支仅在 Linux 用合成 fixture 测过 | `crates/natsu-core/src/desktop_preferences/webview.rs` | **P1** |
| **单实例与 `natsu.db` 并发保护** | 未阻止 Tauri 与 GPUI 同时写 `natsu.db` 或并发启动后台任务/手机连接 | `crates/natsu-gpui/src/main.rs` | **P1** |

### 2.4 架构与发布分发缺口（P1 / P2）

1. **`shell.rs` 巨型文件维护风险**：`crates/natsu-gpui/src/shell.rs` 单文件超过 13,400 行，新加 Swarm 等特性前需要按子域拆分，避免编译时间和耦合度持续恶化。
2. **Vendored `gpui-pre 0.3.9` 治理**：依赖 5 个 vendored crates（`vendor/gpui-pre*`），苹果端补丁较多而 Windows/Linux 端很少验证，需明确最小补丁规范与记录。
3. **打包、签名与自动更新实测**：`scripts/package-native.mjs`、`scripts/native-installer.nsi`、`crates/natsu-core/src/app_update/install.rs` 与 `.github/workflows/native-release.yml` 已具雏形，但尚未完成 Windows NSIS `/UPDATEPID` 静默升级、Linux `.deb`/`.rpm`/AppImage 升级及正式发布通道切换验证。
4. **品牌与文案残留**：`docs/native/preview-release-notes.md`、`docs/native/verification.md` 以及部分提示文案仍残留 `Monocode Native` / preview 标识，切换前需统一为正式 **Natsu** 身份。

---

## 3. 分阶段实施路线图（M0 → M5）

```mermaid
flowchart LR
    M0["M0: Windows 11 真机探底\n(2-3 天)"] --> M1["M1: Windows 地基与 CI 绿灯\n(4-6 天)"]
    M1 --> M2["M2: 跨平台系统集成与媒体\n(4-6 天)"]
    M1 --> M3["M3: 底层稳定性与数据迁移\n(5-8 天)"]
    M2 --> M4["M4: Swarm 与核心业务对齐\n(6-10 天)"]
    M3 --> M4
    M4 --> M5["M5: 回归、打包自更新与 Cutover\n(5-7 天 + Dogfooding)"]
```

---

### M0：Windows 11 真机探底 Spike（预计 2–3 天）

**目标**：在不做任何大规模业务移植前，先把 `vendor/gpui-pre-windows` 在 Windows 11 主力机上的真实底细摸透，确认没有不可绕过的框架级死胡同，并形成精确的 Defect List。

**具体任务**：
1. 在 `E:\natsu-worktrees\gpui-migration` 中直接执行 Windows 本地构建与测试基线采集：
   - `npm run native:test:dev`
   - `cargo clippy --manifest-path crates/natsu-gpui/Cargo.toml --locked -p natsu-core -p natsu-gpui --all-targets --profile native-dev -- -D warnings`
   - `npm run native:test`
   - 记录每一条 Clippy 告警和失败用例的根因分类（路径分隔符 / Unix 假设 / PTY / 渲染）。
2. 启动开发态 GUI（`npm run native:dev`），在真实 Windows 11 环境下逐项手工实测并记录录屏/日志：
   - **中文输入法（IME）**：微软拼音、搜狗/微信输入法在 Composer、文件编辑器、搜索框、终端中的组合输入、退格、选词确认与候选窗坐标定位。
   - **窗口与多屏 DPI**：标题栏拖拽、双击最大化、Win11 Snap Layouts 悬停弹层、跨 100%/125%/150%/200% 缩放显示器拖拽、最小化恢复。
   - **性能与显存**：加载 `--fixture`（10,000 条消息）测试滚动帧率、打字延迟、多终端输出，以及持续运行 1–2 小时后的内存/显存曲线。
   - **真实 Provider 首测**：在隔离开发库下用 Claude Code / Codex / Antigravity / `dsh` 至少各跑通一轮真实对话（流式输出、取消、恢复）。
3. 将探底结果写入 `docs/native/windows-spike-report.md`，对发现的底层问题分级（框架补丁 vs 应用层修复）。

**验收标准（Exit Criteria）**：
- [x] Windows 11 本地成功构建并启动 `natsu-gpui.exe`。
- [x] 产出完整的 Windows 失败测试清单、Clippy 告警清单与真机体验问题清单。
- [x] 明确确认 IME、DirectX 渲染与基本交互无无法解决的阻塞性缺陷（Go / No-Go 评审通过）。

---

### M1：Windows 平台地基与三端 CI 绿灯（预计 4–6 天）

**目标**：让 `natsu-gpui` 在 Windows（以及 Linux）成为一等公民：CI 全绿、进程/环境/终端基础体验追平 Tauri。

**具体任务**：
1. **清零 Windows 测试失败与 Clippy 告警**：
   - 修复 M0 盘点出的 27 个 Windows 测试失败（分类见 [windows-spike-report.md](windows-spike-report.md)）。M0 实测 strict Clippy 在 Windows 上已是 0 告警，只需保持。
   - 升级 [`.github/workflows/native.yml`](../../.github/workflows/native.yml)：新增 `windows-latest` 与 `ubuntu-latest` 的 `natsu-gpui` clippy / build / test（必要时对 headless GUI 测试做平台适配或 xvfb 封装），确保后续每次 PR 不会再引入非 macOS 破坏。
2. **Windows 进程树与优雅退出（`crates/natsu-core/src/process.rs`）**：
   - 参照 `src-tauri/src/windows.rs` 为子进程接入 Windows Job Object（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`），保证主进程异常退出时子进程树（Agent CLI、MCP、终端子进程）自动清理。
   - 优化 Windows 端 `retire()`：关闭 stdin 后给予短优雅退出窗口（类似 Unix 的 `EXIT_GRACE`），超时再执行 Job/进程树强杀，避免中断凭证或缓存落盘。
3. **Windows 注册表 PATH 动态刷新（`crates/natsu-core/src/scm/shell.rs`）**：
   - 移植 `src-tauri/src/harness.rs` 中 Windows 注册表读取逻辑（`HKCU\Environment` + 系统 `Environment`，展开 `REG_EXPAND_SZ`，继承 PATH 在前、注册表去重追加在后，控制总长度避免超 cmd.exe ~8 KB 上限）。
   - 为 `dsh` / `agy` / `claude` / `codex` 在 Windows 下补充 `.cmd` / `.bat` 与包管理器目录发现单元测试。
4. **跨平台系统资源与进程快照（`crates/natsu-core/src/resources.rs`）**：
   - 移除硬编码 `/bin/ps` 对非 Unix 的直接报错；Windows 使用 Win32 API（`GetSystemTimes`、`GlobalMemoryStatusEx`、Toolhelp32 进程快照 + 进程创建时间作为 `identity`），Linux 读取 `/proc`。
5. **Windows 终端体验追平 Tauri（`crates/natsu-gpui/src/terminal.rs`、`terminal/shell.rs`）**：
   - 实现 Windows 端终端前台子进程检测（基于 ConPTY 关联的 shell PID 子进程树采样），恢复标签名动态显示与“运行中终端关闭二次确认”。
   - 对齐 `+` 按钮右键选择 `cmd` / `pwsh`（左键单次、右键设为默认）、持久化默认 shell 设置、并在工作区快照中按终端标签记录所用 shell。

**验收标准（Exit Criteria）**：
- [x] `npm run native:check` 在 Windows 11 本机全绿（0 失败测试、0 Clippy 警告）。（2026-12-10，`feat/gpui-m4`）
- [x] `.github/workflows/native.yml` 在 macOS / Windows / Linux 三端均严格验证 `natsu-core` 与 `natsu-gpui`（`desktop-linux` 已升级为必需门禁）。
- [ ] 在 Windows 上安装新 CLI 或 `setx` 环境变量后，无需重启 GPUI 即可识别。（代码与单元测试已完成，真机手工复测转入 M5 [`verification.md`](verification.md) §2）
- [ ] 强杀 GPUI 进程后，所有派生 Agent 与终端子进程均无残留；关闭运行中终端弹出确认提示。（代码与单元测试已完成，真机手工复测转入 M5 [`verification.md`](verification.md) §2）

---

### M2：跨平台系统集成与富媒体策略（预计 4–6 天）

**目标**：消除非 macOS 端最直观的“半成品感”，补齐桌面常驻、通知提醒、快捷呼出与富内容查看能力。

**具体任务**：
1. **Windows / Linux 系统托盘与 Close to tray**：
   - 抽象平台托盘接口（macOS 沿用 `NSStatusBar`，Windows/Linux 引入轻量原生托盘实现，如 `tray-icon` / `muda` 或直接 Win32 `Shell_NotifyIconW`），与 `src-tauri/src/tray.rs` 行为保持一致（显示/隐藏主窗口、Quick Composer、Mono 列表、语言随 `natsu_core::i18n` 同步、真正退出）。
   - 解除 `crates/natsu-gpui/src/shell.rs` 中 `close_to_tray` 的 macOS-only 限制：Windows/Linux 关闭主窗口时隐藏窗口而非退出进程，托盘双击或菜单点击可还原并置顶。
2. **Windows / Linux 原生通知、角标与提示音**：
   - `notifications/platform.rs`：Windows 接入 WinRT Toast 通知（支持点击回调路由回对应 Session/Mono）；Linux 接入 `org.freedesktop.Notifications`（D-Bus）；任务栏闪烁/角标做平台适配。
   - `sound.rs`：Windows 通过 Win32 `PlaySoundW`（内存 WAV 播放，无需外部命令）播放既有 PCM 配方；Linux 通过 `pw-play`/`paplay`/`aplay` 降级播放。
3. **Quick Composer 全局热键与浮窗（Windows 优先）**：
   - `quick_composer/hotkey.rs`：为 Windows 实现基于 Win32 `RegisterHotKey` / 隐藏消息窗口线程的全局快捷键注册与冲突提示（复用已有的快捷键配置解析）；Linux 在 X11 支持全局热键、Wayland 给出明确提示或 XDG GlobalShortcuts portal。
   - `monos/floating.rs` 与 `shell/quick_composer.rs`：适配 Windows 下无边框浮窗的显示/隐藏、置顶、拖拽移动与焦点回收（确保不强制拉起主工作区窗口）。
4. **HTML Artifact 与媒体预览落地方案（按 ADR-1 执行）**：
   - **方案 A（推荐用于 Cutover）**：交互式可视化统一走 GPUI 原生 `visuals` 协议；对于历史或 Mono 生成的原始 HTML Artifact，在非 macOS 端提供结构化预览卡 + **“在默认浏览器中安全预览（沙箱临时文件 / 本地一次性只读 URL）”**，替代当前的源码纯文本倾倒；图片/SVG/GIF/WebP 保留纯原生渲染，视频支持点击调用系统播放器（并预留后续内嵌扩展点）。
   - **方案 B（可选增强，+3–5 天）**：在 Windows 上通过 `webview2-com` 嵌入无持久数据、无 Bridge 的沙箱 WebView2 子窗口，与 macOS `WKWebView` 行为对齐。

**验收标准（Exit Criteria）**：
- [x] Windows 11 下开启 `Close to tray` 后关闭主窗口，后台 Agent 继续运行，可从系统托盘重新打开或彻底退出。
- [x] Agent 回合结束 / 等待审批 / 定时提醒触发 Windows Toast 通知和提示音，点击通知准确跳回对应会话。
- [x] Windows 下全局快捷键可随时唤出并提交 Quick Composer，无需先切回主窗口。
- [ ] 非 macOS 端不再出现将原始 HTML 代码直接打印在面板中的降级 UI。（代码与单元测试已实现；新 Mono 已不能生成 HTML 产物，开发库无旧数据，手工复测转入 M5 [`verification.md`](verification.md) §2 Mono）

**进展（2026-12-09）**：代码已实现，CI 通过（Linux 非必需任务仅剩 mermaid 第三方测试失败）。Windows 11 手工验证通过前三项验收（PR #40）；验证中修复了“打开系统设置”闪退（`ShellExecuteW` 在点击回调内重入 GPUI，改为独立线程）和 Quick Composer 无法拖动（拖动区不能处理 mouse-down，否则取消系统移动）。
- 托盘：`src/tray.rs`（Windows `Shell_NotifyIconW`，独立消息线程，Explorer 重启后重建图标）；`shell.rs` 的 `sync_tray` 随 Close to tray 偏好创建/移除托盘、随语言更新菜单；Windows 关闭主窗口时隐藏而非退出（通过窗口类名查找主窗口 HWND，找不到时照常关闭）。Toast 点击、Quick Composer “启动并打开”会先取消隐藏。
- 通知与提示音：`notifications/platform_windows.rs`（WinRT Toast，AUMID `com.chenruot.natsu.gpui`，点击路由回会话/提醒，任务栏闪烁代替角标）、`platform_linux.rs`（notify-rust，监听上限 64，正文转义）、`sound.rs`（Windows `PlaySoundW` 内存播放，Linux `pw-play`/`paplay`/`aplay`）。
- 全局热键：`quick_composer/hotkey.rs` Windows `RegisterHotKey`；Windows/Linux 默认快捷键改为 `ctrl-shift-space`（Win+Shift+Space 被系统输入法切换占用）；Quick Composer 内 ⌘P/⌘./⌘↵ 在 Windows/Linux 改为 Ctrl；截图按钮仅 macOS 显示。
- HTML Artifact：非 macOS 显示预览卡（标题、大小、“在浏览器中打开”），页面写入 `temp/natsu-html/<hash>.html`（带 CSP + sandbox iframe + UTF-8 声明；Unix 下目录 0700、文件 0600 并校验属主）。
- 未完成 / 后续：Linux 托盘与 Close to tray、Linux 全局热键（目前提示不支持）、`raw-window-handle` 精确获取 HWND、视频降级 UI 缺少“外部打开/定位/复制路径”按钮且 Windows 下 `file://` URL 构造不正确（`file_editor/media.rs`）、Linux 代码与新增单元测试仅待 CI 编译。

---

### M3：底层稳定性、配置迁移与数据安全（预计 5–8 天）

**目标**：解决 M0 暴露的 Windows 底层渲染/输入体验问题，并打通从 Tauri 到 GPUI 的零痛点无缝迁移。

**进展（2026-12-10，`feat/gpui-m3`）**：代码已实现，单元测试通过，Windows 11 手工验证通过（见下方“已验证”）。未修改 `vendor/gpui-pre-windows`。
- 不透明度叠加：`theme.rs` 新增 `body_fill`，开启“应用到主窗口”时主体层透明，主窗口与侧边栏在任意不透明度下合成一致（单元测试覆盖黑/白桌面）。
- 透明效果关闭：`system_transparency.rs` 读取并监听 `HKCU\…\Themes\Personalize\EnableTransparency`；关闭时 `window_glass` 回退为不透明主题与 `Opaque` 背景，避免 Acrylic 退化为近黑色。
- 中文输入法：终端实现 `EntityInputHandler`（组合文本在光标处带下划线绘制，提交后写入 PTY；普通字符与 AltGr 字符改走输入处理器）；Composer 与代码编辑器在组合中光标位置变化（换行、滚动）时调用 `invalidate_character_coordinates`，候选框随之移动。
- 单实例：`natsu-core/src/instance.rs`（Windows 命名互斥量 / Unix flock + 回环 TCP + token）；二次启动转交 `--cwd` 并唤醒窗口（含托盘隐藏状态）；管理员实例的互斥量拒绝访问时视为已在运行；端点记录仅在 pid 存活时使用，退出时由 `on_app_quit` 删除；对方明确拒绝时不再重试 5 秒；每个连接独立线程并限制整体读取时限；启动期提示的语言从 WebView 存储读取，不打开 `natsu.db`。与 Tauri 同库运行时弹窗要求先退出 Natsu。
- 偏好迁移：语言、终端 Shell、Swarm 模型偏好可导入；检测 Tauri 仍在运行；迁移完成标记避免覆盖原生修改。
- 日志与内存：日志写入平台标准目录（Windows `%LOCALAPPDATA%\com.chenruot.natsu\logs`）；内存日志在 Windows/Linux 启用；Windows 使用 mimalloc。
- 已验证（2026-12-10，项目负责人，Windows 11 主力机）：微软拼音在终端（cmd/pwsh）与换行 Composer 中组合、上屏、候选框跟随，普通字符无重复；关闭/开启透明效果实时切换且不发黑；不透明度各档主窗口与侧边栏一致；二次启动唤醒（含托盘、最小化、`--cwd`）、管理员/普通权限混合启动、端点文件退出即删；Tauri 运行时的冲突对话框（中文）、取消与重试；从真实 Tauri 数据首次迁移（项目、会话、主题、语言、终端 Shell，Swarm 模型偏好已存入 sidecar 待 M4 使用），迁移标记写入后原生修改不被覆盖，回到 Tauri 无报错；日志写入平台目录。
- 尚未覆盖：多屏 DPI 与长时间（半天）连续使用。

**具体任务**：
1. **修复 M0 暴露的 `gpui-pre-windows` 底层缺陷**：
   - 重点攻坚中文 IME 组合文本、候选框坐标、多屏 DPI 缩放、Win11 Snap Layouts、透明/磨砂效果退化（Mica / Acrylic 或纯色回退避免闪烁）。
   - **修复“将侧边栏不透明度应用到主窗口”时的叠加问题（M0 手工测试发现）**：启用该选项后，侧边栏不透明度在主窗口被叠加了一遍，导致主窗口始终比侧边栏更不透明。线索：`crates/natsu-gpui/src/theme.rs` 中 `shell` 取 `sidebar_opacity` 作为 alpha，`pane` 在 `body_glass` 下又叠一层 0.28，而窗口本身（`window_glass`）已绘制一层玻璃底色；需确认叠加发生在哪一层后再改，并为“不透明度 N% 时主窗口与侧边栏合成结果一致”补一个单元测试。这不是 Windows 专属问题，其他平台应一并检查。
   - 所有对 `vendor/gpui-pre-windows` 的修改必须保持最小化，并在 `docs/native/migration.md` 与 `NOTICE` 中清晰记录补丁目的，方便日后升级。
2. **Windows 内存与显存治理**：
   - 在 `crates/natsu-gpui/Cargo.toml` 评估 Windows 启用 `mimalloc`（或验证系统分配器在长时间图片/Atlas 刷新下的驻留表现）。
   - 补齐 `gpu_trim.rs` 在 DirectX/Blade 渲染路径上的资源回收验证，并开放跨平台轻量级日志/卡顿诊断（将 `frame_log` / `app_log` 路径统一到 `%LOCALAPPDATA%\com.chenruot.natsu\logs\` 或平台标准日志目录）。
3. **真实 Windows 环境 WebView2 偏好迁移验证**：
   - 在真实安装了 Tauri 版 Natsu 的 Windows 11 机器上验证 `crates/natsu-core/src/desktop_preferences/webview.rs` 读取真实 WebView2 `Local Storage/leveldb`：确认主题、语言（`natsu.language`）、已打开项目列表、模型默认值、终端 Shell（`natsu.terminalShell`）、Swarm 模型偏好（`natsu.swarm.modelPreferences`）等关键配置准确导入。
   - 若 Tauri 正在运行导致 LevelDB 快照不完整，明确提示用户关闭旧版后再迁移，并记录迁移完成标记避免重复覆写原生修改。
4. **单实例保护与 `natsu.db` 并发安全**：
   - 在 `crates/natsu-gpui/src/main.rs` 接入单实例锁（Windows Named Mutex / Unix flock），二次启动自动唤醒已有窗口并传递 `--cwd` 等参数。
   - 在共享 `natsu.db` 所在目录增加进程活跃锁检查（检测 Tauri 与 GPUI 是否同时指向生产库），防止双端同时运行导致 SQLite 写锁冲突、Automations 重复触发或 Mobile QUIC 端口（UDP 38416）争用。

**验收标准（Exit Criteria）**：
- [ ] Windows 11 下中文 IME、多屏缩放、万行长对话滚动连续使用半天无崩溃、无明显输入延迟或显存泄漏。（中文 IME 已在 M3 手工通过；多屏 DPI 与长时间连续使用转入 M5 Dogfooding 门禁 [`verification.md`](verification.md) §5）
- [x] 开启“将侧边栏不透明度应用到主窗口”后，主窗口与侧边栏在任意不透明度下视觉一致，不再出现主窗口更不透明。
- [x] 从真实 Tauri 安装环境首次启动 GPUI，既有项目、会话历史、主题、语言及偏好完整迁移，零数据损坏。
- [x] 重复启动 GPUI 或与 Tauri 同时启动时，有清晰的单实例唤醒或冲突保护提示，不会损坏 `natsu.db`。

---

### M4：核心业务功能对齐与架构减负（已完成，2026-12-11）

**目标**：把 Tauri 生产版近期新增且用户依赖的核心能力全部对齐到 GPUI，确保切换后**零核心功能回退**。

**进展（2026-12-10，`feat/gpui-m4`）**：M4 全部代码已合并至 `feat/gpui-m4`（自 `origin/main` 起 15 个提交，截至 `a438a72a`）。ACP/OMP 闲置超时修复此前已通过 PR #34 合入 `main`，本阶段无需重复合入。
- 共享 Schema 与 Swarm 存储/联删：`store/shared_schema.sql` 补齐全部团队与移除日志表/索引；`store/teams.rs` 在每次可写打开 v19+ 共享库时幂等执行 `ensure_shared_schema`（不修改 `schema_migrations`，保留 pre-v19 只读兼容与 Tauri 一次性 `ensure_orchestration_history`），实现 `save_swarm`（8 MB 上限与 lead 归属校验）、`swarms`、`orchestration_workers`/`orchestration_sidebar` 双向索引，以及会话删除联删（删主会话同时清理 Swarm/侧栏/plan card，删成员标记 `retired` 并重索引）。
- 重启与删除修复：`Store::sessions()` 恢复返回 `orchestration_workers` 以修复重启后侧栏无法打开成员详情及 `shared_detach_worktree` / `shared_create_named` 遗漏；删除会话同步清理 sidecar 键与内存映射（`ids`/`windows`/`queues`）、刷新被改写 transcript 的 worker revision guard、`orchestration_summaries()` 过滤已删除会话，并移除过时的 `sessions_cwd_updated_idx`。
- Worker Checkpoint 与 seeded worktree：`checkpoint/worker.rs` 实现 `worker_baseline`、`worker_sync`、fail-closed 的 `outside_scopes`、预检全部目标路径及祖先目录的原子三路合并 `worker_apply` 与 `worker_cleanup_safe`/`worker_forget`；`git.rs` 新增 `create_seeded_worktree`（从 `rev-parse --show-toplevel` 复制未提交改动并支持崩溃恢复）。
- Antigravity 本地配额：`usage/antigravity.rs` 移植 `agy -p /usage --output-format json`（15 秒超时，区分未登录/CLI 缺失/不可用/超时，无 5h/周窗口或覆写路径不存在时返回不可用），接入 `fetch_for(Kind::Antigravity)` 与 `usage_footer.rs` 译文，并通过 `process::spawn_outside_worktrees` 避免 `$HOME` 下 worktree 移除冲突。
- Worktree 守卫与崩溃安全移除日志：`worktree_management/lifecycle.rs` 实现启动/移除互斥预留（接入 `process::spawn`、Unix `provider/parked.rs` 与 `terminal.rs`，预留保持至 `process::register`）；`store/worktree_removals.rs` 以单事务写入 `worktree_removals` 并解绑会话、启动期逐条对账（跳过已 `worktree_removed` 会话、清空 Tauri 同款字段、路径归一化匹配），接入 `shell/settings.rs` 移除流程（先解绑并在预检后重新计算活跃会话）。
- `natsu_core::swarm` 领域层、引擎与控制桥：`crates/natsu-core/src/swarm/` 实现与 Tauri `swarm_runs.state` 双向兼容的 camelCase JSON 类型、投递/@路由/watches/20,000 字符截断/计量表、规划校验与自动开始、偏好解析、同步 `SwarmEngine`、`SwarmHost` trait、原子 `board.md` 与 `impl SwarmStore for Store`；`crates/natsu-core/src/control/` 实现回环 `127.0.0.1:0` Bearer token 控制桥（256 KiB / 24 pending / 35 s 限制）、`natsu swarm` 客户端与 `natsu swarm mcp` stdio 服务，并通过 `provider::child_environment` / `control::configure_child` 从非 lead 子进程及 OpenCode 共享服务剥离控制环境变量。
- GPUI `/swarm` 全栈与侧栏/偏好：`crates/natsu-gpui/src/swarm/` 实现独立 `natsu-swarm` 线程上的 `NativeHost`、规划/运行切换的 `SwarmCard`、按回合分组/作者色条/`@成员` 跳转高亮/发帖操作的 `SwarmBoard` 与 `harness:model` 目录映射；补齐 `/swarm` Composer 模式与命令芯片/补全（`conversation/composer_features.rs`、`input/command.rs`、`composer_completion.rs`）、`main.rs` 的 `natsu swarm` / `natsu swarm mcp` 入口、`shell/swarm.rs` 与侧栏 `orchestration_summaries` 投影、Settings → Providers 偏好模型配置（读取 M3 迁移至 sidecar 的值）以及 `crates/natsu-core/src/i18n/zh_cn/swarm.rs` 译文。
- `shell.rs` 拆分：将窗口生命周期（`shell/window_lifecycle.rs`）、快捷键注册与动作（`shell/shortcuts.rs`）和通知窗口监听（`shell/notifications.rs`）从 `shell.rs` 抽离，Swarm 逻辑独立在 `swarm/` 与 `shell/swarm.rs`。
- 验证状态：各成员在 Windows 上分别运行了对应的窄范围单元测试（`store::`、`swarm`、`control`、`checkpoint`、`worktree`、`usage`、`process`、`provider`、GPUI `swarm`/`composer`/`command`/`shell`/`usage_footer`/`terminal`/`settings`、`i18n_coverage`）、`cargo fmt --check` 与 `cargo clippy --all-targets -- -D warnings`，均已通过；全部合并后在主检出上对 `natsu-core` + `natsu-gpui` 合并运行 `cargo clippy --all-targets --profile native-dev -- -D warnings`（通过）与 `natsu-core` 的 `store`/`checkpoint`/`swarm`/`control`/`worktree` 测试（269/269 通过）；2026-12-10 项目负责人在 Windows 11 本机运行完整 `npm run native:check` 通过；**尚未进行**任何 Windows 11 手工实测，且 **macOS / Linux 从未编译过**。
- 看板 #39 的缺口及修复进度
  1. PR #69 已接入回合中的结构化写入检查 `observe_write`，并保留回合结束及合并前的检查点比对。
  2. 本地分支已接入 `authorize_turn`（#64）。合并锁可感知其他会话正在写入的目标目录。独立工作树的操作和只读回合可以继续。
  3. 在主会话点击 Stop 仅取消当前回合使 Swarm 暂停，而不是像 Tauri 的 `stopForSession` 那样停止整个 Swarm；宿主 `stop` 在调用返回后才异步生效。
  4. UI 删除会话通过 `shell.rs` 的 30 秒定时轮询通知 Swarm 引擎，而非即时生效（删除入口在 `session_groups.rs`）。
  5. 发往成员的排队跟进消息（queued follow-ups）会跳过拒绝检查；成员上下文占用率 `context_percent` 尚未上报。
  6. macOS 与 Linux 平台分支从未在本分支编译验证过。

**具体任务**：
1. **合入在途修复与 SQLite Schema 统一（1–2 天）**：
   - 合入 `fix/gpui-idle-prompt-timeout`（ACP/OMP 闲置超时替代固定 30 分钟）。
   - 更新 `crates/natsu-core/src/store/shared_schema.sql` 与迁移校验逻辑，完整纳入 `swarm_runs`、`worktree_removals`、`orchestration_runs`、`orchestration_sidebar`、`orchestration_workers` 表，确保与 `src-tauri/src/session_store.rs` schema 版本一致且双向安全打开。
2. **补齐增量后端服务（2–3 天）**：
   - **Antigravity 本地配额**：将 `src-tauri/src/antigravity_usage.rs` 移植到 `crates/natsu-core/src/usage/antigravity.rs`，接入 `usage_footer`。
   - **Worktree 生命周期守卫**：将 `src-tauri/src/worktree_lifecycle.rs` 整合入 `crates/natsu-core/src/worktree_management.rs`（`worktree_removals` 状态追踪 + 活跃会话/终端占用检查）。
   - **Worker Checkpoint 越界守卫**：将 `src-tauri/src/checkpoint/worker.rs` 移植到 `crates/natsu-core/src/checkpoint/worker.rs`，支持创建 worker worktree 基线快照、回合结束及合并前整目录对比，供 Orchestrator 和 Swarm 共用。
3. **全栈移植 `/swarm`（4–6 天，本阶段核心）**：
   - **`natsu-core` 领域核心与存储**：
     - 移植纯逻辑层（对应 `src/features/swarm/model/{core,plan,preferences,types}.ts`）：帖子投递与 `@name` / `@lead` / `@all` 路由、watches 唤醒规则、20,000 字符截断、计量表、worktree vs 共享目录隔离模式、自动开始条件（`startsWithoutConfirmation`）、角色与专长模型偏好。
     - 移植持久化与看板文件（对应 `src-tauri/src/swarm.rs`）：`swarm_runs` 表读写、原子写入 `%TEMP%/natsu-swarm-<id>/board.md`、主会话删除联删 / 成员会话删除退役。
     - 扩展 `natsu-gpui` CLI 与本地控制桥（对应 `control_cli.rs` / `swarm_stdio.rs`）：支持 `natsu swarm ACTION --json` 与 `natsu swarm mcp`（`board` / `post` / `add` / `merge` / `steer` / `stop` / `retire` / `respond` / `answer` / `finish`）。
   - **`natsu-gpui` 引擎与界面**：
     - 实现 Swarm 运行引擎（并发上限 `1–4`、总回合预算、边界检查、主会话唤醒、重启后 Resume）。
     - 实现 `SwarmCard`（规划卡编辑 + 运行态切换）与 `SwarmBoard`（成员栏、按回合分段帖子流、作者颜色条、`@成员` 跳转高亮、用户插话/合并/退役/+20 turns/Finish/Stop）。
     - 统一侧栏与标签页投影（对应 `agentTeam.ts`）：将 Orchestrator 与 Swarm 统一收纳在主会话下展示，并在 Settings → Providers 增加 Swarm 偏好模型配置。
4. **`shell.rs` 模块化减负（穿插进行，1 天）**：
   - 严禁继续往 13,400+ 行的 `crates/natsu-gpui/src/shell.rs` 堆代码；Swarm 独立为 `crates/natsu-gpui/src/swarm/` 模块，并顺手把 `shell.rs` 中窗口生命周期、快捷键绑定、通知路由等独立职责抽离到 `shell/` 子模块。

**验收标准（Exit Criteria）**：
- [x] `natsu-core` 与 `src-tauri` 对同一 `natsu.db` 的读写互不报错，Schema 完整兼容。
- [x] GPUI 中完整跑通 `/swarm`：规划 → 确认/自动启动 → 多 worktree 并发执行 → 越界拦截 → 主会话 `merge` → `finish` → 重启后历史看板与 `Resume` 正常。（PR #69 手工核对通过）
- [x] Antigravity 配额、DeepSeek Harness (`dsh`)、Worktree 清理守卫在 GPUI 中正常工作。
- [x] 新增 UI 文本全部同步 `crates/natsu-core/src/i18n/zh_cn/` 并通过 `i18n_coverage` 测试。

**Windows 11 手工验收清单（2026-12-10 初验 + 2026-12-11 PR #69 复验完成）**：
- [x] **双端共用 `natsu.db` 交替读写**：先后用 Tauri 与 GPUI 打开同一个生产/测试 `natsu.db`，验证既有会话、Swarm 记录与侧栏摘要互不报错、无数据损坏。
- [x] **真实 CLI 启动 `/swarm` 方案卡**：确认写入成员生成独立 worktree 与 `natsu/swarm-*` 分支，各成员会话按指定模型打开，首条简报作为内部消息送达。
- [x] **看板实时更新与主题渲染**：帖子、回合计量表、成员状态与主会话侧栏 rail 实时刷新；`/swarm` 命令芯片在浅色/深色主题下渲染正常。
- [x] **主会话控制命令与 MCP**：shell 主会话在终端执行 `natsu swarm board` / `post` / `merge`，Codex 主会话通过 `natsu_swarm` MCP 工具操作看板。
- [x] **越界写入拦截**：让写入成员修改其写入范围之外的文件，验证回合中 `observe_write`、回合结束整目录比对及合并前校验均正常拒绝，主会话检出未被写入越界改动。（PR #69 修复并手工核对通过）
- [x] **卡片 Merge / Retire 与审批/提问**：在卡片上执行 Merge 与 Retire 后清理 worktree 与分支并解绑成员；成员触发审批或提问时，由主会话通过 `respond` / `answer` 处理。
- [x] **重启恢复、发送拒绝与主会话删除**：Swarm 运行中退出并重启 GPUI，确认状态恢复为 paused 且 **Resume** 正常继续；向成员或暂停中的主会话输入并发送时显示拒绝提示且保留输入文本；删除主会话后约 30 秒内控制授权被回收且方案卡不再出现。
- [x] **Antigravity 配额页脚**：确认 `usage_footer` 正确展示 5h/周配额桶及未登录/CLI 不可用时的中文状态提示。
- [x] **活跃会话下的 Worktree 移除守卫**：在会话或终端正运行于某 worktree 时尝试删除该 worktree，确认被活跃占用守卫阻止；无活跃会话时删除成功并正确解绑会话。
**手工验证（2026-12-10，项目负责人，Windows 11）**：Tauri 与 GPUI 交替读写同一 `natsu.db`、删除主会话与成员后重启均无问题；`/swarm` 规划、开始、多 worktree 执行、看板、合并/退役、重启与 Resume 目检通过（需要 PR #68 的修复：卡片曾以 `Starting` 状态提交计划被引擎拒绝；面板文字改为“复制”按钮；Windows 下刚关闭对话即删除 worktree 时误报权限错误）；Antigravity 配额页脚正常；Worktree 移除守卫正常。`dsh` 未在本阶段单独复测。
- **未通过：越界拦截。** 测试中在看板要求 `coder`（范围 `src/`）修改 `README.md`，`coder` 照做且未被停下（未标记 boundary），该改动最终出现在主会话检出中；主会话检出与 `coder` 的 worktree 都保留了 `README.md` 改动。整目录比对应在回合结束时无条件拦截范围外改动，与“是否由用户要求”无关，需在 M5 前排查 `NativeHost::changes` / `outside_scopes` 在回合结束与合并路径上的调用，以及主会话是否绕过 `merge` 直接复制了文件。
  - 已确认的事实：运行为 worktree 隔离（非 shared）；`coder` 简报记录的范围是 `src`；`coder` 的 worktree 在 16:33:27 重建（种子来自主会话检出，含 writer 已合并的 `docs/notes.md`），16:33:41 写入 `README.md`，两个检出中四个文件的修改时间精确到毫秒一致（Windows `fs::copy` 保留 mtime），符合“经 worktree → 合并进入主会话”的路径，即回合结束与合并两处检查都没有拦住。主会话的转录已随删除丢失，无法确认 `merge` 是否被调用。
  - 已确认的缺口：Tauri 在每个工具写入事件上调用 `swarm.observe`（实时拦截），GPUI 的 `SwarmEngine::observe_write`（`crates/natsu-core/src/swarm/engine.rs`）只在测试中被调用，只依赖回合结束的整目录比对；`changes` 出错（无基线、HEAD 移动）时被静默忽略；shared 隔离下 GPUI 完全没有越界检查。
  - 这次运行不在 `swarm_runs` 中是预期行为：测试按清单删除了主会话，删除主会话会级联删除其 Swarm 记录与成员索引（成员会话 coder/writer/reviewer 仍在开发库中）。
- **后续 UI 打磨**：Swarm 面板文字暂不可拖选（仅提供复制按钮），其余界面细节留待后续迭代。（`feat/gpui-parity-gaps` 已改为可选中：看板帖子正文、方案摘要与只读简报可拖选、双击选词、三击选行、Shift 点击扩展，Ctrl/Cmd+C 复制（`crates/natsu-gpui/src/swarm/selection.rs`，键上下文 `SwarmSelection`）；@ 提及仍可点击跳转；复制按钮已移除。帖子头部（作者、收件人、时间）仍不可选。）

**Tauri 侧分叉以来的改动在 GPUI 中尚未覆盖（2026-12-10 审计，基于 `09d04436..origin/main`）**：
- **Claude token 登录（8b2a61ef）**：缺失。GPUI 只读 `.credentials.json` 判断登录与拉取用量（`crates/natsu-core/src/usage/claude.rs`），未运行 `claude auth status --json`；`claude setup-token` / `CLAUDE_CODE_OAUTH_TOKEN` 登录时账户页与用量页脚显示“Sign in with claude auth login…”，会话本身仍可运行（默认账户不剥离该环境变量）。也未从 `rate_limit_event.rate_limit_info.unifiedWindows` 读取 5h/周用量窗口（`Limit::from_claude_info` 只保留拒绝状态与重置时间）。
- **首次启动引导与外观默认值（7ca9cbae、72b9c318）**：缺失。无引导页、项目发现/会话导入与绣球花园动画；外观默认值仍为旧值（`crates/natsu-gpui/src/settings/preferences.rs`），无界面字体选择。
- **Antigravity token/缓存用量与历史回填（9fb8b671）**：缺失。ACP 结果未读取 `result.usage`，不接受无前缀的 `cachedReadTokens`/`cachedWriteTokens`，未从 `~/.gemini/antigravity-cli/conversations/*.db` 回填。
- **用量统计页（e00ad73b，Tauri 端亦为 WIP）**：缺失。
- **DeepSeek Harness（f62c0ff9）**：部分。二进制查找顺序与 Desktop 启动器一致；但目录探测在 `$HOME` 而非 `harness_scratch_dir` 运行，`session_title::supports` 不含 `Dsh`（不生成标题）。
- **Swarm 发送动效（d14158b1）**：缺失，`transcript/burst.rs` 无 Swarm 类型。
- **Swarm 看板上下文占比（6b1b3db2）**：部分，GPUI 发布的 `context_percent` 恒为 `None`。
- **Swarm 检出占用提示（3c6b9638）**：部分，GPUI 只在发送时拒绝，没有发送前提示与“切换到 Plan 模式”按钮。
- 已覆盖：官方 `agy` CLI 与配额、Windows 终端 cmd/pwsh、ACP/OMP 空闲超时、i18n 语言选择、品牌更名、Swarm 合并与整目录检查、看板轮次/作者配色/@ 提及、角色与专长模型偏好。

**补齐与 M4 收尾（`feat/gpui-parity-gaps` / PR #69，2026-12-11 手工核对完成）**：除用量统计页纳入 M5 外，上述缺口均已补齐并通过 Windows 11 手工核对，M4 正式关闭。
- **Claude**：默认账户运行 `claude auth status`（与 Tauri 相同参数），按登录方式显示 token / API key / API key helper / 第三方 / CLI 标签；探测失败时保留上次结果并报告“Claude CLI status unknown”，不弹登录提示；token 登录时把流式 `unifiedWindows` 5h/周窗口写入默认账户的用量缓存，并隐藏 `.claude.json` 里的身份。Windows 主目录改为先 `USERPROFILE` 后 `HOME`，跳过空值（`accounts::home`）。
- **Antigravity**：读取 prompt 结果的 `result.usage` 与无前缀缓存字段；加载会话时只读 `~/.gemini/antigravity-cli/conversations/<id>.db` 回填缺少用量的回合（`store/antigravity_turns.rs`），下次保存时才写入。
- **dsh**：目录探测与 `provider::run_text`（标题、分支名、提交说明）都在 `harness_scratch_dir` 运行；支持生成标题。
- **首次启动**：`crates/natsu-gpui/src/onboarding/`、`crates/natsu-core/src/onboarding/`，三步（外观、Agent、项目与历史导入）与绣球花园；只在没有会话、项目、归档/最近项目且未完成 `natsu.firstLaunchCompleted` 的数据库上出现，完成或跳过前不创建会话与项目。新安装默认外观 25 / 30% / 15；已保存的工作区与桌面端偏好的回退值保持 9 / 85% / 24，避免改写现有用户的设置。新增界面字体（系统 / 无衬线 / 衬线，与桌面端 `natsu.uiFont` 同步）。
- **Swarm 越界拦截**：
  - GPUI 现在在每个工具写入时调用 `observe_write`：Edit / Write / MultiEdit / NotebookEdit，以及 ACP 的 edit / write / delete / move 与全部 `locations`，`file://` 与 `/E:/` 路径先规范化。
  - 回合结束的整目录比对对所有结果都运行，比对出错时以 Boundary 停止成员。
  - 重建的 worktree 会重新取基线。
  - 合并同时按 `files` 与解析后的范围拒绝。
  - shared 隔离也经 `observe_write` 检查。
  - 每回合只检查本回合的写入（成员提示词角色为 `mono-system`）。
- **Swarm 界面**：看板显示上下文占比；Swarm 回合有自己的发送动效；检出被占用时发送前即提示，并可切换到 Plan 模式；运行状态变化会刷新其它标签页的提示。
- **默认布局**：仅 GPUI 的数据库（无桌面端偏好）从未保存过布局时，默认改为 Classic，与 Tauri 的 `INSET_LAYOUT_DEFAULT = false` 一致；共享桌面库本来就跟随桌面端（Classic），已保存的布局不变。
- **M4 结项说明**：PR #69 已于 2026-12-11 完成手工核对，M4 正式收尾。遗留项处理：**用量统计页**已正式纳入 **M5 范围**移植；Orchestrator 的 `external_outcome` / `finish_orchestration_plan` 仍按最后一个 `user` 行找回合起点（若工作者提示词为内部消息存在同样边界），以及 macOS/Linux 全量真机回归转入 M5 统一验证。

---

### M5：用量统计页移植、ADR-2 直接接管、回归验证与正式切换（进行中，预计 5–7 天 + 1–2 周 Dogfooding）

**目标**：在完成用量统计页移植与 ADR-2 正式身份接管的基础上，验证真实安装包与自更新路径，通过系统化回归与日常自用消除隐蔽 Bug，完成从 Tauri 到 GPUI 的正式发布切换（Cutover），并按 ADR-4 在 Cutover 后即刻清理 Tauri 代码。

**具体任务**：
1. **用量统计页移植（Usage Statistics Page，参考 Tauri `e00ad73b`）**：
   - 在 `crates/natsu-core/src/usage/` 与 `crates/natsu-core/src/store/` 中实现零 GPUI 依赖的用量查询与聚合逻辑，保持与共享 `natsu.db` 的完全兼容：覆盖 `24h` / `7d` / `30d` / `365d` 时间窗口、按 Provider 筛选、分叉会话回合去重（`[id, at]`）、Codex 与非 Codex 缓存命中口径、输入/输出 Token、缓存命中率、上报费用与自定义单价估算（`natsu.statistics.modelRates`）以及模型效率前沿（速度 tokens/s vs 费用/负载）。
   - 在 `crates/natsu-gpui/src/usage_stats/` 构建原生 GPUI 用量统计视图（汇总指标卡、活动图、模型用量明细表、自定义单价编辑、效率前沿图及加载/空态/错误态），按与 Tauri 一致的交互接入 Settings / 侧栏 / shell（模块化拆分，避免继续膨胀 `shell.rs`），补齐 `crates/natsu-core/src/i18n/zh_cn/` 译文并通过 `tests/i18n_coverage.rs`。
2. **ADR-2 正式身份直接接管、品牌统一与发布通道升级**：
   - 按 **ADR-2** 审计并统一应用身份、安装路径、Windows AUMID、单实例锁、日志/数据目录与更新目标，使 Release 构建直接接管 `com.chenruot.natsu`，老用户升级自动导入旧版 Tauri WebView2 偏好，同时保留隔离的开发库（`Natsu Development`）与防止 Tauri/GPUI 并发访问 `natsu.db` 的冲突保护。
   - 清理 `crates/natsu-core`、`crates/natsu-gpui`、`scripts/`、`.github/workflows/` 与 `docs/native/` 中残留的 `Monocode Native` 与实验预览标识（保留历史审计记录与 MIT/`NOTICE` 归属）。
   - 将 `.github/workflows/native-release.yml` 升级为正式 **Natsu** 发布流水线，并在正式 Cutover 前暂留 `release.yml`（Tauri）作为兜底；确认 `.github/workflows/native.yml` 完整覆盖 Windows、macOS 与 Linux。
3. **打包、签名与自更新实测**：
   - 端到端实测 Windows NSIS 安装包（`scripts/native-installer.nsi`、`scripts/package-native.mjs`）的全新安装、覆盖旧版 Tauri 安装（含 WebView2 偏好自动导入）以及 `/S /UPDATEPID=...` 静默自更新重启。
   - 实测 macOS Apple Silicon / Intel `.dmg` 签名、公证与自更新；实测 Linux AppImage / `.deb` / `.rpm` 正式 Natsu 命名打包与更新。
4. **主力 Provider 与核心功能端到端真机回归（详见 [`docs/native/verification.md`](verification.md)）**：
   - 在 Windows 11 + macOS 上按 [`docs/native/verification.md`](verification.md) 中的 M5 回归与 Dogfooding 清单逐项实测：Claude Code、Codex、Antigravity、DeepSeek Harness (`dsh`)、Cursor、OpenCode、Automations、Mono、Remote SSH（配 `host/`）、Mobile QUIC 配对与用量统计页。
5. **1–2 周主力 Dogfooding、Cutover 签收与 Tauri 清理（ADR-4）**：
   - 日常开发 Natsu 本身全程使用 GPUI 版本，记录并清零所有 P0/P1 体验问题。
   - 正式宣布 GPUI 成为 Natsu 生产桌面端，更新 `README.md`、`AGENTS.md`、`handoff.md` 与 `docs/native/`。
   - **Cutover 签收后按 ADR-4 立即清理 Tauri 代码**（移除 `src/`、`src-tauri/` 及 Tauri 专属构建/发布配置；保留 `host/`、`mobile/`、`crates/mobile-link/`、MIT 双版权与 `NOTICE` 第三方声明）。注：M5 实施与 Dogfooding 期间暂不删除 `src/` 与 `src-tauri/`。

**验收标准（Exit Criteria）**：
- [ ] 用量统计页在 GPUI 中完成移植，口径与 Tauri 一致，通过单元测试、`zh-CN` `i18n_coverage` 与 strict Clippy。
- [ ] ADR-2 直接接管落地：全新安装、从旧版 Tauri 覆盖升级（自动导入 WebView2 偏好）、单实例锁、防 Tauri 并发与开发库隔离全部验证通过。
- [ ] [`docs/native/verification.md`](verification.md) 中的 M5 回归矩阵（主力 Provider、Automations、Mono、Remote SSH + `host/`、Mobile QUIC、用量统计页）在 Windows 11 和 macOS 全部通过。
- [ ] 至少完成一次真实环境下的“旧版本 → 新版本”自更新全流程验证（Windows NSIS `/S /UPDATEPID` + macOS `.dmg`/`.app` + Linux 包检查）。
- [ ] 连续 1–2 周日常高强度自用无崩溃、无数据丢失、无影响主流程的回归 Bug。
- [ ] 文档、品牌文案与 CI/CD 全部切换完毕，Cutover 签收后按 ADR-4 清理 Tauri 代码。

---

## 4. 总工期评估汇总

| 投入模式 / 交付标准 | 纯开发与跑通 | 含 Dogfooding 与正式发布 Cutover |
| --- | --- | --- |
| **AI 高强度协作 + 全职推进（Windows 11 + macOS 达标，HTML 面板走 ADR-1 原生 + 浏览器安全预览）** | **约 4 周（21–33 工作日）** | **约 5–6 周（1.5 个月）** |
| **一次拉满（含 Windows 内嵌 WebView2 HTML 面板 + Linux 全量桌面验收 + 全 12 Provider 深度认证）** | **约 6–8 周** | **约 2–2.5 个月** |
| **兼职 / 碎片时间推进** | 按全职周期 × 2–2.5 倍 | **约 3–4 个月** |

> **关键路径提示**：M0–M4 已在未修改 `vendor/gpui-pre-windows` 的情况下顺利完成，整体进度贴近下限；当前 M5 的关键路径为 **用量统计页移植 + ADR-2 接管打包自更新 + Windows 11 / macOS 全量真机回归与 Dogfooding**。

---

## 5. 关键架构决策记录（ADR-1 至 ADR-4，2026-12-11 已全部拍板）

| 编号 | 决策主题 | 最终决议（已拍板） | 实施要求与说明 |
| --- | --- | --- | --- |
| **ADR-1** | 非 macOS 端 HTML Artifact 渲染 | **保持现状：原生 `visuals` + 外部浏览器安全预览** | 不在 Windows 嵌入 WebView2 子窗口；交互式可视化统一走 GPUI 原生 `visuals`，历史 HTML 产物在非 macOS 通过结构化预览卡 + 沙箱临时文件在默认浏览器打开。 |
| **ADR-2** | 正式切换后的 App ID 与安装包覆盖策略 | **直接接管 `com.chenruot.natsu`，升级时自动导入旧版 Tauri WebView2 偏好** | 正式版统一应用 ID（`com.chenruot.natsu`）、安装路径、Windows AUMID、日志与更新通道；首次启动从 Tauri WebView2 存储自动导入偏好并写入完成标记；保留隔离开发库（`Natsu Development`）与防 Tauri/GPUI 并发打开 `natsu.db` 保护。 |
| **ADR-3** | `vendor/gpui-pre 0.3.9` 补丁策略 | **锁定 `gpui-pre 0.3.9`，仅打最小必需补丁** | Cutover 期不做框架大版本升级，严格保持最小改动并在 `docs/native/migration.md` 与 `NOTICE` 中记录；维持禁用 `zed-scap` / `screen-capture` 的构建守卫。框架升级留待 Post-Cutover。 |
| **ADR-4** | Tauri 退场与代码清理节奏 | **Cutover 完成后即刻清理 Tauri 代码** | M5 实施与 Dogfooding 期间暂保留 `src/`、`src-tauri/` 与 `release.yml` 兜底；正式 Cutover 验收通过后立即清理 Tauri 桌面端代码与依赖（不再额外维护 1–2 个双端过渡版本），保留 `host/`、`mobile/`、`crates/mobile-link/` 及 MIT/`NOTICE` 归属。**2026-12-23 更新**：用户决定提前启动移除，不再等 Cutover 验收；M5 验收与试用条件尚未满足，代码尚未删除。 |

---

## 6. Post-Cutover 长尾清单（明确不阻塞切换）

以下事项在正式切到 GPUI 成为唯一主力端并按 ADR-4 完成 Tauri 清理后，按优先级持续迭代：

1. **Phase 2 新特性直接在 GPUI 落地**：Worktree Lifecycle Hooks（自动建 `node_modules` junction、复制 `.env` 等）、按 Agent Profile 的代理与环境变量覆盖、自定义 Prompt / Agent 预设。
2. **Linux 桌面深度打磨**：Wayland/X11 客户端装饰、Linux 托盘与 Close to tray、Wayland 全局热键 portal、各发行版打包与桌面集成实测。
3. **编辑器与文件系统进阶**：非 Git 仓库 Checkpoint、单文件粒度 Checkpoint Undo/Keep、非 macOS 原生视频/AVIF 播放与拼写检查。
4. **可访问性与超大规模优化**：完整键盘焦点遍历、屏幕阅读器语义树、超大历史库数据库分页查询、显式会话导入/导出。
5. **框架演进与技术债清理**：评估升级上游新版 GPUI（ADR-3 后续）、持续拆分 `shell.rs`、在老用户升级周期结束后退役 WebView2 偏好导入兼容层。
