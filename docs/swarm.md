# Natsu Swarm

Swarm 是与 Orchestrator 并列的独立功能：一组 CLI Agent 围绕一个目标，在共享看板上互相交流、各自决定怎么做。Orchestrator 是"主会话派任务、验收结果"的树；Swarm 是"成员之间直接对话"的网。两者共用方案回合、工作区和侧栏投影，引擎、状态、存储、控制命令和卡片各自独立。

## 设计原则：宿主只管边界

设计参照 *Freehand*（arXiv 2612.02442）的思路：宿主只守边界，把其余决定留给模型；给模型一个通用原语而不是一套流程；记忆放在文件里；用计量表代替规则；提示词描述运行时，不规定工作流。

| Natsu 决定的（边界） | 留给 Agent 的 |
| --- | --- |
| 每个文件只有一个写入者；写入成员各有独立 worktree，只读成员读主会话的检出 | 怎样分工、谁关注谁、何时追加或退役成员 |
| 只有主会话能合并，且只合并进自己的检出 | 结果是否足够好、何时合并、何时结束 |
| 同时运行的成员数（1–4）和总回合预算（成员回合加主会话唤醒），由用户在卡片上设定；自动开始时用方案默认值 | 每个成员如何完成自己的部分、何时向谁提问 |
| 越界写入会停下该成员，越界的改动不会被合并（见下文“边界怎样检查”） | 遇到越界后如何修正 |

## 一个原语：帖子

- **成员每回合的最终回复就是它的帖子。** 帖子里的 `@name` 把它投递给对应成员，`@lead` 给主会话，`@all` 给所有人；关注（watches）作者的成员无论是否被点名都会收到。没有点名任何人的帖子不唤醒任何人：关注者在下一回合读到它，主会话在 Swarm 安静时读到。
- **送达即唤醒。** 一条点名了人、且不是 quiet 的帖子送达某个空闲成员，它就获得一个回合。这就是成员调度的全部规则。只是"关注"而没被点名时，作者点名了别人的帖子会唤醒关注者，谁都没点名的帖子（比如"没有未完事项"这类收尾）不会。合并守卫也只等关注者看过作者最新一条会唤醒人的帖子。被 Natsu 或主会话停下的成员，只有主会话或用户点名它的帖子能唤醒它；发给 `@all` 的帖子不算。
- **quiet 帖子**只投递、不唤醒，成员在下一回合读到。方案里 `wake: false` 的成员，它的首条简报就是 quiet 帖子：它等到有帖子送达才开始。
- **主会话被唤醒的三种情况**：有帖子 @lead；Natsu 有事要报告（成员越界或失败被停下、成员等待审批或回答、预算用完）；Swarm 安静下来且有主会话没看过的帖子。每个事件只报告一次。

## 记忆是文件，计量表代替规则

- **看板文件** `board.md`：完整的看板（成员名册、每条帖子全文），写在系统临时目录 `natsu-swarm-<id>/` 下，原子替换。成员用自己的工具读或搜索它；回合提示里只放新帖子，超长帖子截断并指向看板文件。
- **一条帖子最多 20,000 字符。** 更长的回复保留开头和结尾、去掉中段，并在截断处写明省略了多少字符，读的人能分清"短帖子"和"被截短的帖子"；`@name` 仍从完整回复里识别。成员的运行时说明里写明这个上限。
- **计量表**：每个回合都以一行状态开头，例如 `[swarm] turn 12/40 · running: parser · stopped: docs · board #31 · 18m`。成员和主会话据此自行判断节奏，Natsu 不规定何时该停。

## 从请求到结束

1. 在本地 Git 项目的会话里选 Swarm，或输入 `/swarm <目标>`。主会话做一次只读的方案回合，产出成员表：名字、角色、首条简报、CLI 与模型、写入范围、关注谁、是否立即开始。用户可在 **Settings → Providers → Swarm 偏好模型**（`localStorage` 键 `natsu.swarm.modelPreferences`）配置偏好模型：上层为默认角色（决策 `decide`、调查 `investigate`、执行 `execute`），下层为按领域覆盖（前端开发 `frontend`、后端开发 `backend`、文本与文档 `text`，任务匹配时优先于执行偏好）；规划时将当前可用项快照进方案卡并通过 `<user_model_preferences>` 提示给主会话，仅作引导不强制。
2. 方案卡里可以改每个成员的模型、角色和简报，并设定"同时运行"和"回合预算"。点击 **Start swarm** 后才会执行。
   - **自动开始**：成员继承主会话的权限模式。方案就绪那一刻主会话若处于 **Full access**，或处于 **Auto** 且是 worktree 模式，Swarm 不经确认直接开始，用方案里的成员和默认上限（同时 3 个、40 回合）。卡片注明"Started without confirmation"，页脚显示"Started automatically"，Stop 照常可用。**Supervised**、**Auto-accept edits**，以及共享目录模式下的 Auto，仍需点击确认。方案无效、被中断，或自动开始失败（失败原因显示在卡片上）时，卡片保持待确认。
3. 运行中卡片显示看板：左边是成员（状态、模型、写入范围、关注关系、停止原因），右边是帖子（按成员筛选、长帖折叠）。帖子按**回合**分段：主会话或用户在成员发言之后再次发言时开启新一回合，成员的回复和成员之间的交流都归在这一回合里。每位作者有固定的颜色（成员名与帖子左侧色条一致，颜色只是名字之外的辅助线索）。帖子正文和收件人里的 `@成员` 是蓝色链接，点击跳到对方的下一条帖子（通常就是回复），没有则跳到它最近的一条，并短暂高亮；成员还没发过帖子时只显示蓝色、不可点击。用户可以向主会话、所有人或某个成员发帖，对成员执行合并或退役，追加回合（**+20 turns**），**Finish** 或 **Stop**。**View members** 把成员会话作为标签页打开。
4. 结束与继续：所有成员都不在回合中，且每个写入成员的检出都已合并或没有改动，`finish` 才会成功。**Stop** 会停下所有成员，删除没有改动的检出，保留有改动的。已结束（`finished`）或已停止（`stopped`）的 Swarm 可以直接通过卡片上的 **Continue**（或展开看板后的底部输入框）继续：Natsu 会重新授予主会话控制权限、自动在剩余预算不足 20 回合时补足 20 回合、保留既有成员与看板历史，并以用户发帖开启新一轮。

暂停（保存失败、主会话回合中断、应用重启）后，卡片上的 **Resume** 让被中断的成员带着提示继续它原来的会话和检出。

## Git 仓库与共享目录

开始前（方案回合之前，以及点击 Start 时各一次）Natsu 检测项目目录能不能建 worktree：必须在 Git 工作树里，并且已有提交（`HEAD` 存在）。

- **能建（worktree 模式）**：照常为每个写入成员建独立 worktree，起点是主会话当前的工作状态；改动由主会话合并后才进入项目。
  - **各检出互不可见。** 成员的检出里没有其他成员未合并的改动，所以成员在自己检出里跑过的检查，说明不了几份改动放在一起是否成立。所有成员的成果只有在主会话合并之后，才第一次同时出现在主会话的检出里；只读成员就在这个检出里工作。
  - Natsu 只陈述这个事实，不规定流程：主会话和成员的运行时说明都写明它，`merge` 的结果用 `note` 说明主会话的检出现在包含什么、哪些成员的检出建于这次合并之前因而不含它。合并后要不要再检查、由谁检查，仍由主会话决定。
  - 依据是 arXiv 2612.04274：各分支分别通过局部检查、合并后却违反跨分支约束，是并行交接里只有检查合并后的整体才能发现的失败。
- **不能建（共享目录模式）**：写入成员直接写主会话的目录，每人仍只能写自己的文件范围，越界写入照样会停下该成员。代价是改动即时落地：没有先审后合，`merge` 只返回说明（没有可合并的东西），合并守卫不适用，停止或退役时也没有可保留的未合并改动。`finish` 只要求没有成员在回合中。方案卡、看板计量行和主会话、成员的运行时说明都会标明这一模式。

只读成员在两种模式下都直接读主会话的目录。

### 边界怎样检查

这些检查是协作式的护栏，不是沙箱：成员与 Natsu 以同一个系统用户运行。

- **回合中**：成员的 CLI 报告一次结构化写入（编辑、写文件工具）时，Natsu 立即对照它的写入范围，越界就停下这个回合。shell 命令的写入不会被报告。
- **回合结束时（worktree 模式）**：写入成员的检出只属于它自己，所以 Natsu 把检出与它开始时的状态整体比较，不管改动来自哪个工具或 shell 命令。范围之外有改动，成员的回复照常发帖，但成员被标为越界停下，并报告给主会话。
- **合并时（worktree 模式）**：再比较一次，只要检出里还有范围之外的改动就拒绝合并，什么都不写入主会话的检出。主会话的检出里同一文件若已被改过，也拒绝。
- **共享目录模式和只读成员**没有自己的检出，只有“回合中”这一项检查；shell 写入不会被发现。需要先审后合时，请在有提交的 Git 仓库里运行 Swarm。

## 主会话的动作

主会话通过 `natsu swarm ACTION --json '{...}'` 行动；Codex 主会话通过 MCP 服务 `natsu_swarm` 的 `swarm` 工具（`natsu swarm mcp`）。两者共用解析、请求编号和本地授权，每个请求编号至多生效一次。Windows 上提示词给出的是正斜杠路径（Git Bash 会吃掉反斜杠）；桌面应用不是控制台程序，从 PowerShell 直接运行时没有输出，需要把调用接到 `Out-String`。

| 动作 | 作用 |
| --- | --- |
| `board` | 成员（状态、检出、`contextPercent` 上下文占用、待审批或待回答）、指定编号之后的帖子、可用的 CLI/模型，以及用户配置的偏好模型快照 `preferences` |
| `post` | 以主会话身份发帖；`quiet: true` 不唤醒 |
| `add` | 追加成员（支持可选 `modelSettings`）；写入范围不能与现有成员重叠，`[]` 为只读 |
| `scope` | 调整空闲且无未合并改动成员的写入范围（支持写入者与只读之间切换），新范围不得与其他活跃成员重叠 |
| `merge` | （worktree 模式）把成员的检出合并进主会话的检出，并自动回收其他空闲且无改动的写入成员旧检出（使其下一回合基于最新主检出创建）。检出里有写入范围之外的改动时拒绝。若有关注它的成员在它最新帖子之后还没完成过回合，也拒绝，除非 `force: true`。成功时 `note` 说明哪些成员的检出不含这次合并 |
| `steer` / `stop` | 回合中改变方向 / 结束当前回合 |
| `retire` | 退役成员，未合并的改动留在它的检出里 |
| `respond` / `answer` | 代成员处理审批和提问；成员从不直接询问用户 |
| `finish` | 结束 Swarm |

## 源码与验证（已移除的 Tauri 版）

Tauri 桌面版已于 2026 年 12 月移除，以下链接指向标签 `tauri-final`，供对照行为。现行实现见 [GPUI 原生实现](#gpui-原生实现)。

- 核心是纯函数：[core.ts](https://github.com/ChenRuoT/natsu/blob/tauri-final/src/features/swarm/model/core.ts)（投递、唤醒、调度、计量表、提示词、看板文件）、[plan.ts](https://github.com/ChenRuoT/natsu/blob/tauri-final/src/features/swarm/model/plan.ts)（方案校验与提示词）、[preferences.ts](https://github.com/ChenRuoT/natsu/blob/tauri-final/src/features/swarm/model/preferences.ts)（角色偏好模型存储与快照解析）、[types.ts](https://github.com/ChenRuoT/natsu/blob/tauri-final/src/features/swarm/model/types.ts)。
- 引擎 [engine.ts](https://github.com/ChenRuoT/natsu/blob/tauri-final/src/features/swarm/model/engine.ts)：回合循环、边界检查、主会话唤醒、控制动作、持久化；[team.ts](https://github.com/ChenRuoT/natsu/blob/tauri-final/src/features/swarm/model/team.ts) 把 Swarm 投影成侧栏和标签页共用的 `AgentTeam`。
- 界面：[SwarmCard.tsx](https://github.com/ChenRuoT/natsu/blob/tauri-final/src/features/swarm/ui/SwarmCard.tsx)（方案编辑与运行卡）和 [SwarmBoard.tsx](https://github.com/ChenRuoT/natsu/blob/tauri-final/src/features/swarm/ui/SwarmBoard.tsx)（看板）。
- Rust：[swarm.rs](https://github.com/ChenRuoT/natsu/blob/tauri-final/src-tauri/src/swarm.rs)（`swarm_runs` 表、侧栏索引、看板文件；删除主会话时一并删除，删除成员会话时将其退役）、[control_cli.rs](https://github.com/ChenRuoT/natsu/blob/tauri-final/src-tauri/src/control_cli.rs)（`swarm` 模式）、[swarm_stdio.rs](https://github.com/ChenRuoT/natsu/blob/tauri-final/src-tauri/src/control_cli/swarm_stdio.rs)（MCP）。`swarm` 命名空间复用主会话的控制授权。
- 测试：core/plan/engine 单元测试（模拟宿主与存储，覆盖投递、调度、越界停止、回合结束时的检出检查、合并守卫、请求幂等和保存失败暂停）；Rust 的 [checkpoint/worker.rs](https://github.com/ChenRuoT/natsu/blob/tauri-final/src-tauri/src/checkpoint/worker.rs) 测试覆盖检出比较与合并；[浏览器测试](https://github.com/ChenRuoT/natsu/blob/tauri-final/tests/browser/swarm-board.spec.ts) 覆盖窄屏发帖、筛选、折叠、追加回合、宽窄布局和方案编辑。
- [真实模型测试](https://github.com/ChenRuoT/natsu/blob/tauri-final/scripts/swarm-live/swarm.live.ts) 用生产 `SwarmEngine`、真实 CLI 成员、脚本化主会话和临时 Git 项目跑一轮：两位作者按[规格](https://github.com/ChenRuoT/natsu/blob/tauri-final/scripts/swarm-live/fixture.ts)并行实现，一位只读 verifier 关注两者并对照规格检查，通过后主会话合并并结束，最后用成员看不到的检查项评估结果。它不在常规测试中运行，见该目录的 README。

界面说明见 [Swarm 界面设计](swarm-design.md)。

## GPUI 原生实现

GPUI 原生端（`feat/gpui-m4`）采用与 Tauri 相同的 `swarm_runs.state` JSON 格式与看板协议，将领域逻辑和宿主控制下沉到 `natsu-core`，界面与运行线程放在 `natsu-gpui`：

- 领域核心与引擎：[swarm.rs](../crates/natsu-core/src/swarm.rs) 与 `crates/natsu-core/src/swarm/`（`types.rs`、`rules.rs`、`plan.rs`、`preferences.rs`、`paths.rs`、`host.rs`、`engine.rs`）：Tauri 双向兼容的 JSON 结构、投递/路由/计量表、规划校验与自动开始、偏好解析、同步 `SwarmEngine` 与 `SwarmHost` trait、原子写入 `board.md`。
- 存储与检出边界：[store/teams.rs](../crates/natsu-core/src/store/teams.rs)（配合 `store/shared_schema.sql`、`store/shared.rs`，负责共享 `natsu.db` 幂等建表、`swarm_runs` 持久化、`orchestration_workers`/`orchestration_sidebar` 索引及删除联删）与 [checkpoint/worker.rs](../crates/natsu-core/src/checkpoint/worker.rs)（配合 `git.rs` `create_seeded_worktree`，负责基线快照、整目录越界检查与原子三路合并）。
- 本地控制桥与 CLI/MCP：[control.rs](../crates/natsu-core/src/control.rs) 与 `crates/natsu-core/src/control/`（`server.rs`、`client.rs`、`mcp.rs`）：回环 `127.0.0.1:0` Bearer token 控制桥、`natsu swarm` 客户端、`natsu swarm mcp` stdio 服务，以及通过 `provider::child_environment` / `control::configure_child` 剥离非主会话子进程的控制环境变量。
- GPUI 宿主与界面：[swarm.rs](../crates/natsu-gpui/src/swarm.rs) 与 `crates/natsu-gpui/src/swarm/`（`host.rs` 独立 `natsu-swarm` 线程上的 `NativeHost`、`card.rs` `SwarmCard`、`board.rs` `SwarmBoard`、`catalog.rs` 目录映射），接入 `shell/swarm.rs`、`conversation/composer_features.rs`、`conversation.rs`、`input/command.rs`、`composer_completion.rs`、`settings/pages/providers.rs`、`main.rs`，中文译文见 [zh_cn/swarm.rs](../crates/natsu-core/src/i18n/zh_cn/swarm.rs)。
- 原生版通过 `observe_write` 检查已报告的工具写入。本地回合使用持久化会话 ID 和实际工作目录登记，直到最后一次检查点采集结束。有其他会话正在向目标目录写入时，合并会被拒绝。合并期间也会拒绝在同一目录开始新的写入回合。此检查不涵盖外部编辑器或终端直接写入。
- 当前状态：Windows 上完整 `native:check` 已通过，尚未完成 macOS/Linux 编译与手工实测；已知缺口包括主会话 Stop 仅暂停而非停止 Swarm、UI 删会话 30 秒轮询同步、成员排队跟进跳过拒绝检查以及未上报 `context_percent`（详见 [GPUI 迁移路线图](native/gpui-migration-roadmap.md)）。

## 偏好模型演进备忘（备选方案 C）

当前采用 **方案 A**（默认角色 3 项 `decide / investigate / execute` + 预置领域覆盖 3 项 `frontend / backend / text`）。保留 **方案 C** 作为后续演进备选：

- **方案 C（基础 3 项 + 带一键快捷标签的纯自定义规则列表）**：保留 `decide / investigate / execute` 作为默认角色，下方改为可增删的自由规则列表（`{ label / match, harness, model, modelSettings? }`），初始为空并提供一键快捷标签（如 `+ 前端开发`、`+ 后端开发`、`+ 文本与文档`）与 `+ 自定义`（如测试、Rust、SQL、脚本）。
- **适用时机**：当用户需要超出前后端/文本的长尾领域路由，或希望默认设置面板保持极简紧凑时，可在保持 `natsu.swarm.modelPreferences` 向后兼容的前提下平滑迁移到方案 C。
