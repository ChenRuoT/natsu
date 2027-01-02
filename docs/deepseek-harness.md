# DeepSeek Harness（dsh）接入设计与路线图

> Tauri 桌面版已于 2026 年 12 月移除（最后一版见标签 `tauri-final`）。本文中的 `src/`、`src-tauri/` 路径和相关命令是历史记录；现行实现在 `host/shared/integrations/harness/providers/dsh/` 与 `crates/natsu-core/src/provider/dsh.rs`。

状态：M1、M2 已在 `feat/dsh-harness` 分支实现（2026-12-08），只做 Tauri 桌面版。设计依据是对本机 dsh 0.2.2-rc.2 做的 ACP 探测（见附录 A），以及现有 Antigravity、Devin 两个 ACP 适配器的实现。实现与原设计的出入记在第 9 节。

## 1. 结论

- **可以接**。dsh 自带 `dsh --profile acp`，是标准的 ACP stdio 服务，和 Natsu 现有的 ACP 路线（Antigravity、Devin、Cursor、Grok、Hermes）一致。
- **工作量比 Devin 小**。不需要登录流程、slash 命令、subagents、用户提问、计划面板。特殊处理集中在三处：用 `session/resume` 恢复会话；模型选项的值是 JSON 字符串；工具调用的 `kind` 全是 `other`。
- **主要风险在 dsh 本身**。它还是开发者预览版，README 明确说会有破坏性变更。设计上要把协议解析做成纯函数并配快照测试，并且检查最低版本。
- **时机**：AGENTS.md 规定 Phase 1 冒烟测试通过前不做 Phase 2+ 的功能。新增 provider 不在 Phase 2 清单里，但属于新功能，建议 Phase 1 收尾后再开分支。

## 2. 已验证的 dsh 行为

在隔离的 `DSH_HOME` 下用真实 Key 测过（附录 A）：

| 项目 | 行为 |
|---|---|
| 启动 | `dsh --profile acp`，stdin/stdout 走 NDJSON。stdout 只有 JSON，日志走 stderr。 |
| `initialize` | 协议版本 1。`agentCapabilities.sessionCapabilities` 为 `close`、`list`、`resume`，没有 `loadSession`。`promptCapabilities.image` 取决于当前模型（源码 `supportsAcpImagePrompts`），audio 和 embeddedContext 为 false。`mcpCapabilities.http` 为 true。`authMethods` 为空。 |
| `authenticate` | 空实现，直接返回。 |
| `session/new` | 返回 `sessionId` 和 `configOptions`：`model`（类别 `model`）和 `reasoning_effort`（类别 `thought_level`，取值 off/low/high/max）。 |
| 模型选项 | 值是 JSON 字符串，如 `["deepseek-official","deepseek-v4-flash"]`，按 provider 路由分组。有 Key 时会实时拉取 `api.deepseek.com/models`，选项变多。 |
| `session/prompt` | 流式推 `session/update`，结束返回 `stopReason`（`end_turn` / `cancelled`）。 |
| 更新类型 | `agent_message_chunk`、`agent_thought_chunk`（快照里出现，实测 `high` 档位时没有推出来）、`tool_call`、`tool_call_update`、`usage_update`。 |
| 工具调用 | `title` 是工具名（`read`、`write`、`bash` 等），`kind` 一律是 `other`，`rawInput` 是原始参数，完成内容是带 `<path>`、`<content>` 标签的文本。没有 `locations`，也没有 diff 内容块。 |
| `usage_update` | `{used, size}`，size 为 1,000,000。 |
| `session/resume` | 新进程里恢复同一 sessionId，上下文完整，返回最新的 `configOptions`。 |
| `session/cancel` | 约 5ms 内让进行中的 prompt 返回 `stopReason: "cancelled"`。 |
| 权限请求 | 只有动作超出沙箱（默认 `workspace-write`）时才发 `session/request_permission`，选项固定为 `allow-once`、`reject-once`。在工作区内读写不会询问。 |
| 缺 Key | prompt 返回 JSON-RPC `-32603`，消息含 `no API key for provider route` 和 `DEEPSEEK_API_KEY`。 |
| Key 来源 | 环境变量 `DEEPSEEK_API_KEY`，或 dsh 的 credentials 服务（`dsh web` 的 Models 页面写入 `$DSH_HOME` 下）。 |
| 冷启动 | 源码 + tsx 启动约 4.6 秒。npm 发布版的耗时没测。 |
| 运行时要求 | Node.js 24.9 及以上。 |

## 3. 设计

### 3.1 标识与命名

| 项目 | 取值 | 理由 |
|---|---|---|
| `HarnessId` / `Kind::id()` | `dsh` | 和二进制名一致，`Kind::binary_name()` 的默认分支直接可用。`registry_matches_the_react_harnesses` 测试要求 `register.ts` 里有 `../providers/dsh/`。 |
| 显示名 | `DeepSeek Harness` | 和官方名称一致。不用 "DeepSeek"，因为 `providerNames.ts` 里 `deepseek` 已经表示 OpenCode / Pi 下的上游模型提供方，两者要能区分。 |
| 安装名 | `DeepSeek Harness CLI (dsh)` | 用于"未找到"提示，Rust 和 React 两边的文案由测试保证一致。 |
| 安装命令 | `npm i -g @deepseek-ai/dsh` | 官方 npm 包。dsh 不会被打包进 Natsu 安装包（AGENTS.md §2.4）。 |
| 源码目录 | `src/integrations/harness/providers/dsh/` | |

### 3.2 进程与二进制

- 解析：新增 `harness_resolve_dsh`，从 `PATH` 或用户在设置里配置的路径解析 `dsh`，参数固定为 `["--profile", "acp"]`。参照 `harness_resolve_antigravity` / `antigravity_args()`。
- 可配置路径：把 `dsh` 加进 `ConfigurableBinaryProvider` 和设置页的 binary path 列表。`harness_resolve_configured` 里 `args` 当前只对 antigravity 返回，要改成按 provider 查表。
- Windows：npm 全局安装会得到 `dsh.cmd` 垫片。需要验证 Rust 侧 spawn `.cmd` 是否正常；不行就按 `host/process.ts` 对 codex/claude 的做法，解包成 `node` + JS 入口。这一项列入 M1 的验收。
- GPUI 桌面端在自动发现、设置检查、模型发现和启动时要求 `dsh --version` 成功且版本至少为 0.2.1（按 SemVer，0.2.1-rc.3 低于门槛）。自动发现会跳过不兼容或探测失败的候选。设置中的手动路径优先于 `NATSU_DSH_BINARY`，两者均不回退到其他安装。文件大小或修改时间变化、强制刷新或 30 秒缓存到期后重新探测。

#### 3.2.1 发现本机 dsh

社区教程里的装法（2026-12 调查）：`npm i -g`（最常见）、`npx @deepseek-ai/dsh web`（不留下命令）、官方桌面版（v0.2 起，macOS Apple 芯片与 Windows 64 位，自带运行时）、源码构建。`resolve_dsh()` 按顺序找：

1. 设置里配置的路径（文件名须为 `dsh`）。
2. PATH。Windows 上是继承来的 PATH 加上注册表里的用户和系统 `Path`（每次现读，见下）。
3. Node 包管理器的全局命令目录（`node_global_bin_dirs`）：`NPM_CONFIG_PREFIX` 或 `~/.npmrc` 的 `prefix=`；Windows 上 `%APPDATA%\npm`、`PNPM_HOME`（或 `%LOCALAPPDATA%\pnpm`）、`VOLTA_HOME`（或 `%LOCALAPPDATA%\Volta`）`\bin`、fnm 的 `aliases\default`（`FNM_DIR`、`%APPDATA%\fnm`、`%LOCALAPPDATA%\fnm`）、`NVM_SYMLINK`；macOS/Linux 上对应的 pnpm、volta、fnm 目录和 `~/.npm-global/bin`、`~/.local/bin`、`~/n/bin`；各平台的 `~/.bun/bin`。
4. 官方桌面版自带的启动器（`resolve_dsh_desktop`），用的是桌面版自带的 Electron 运行时，不需要 Node：
   - Windows：先查桌面版命令管理器登记的目录（`HKCU\Software\DeepSeekHarness\Command` 的 `Directory`）和默认安装目录 `%LOCALAPPDATA%\Programs\DeepSeek Harness`，未命中再扫描"应用和功能"（64 位与 `WOW6432Node`）里名为 "DeepSeek Harness" 的安装位置加 `resources\runtime\cli\bin\dsh.cmd`。没在菜单里点过 "Manage dsh Command… → Install" 也能找到。
   - macOS：`/Applications`、`~/Applications` 下的 `DeepSeek Harness.app/Contents/Resources/runtime/cli/bin/dsh`（点过 Install 后还有 `/usr/local/bin/dsh`）。
5. `/opt/homebrew/bin`、`/usr/local/bin`、`/usr/bin`。

桌面版的启动器跑的是普通 CLI 入口（`dsh-desktop-host` 的 `runCli`），`--profile acp` 可用，key 也和 CLI 共用 `~/.dsh`。只装在 WSL 里、只用 npx 的情况找不到，提示里给出安装方式。

**Windows 环境变量现读**：Windows 上没有登录 shell，以前"登录 shell 的环境"就是 Natsu 启动时继承的环境，之后装的 CLI、桌面版改的 PATH、`setx` 设的 key 都要重启 Natsu 才看得到。现在 `login_shell_env` 在 Windows 上每次从注册表读（`HKCU\Environment`，系统 PATH 在前、用户 PATH 在后，`REG_EXPAND_SZ` 展开），几微秒的事，所以不缓存；读不到再退回进程环境。子进程 PATH 里继承来的部分仍排在前面（终端里 fnm/nvm 切换的 node 优先），注册表只补新目录。这对所有 CLI 都生效。

**Key 的软提示**：dsh 不提供登录接口，向导里没有登录按钮。设置页 dsh 的二进制弹窗里，`harness_dsh_key_status` 查环境变量 `DEEPSEEK_API_KEY`、`$DSH_HOME/.credentials.yaml`（`refs:` 下的 `DEEPSEEK_API_KEY`，或 `deepseek-account-platform` 账号登录记录）和 `$DSH_HOME/.env`，只看名字不读值；都没有时显示一条琥珀色提示。项目 `.env` 里的 key 和包装脚本改的 `DSH_HOME` 看不到，所以只提示、不拦。

### 3.3 认证

- **M1：交给 dsh 自己管**。不实现 `authenticate`（dsh 是空实现）。Key 来自用户的 `DEEPSEEK_API_KEY` 环境变量或 dsh 的 credentials 服务。
- 识别缺 Key：在协议层用纯函数 `isDshMissingApiKey(error)` 匹配 `-32603` 加 `DEEPSEEK_API_KEY` 文本，转成可读提示：设置环境变量后重启 Natsu，或运行 `dsh web` 在 Models 页面填 Key。匹配要宽松，因为文案可能随版本变化；匹配不上时原样显示后端错误（i18n 约定：不翻译后端原始错误）。
- **M5（可选）：Natsu 托管 Key**。在设置里存 Key（系统钥匙串），通过 `harness_spawn` 新增的参数注入 `DEEPSEEK_API_KEY`。Rust 侧只允许这一个变量名，不开放任意环境变量。

### 3.4 会话生命周期

照搬 Antigravity 的结构（`antigravity.ts`），差异如下：

| 动作 | 做法 |
|---|---|
| 新建 | `initialize`，然后 `session/new { cwd, mcpServers }`，记下 `sessionId` 和 `configOptions`。 |
| 恢复 | `bindSession` 保存 sessionId。下次发消息时 spawn，然后按能力依次尝试 `session/resume` 和 `session/load`（Antigravity 已有这段逻辑）。dsh 只声明 `resume`。 |
| 恢复失败 | 会话不存在时提示"开一个新的 DeepSeek Harness 对话"。不自动新建，以免悄悄丢掉上下文。 |
| 发送 | `session/prompt`，内容块只发 `text`。附件转成文件路径文本；当 `promptCapabilities.image` 为 true 时才发图片。 |
| 取消 | 通知 `session/cancel`，等 prompt 返回 `cancelled`。 |
| 引导（steer） | `canSteer: false`。ACP 没有回合中追加消息的标准方法。 |
| 停止 / 闲置休眠 | 关闭 stdin、kill 子进程，保留 sessionId，复用注册表的 `HARNESS_IDLE_PARK_MS`。 |
| 遗忘 | kill 子进程，丢弃 sessionId。可选调用 `session/close`。 |
| 压缩上下文 | M1 不支持（不实现 `compactContext`）。 |

### 3.5 模型与设置目录

- 新增 `dshCatalog.ts`：从 `session/new` / `session/resume` 返回的 `configOptions` 生成模型列表，复用 `antigravityProtocol.ts` 的 `readConfigOptions`、`extractModelConfigId`、`modelsFromSessionNew`。
- 模型 ID：Natsu 内部用 `dsh:<route>/<model>`，如 `dsh:deepseek-official/deepseek-v4-flash`，由 dsh 的路由元组 `["route","model"]` 转换而来，避免 ID 里出现引号和逗号。回传时优先使用会话声明的原值；目录未加载时按第一个 `/` 拆开重建元组。显示名用选项的 `name`，分组（`AgentModel.provider`）用 `group`。
- 静态兜底：`models.ts` 里放一个 `dsh:default`（参照 `antigravity:default`），目录没加载前使用。
- 推理强度：`reasoning_effort` 属于 `thought_level` 类别，走现有的模型设置面板。显示文本通过 `settingText` 翻译已知档位。
- 切换：复用 Antigravity 的 `setConfigOption`（只发会话声明过的选项，值不在列表里就不发）。

### 3.6 事件映射

新增纯函数模块 `dshProtocol.ts`，配单元测试。基础事件直接复用 `antigravityProtocol.ts` 的 `eventsFromAcpUpdate`（Devin 已经这样复用）。dsh 特有的部分：

1. **工具分类**：`kind` 是 `other` 时，按 `title` 映射到 Natsu 的工具类别。

   | dsh `title` | Natsu 类别 |
   |---|---|
   | `read` | read |
   | `write`、`edit` | edit |
   | `bash` | execute |
   | `grep`、`glob`、`ls` | search |
   | 其他 | other（原样显示） |

   M1 先覆盖实测见过的 `read`、`write`、`bash`，其余在 M2 按 dsh 的工具清单补全。

2. **文件路径**：从 `rawInput.file_path` 取路径；工具结果中的 `<path>` 标签作为后备。这样 Natsu 的文件链接、改动统计能用上。
3. **结果文本**：剥掉 `<path>`、`<type>`、`<content>` 包装，只显示内容。
4. **上下文用量**：`usage_update` 的 `used/size` 转成 Natsu 的上下文用量事件。dsh 没有 Devin 那种 `_meta` token 明细，只有总量。
5. **思考内容**：`agent_thought_chunk` 走现有思考块。

### 3.7 权限与运行模式

dsh 的模型：沙箱（默认 `workspace-write`）内的动作不询问；越界动作在审批策略为 `ask` 时发权限请求，只给"允许一次 / 拒绝"。

GPUI 和 host 启动 dsh 时显式设置 `DSH_PERMISSION_MODE`，覆盖父进程的默认值。新会话按下表映射。

| Natsu 模式 | dsh 下的行为 |
|---|---|
| `supervised` | 越界动作弹审批。工作区内的编辑不会询问，界面上要明确说明这一点。 |
| `auto-accept-edits` | 同上。 |
| `auto` | 同上。 |
| `full-access` | `danger-full-access`，dsh 审批策略为 `never`。 |
| 只读或计划 | `read-only`，优先于完全访问。 |

前三种使用 `workspace-write`。dsh 在新建时固定权限，ACP 无法切换。恢复会话仍沿用原权限。若原沙箱比当前要求更宽，或恢复时无法确认所需的权限限制，Natsu 会停止发送。更改权限请新建会话。

#### dsh 回合用量（#460）

ACP 的 `usage_update` 只表示上下文占用。GPUI 和 host 在运行 dsh 的机器上，发送前记录 `<DSH_HOME>/sessions/<cwd-key>/<session-id>/session.v4.jsonl.zstd` 的长度，完成后仅解析新增的 zstd 帧。支持环境变量、Windows 启动脚本中的绝对路径常量和默认的 `~/.dsh`。按完整回合汇总 `assistant/message` 的输入、输出、缓存读写和实际模型。速度按各次模型调用从 `block-start` 到 `finish` 的时间计算，忽略短于 250 ms 的调用和调用间隔。日志缺失、截断或格式不兼容时不猜测用量。不会修改 dsh 日志或追溯改写历史记录。

Swarm / Orchestrator 的越界检查（`checkpoint/worker.rs` 对比整个检出）与 provider 无关，对 dsh 同样有效。

### 3.8 文本生成（标题、提交信息、顺带提问）

M2 实现了标题生成：单独起一个 dsh 子进程和会话，`reasoning_effort` 设为 `off`（没有则 `low`），回合结束就关闭，参照 `devinText.ts`。因为 dsh 没有只读模式、工作区内写文件不询问，这个会话在空的临时目录（Rust 命令 `harness_scratch_dir`，即 `%TEMP%/natsu-harness-scratch`）里运行，所有权限请求一律拒绝。模型目录探测也在这个目录里跑。

适配器**不**对外提供 `runTextPrompt`，dsh 也不在 `BTW_HARNESSES` 里：顺带提问（`/btw`）需要读用户项目，而 dsh 无法保证只读。

### 3.9 远程主机、GPUI、手机

| 面 | 做法 | 里程碑 |
|---|---|---|
| Tauri 桌面 | 本设计的主体 | M1–M2 |
| 远程主机 `host/`（已接入） | 在 `host/providers.ts` 注册 send / cancel / stop / bind / approve；`host/child-backend.ts` 加 binary 解析；`host/process.ts` 处理 Windows 垫片 | M3 |
| 手机（已接入） | 只加 provider 图标和筛选项（`providerSvgs.ts`、`SessionFilterMenu.tsx`、`types.ts`，以及重新生成的 `transcript-artwork.json`） | M3 |
| GPUI（已接入） | `Kind::Dsh`，`provider/acp.rs` 接入，`install_name` / `install_command` 和 React 保持一致；`provider/dsh.rs` 放 dsh 专有的部分 | M4 |

## 4. 改动清单（M1，桌面）

以 Devin 接入提交 `fd9d4f79`（60 个文件）为参照，去掉 M1 不需要的用量、账号、技能目录部分。

新增：

- `src/integrations/harness/providers/dsh/dsh.ts`：会话生命周期（约 500 行，以 `antigravity.ts` 为蓝本）
- `src/integrations/harness/providers/dsh/dshProtocol.ts`：纯解析：工具分类、路径提取、结果剥壳、缺 Key 识别、用量
- `src/integrations/harness/providers/dsh/dshProtocol.test.ts`：用附录 A 和 dsh `snapshots/acp/` 里的真实 JSONL 做测试数据
- `src/integrations/harness/providers/dsh/dshCatalog.ts`
- `src/integrations/harness/providers/dsh/dshAdapter.ts`
- `src/integrations/harness/providers/dsh/dshLive.test.ts`：用模拟子进程测完整回合、恢复、取消
- `src/assets/providers/dsh.svg`：使用 DeepSeek 标志前确认其商标使用条款；属于第三方资产时在 `NOTICE` 里注明

修改：

- `src/features/sessions/model/session.ts`：`HarnessId` 加 `dsh`
- `src/features/sessions/model/models.ts`：`dsh:default`、默认模型表、harness 列表
- `src/integrations/harness/core/register.ts`：注册
- `src/integrations/harness/core/availability.ts` / `availabilityState.ts`：安装名、安装命令、可用性检测
- `src/integrations/harness/core/child.ts`：`resolveDshBinary`、`ConfigurableBinaryProvider`
- `src/features/sessions/ui/HarnessIcon.tsx`
- `src/features/settings/model/settings.ts` / `src/features/settings/ui/SettingsView.tsx`：binary path
- `src/features/connections/model/protocol.ts`、`src/features/sessions/model/btw.ts`、`src/features/skills/model/skills.ts`：harness 枚举处补上 `dsh`（以 TypeScript 报错为准）
- `src/shared/i18n/messages/{en,zh-CN}/misc.ts`：新增文案
- `src-tauri/src/harness.rs`：`harness_resolve_dsh`、`dsh_args()`、`harness_resolve_configured` 的参数查表
- `src-tauri/src/lib.rs`：注册命令
- `README.md`、`AGENTS.md`（provider 数量从 11 改为 12，补 dsh 一行）、`docs/providers.md`、`handoff.md`

预计 25–30 个文件，新增 2000–3000 行，其中约一半是测试。

## 5. 测试策略

1. **协议单测（必需）**：`dshProtocol.test.ts` 只喂真实 JSONL（来自附录 A 和 dsh 仓库的 `snapshots/acp/*/stdout.expected.jsonl`），覆盖：工具分类、路径提取、结果剥壳、缺 Key、`usage_update`、取消、权限请求。
2. **适配器测试（必需）**：用模拟子进程跑新建、发送、恢复（含会话不存在）、取消、闲置休眠、权限回复。
3. **真机测试（手动，不进 `npm run check`）**：放在 `dshReal.test.ts`，没有 `DEEPSEEK_API_KEY` 和 `dsh` 时跳过，参照 `antigravityReal.test.ts`。
4. **检查命令**：`npm run check:web`、`npm run check:rust`；M3 加 `npm run test:host`；M4 加 `npm run native:check`。
5. **冒烟**：Windows 11 上 `npm run tauri dev`，用 npm 安装版 `dsh` 走一遍：发现、选模型、读写文件、恢复、取消、缺 Key 提示。

## 6. 路线图

| 里程碑 | 内容 | 验收标准 |
|---|---|---|
| **M0 可行性**（已完成） | ACP 握手、工具调用、恢复、取消的真机探测 | 见第 2 节 |
| **M1 桌面最小可用**（已完成） | 第 4 节清单：发现与解析、新建/发送/取消/恢复、模型和推理强度、工具分类（read/write/bash）、用量、缺 Key 提示、图标、中英文案 | `check:web`、`check:rust` 通过；Windows 冒烟通过；`.cmd` 垫片问题已解决或有明确的绕过办法 |
| **M2 体验补全**（已完成，见第 9 节） | 权限请求与运行模式（3.7）；`runTextPrompt` 生成标题；工具清单补全；模型支持时发图片附件；版本检查与升级提示 | 越界动作能在 Natsu 里审批；`full-access` 自动放行；标题能生成 |
| **M3 远程与手机** | `host/` 接入；手机图标与筛选 | `test:host` 通过；远程主机上能跑一个回合 |
| **M4 GPUI** | `Kind::Dsh`、ACP 接入、文案一致性测试 | `native:check` 通过（已知 Windows 上 GPUI 有 27 个历史失败，以不新增失败为准） |
| **M5 可选** | Natsu 托管 Key；Swarm / Orchestrator 成员；余额显示（DeepSeek 有查询余额的 API，未验证）；上下文压缩（看 dsh 是否提供） | 按需立项 |

依赖与时机：

- M1 开工前：Phase 1 冒烟测试通过；本机升级到当时最新的 dsh 版本，重跑附录 A 的探针，核对第 2 节有无变化。
- 上游 hardbeat920/monocode 有未合并的 PR #1270 "Add DeepSeek provider and refresh app shell UI"。M1 前看一眼它选了哪条路线（直接调 API 还是接 dsh），避免将来同步上游时冲突。只参考 provider 部分，不带它的界面改动。

## 7. 风险

| 风险 | 影响 | 应对 |
|---|---|---|
| dsh 破坏性变更 | 解析失败、恢复失败 | 纯函数解析加快照测试；最低版本检查；每次升级 dsh 重跑探针 |
| `kind` 全是 `other` | 转录区无法正确归类 | 按 `title` 映射，未知工具原样显示 |
| 工作区内编辑不询问 | `supervised` 名不副实 | 界面说明；M2 研究 preset / profile |
| Windows `.cmd` 垫片 | 启动失败 | M1 验收项；必要时解包成 `node` + 入口 |
| Node 24.9+ 要求 | 用户机器上 dsh 装不上或起不来 | 安装提示里写明 Node 版本要求 |
| 冷启动约 4–5 秒 | 首条消息慢 | 闲置休眠而不是每回合重启；npm 版实测后再评估 |
| 缺 Key 文案变化 | 提示失效 | 宽松匹配，匹配不上就显示原始错误 |
| 标志商标 | 合规 | 使用前确认条款，必要时用文字标识 |

## 8. 决策

1. `HarnessId` 用 `dsh`。（2026-12-08 确定）
2. 先只做 Tauri 桌面，远程主机、GPUI、手机往后放。（2026-12-08 确定）
3. `supervised` 在 dsh 下做不到"每次编辑都问"，接受这个差异，在 provider 文档里说明。（2026-12-08 确定）
4. 待定：是否需要 Natsu 托管 Key（M5），还是始终交给 dsh。

## 9. 实现记录（M1、M2）

代码在 `src/integrations/harness/providers/dsh/`：

| 文件 | 内容 |
|---|---|
| `dshProtocol.ts` | 纯解析：工具名到 kind 的映射、结果剥壳、路由元组与模型 ID 互转、模型目录、附件转内容块、缺 Key 与会话丢失识别、最低版本 |
| `dsh.ts` | 会话生命周期（以 `antigravity.ts` 为蓝本，去掉模式切换）：启动、恢复、模型与推理强度、提示、取消、审批 |
| `dshCatalog.ts` | 在临时目录探测模型目录，探测完 `session/close` |
| `dshText.ts` | 标题生成（临时目录、推理关闭、拒绝全部权限） |
| `dshAdapter.ts` | 注册适配器：`canSteer: false`，有 `generateTitle`，无 `runTextPrompt` |

Rust（`src-tauri/src/harness.rs`）：`harness_resolve_dsh`、`dsh_args()`（`--profile acp`）、`provider_launch_args()`、`harness_spawn` 里校验 dsh 的启动参数、配置路径白名单、`resolve_dsh()`（PATH 优先，再找 npm 全局目录）、从登录 shell 转发 `DEEPSEEK_API_KEY`、Unix 孤儿进程识别、`harness_scratch_dir`。

与原设计的出入：

- **启动超时**：`initialize` 放宽到 60 秒。npm 安装的 0.2.1-rc.3 首次启动实测 14.6 秒。
- **审批卡片**：dsh 的权限请求只带 `toolCallId`，卡片的标题、类型和预览取自之前流式推来的同一个工具调用。
- **版本检查**：没有接入"有新版本"通知（那套 UI 需要 CLI 自带更新命令，dsh 没有），改为设置页低版本提示。
- **模型目录**：除了单独探测，每次会话新建、恢复和切换选项后也会用返回的 `configOptions` 刷新目录。
- **子进程 PATH 去重**：Windows 上 `gui_search_path_from` 把登录 shell 的 PATH 和继承来的 PATH 拼在一起，两份基本相同，实测拼出 12034 个字符。cmd.exe 在 PATH 超过约 8 KB 后找不到命令，npm 的 `dsh.cmd` 里那句 `node` 因此报"不是内部或外部命令"（退出码 9009）。现在拼接后按目录去重（Windows 上不分大小写、忽略末尾斜杠），只留第一次出现的那份，查找结果不变，实测降到 3628 个字符。这个修复对所有走 npm `.cmd` 包装的 CLI 都有效。
- **发现与 Windows 环境**：按 §3.2.1 补了包管理器目录、官方桌面版的启动器、Windows 上注册表现读 PATH 和 key、设置页的 key 软提示，以及 Unix 孤儿进程对桌面版命令行（`@deepseek-ai/dsh-desktop-host`）的识别。
- **图标**：先用中性的 "D" 字形占位；M4 起换成 Hugeicons 的 DeepSeek 鲸鱼标（`src/assets/providers/dsh.svg`，描边、可着色，Hugeicons 的许可已列在 NOTICE）。官方矢量图（platform.deepseek.com 的 icon）拒绝自动化请求，没能取到；拿到后直接覆盖 `src/assets/providers/dsh.svg`、`crates/natsu-gpui/assets/dsh.svg` 并重新生成手机端图标。

验证：

- 单元与适配器测试：`dshProtocol.test.ts`、`dshLive.test.ts`，29 项。
- 真机：`dshReal.test.ts`（`DSH_REAL=1`，需要 `DSH_ENTRY` 和 `DEEPSEEK_API_KEY`），在 Windows 11 上用 npm 安装的 dsh 0.2.1-rc.3 跑通目录探测、读写文件、跨进程恢复、取消、标题生成 5 项。
- Rust 侧：从 `harness.rs` 用 `prepare_child` 拉起 `dsh.cmd`（npm 包装），能收到 `initialize` 的响应（为排查 PATH 问题临时加的测试，验证后已删除）。
- 尚未做：在 `npm run tauri dev` 的界面里手动走一遍（发现、选模型、审批卡片、缺 Key 提示）。

## 附录 A：探针复现

探针脚本不在仓库里，下面是要点，便于 dsh 升级后重跑：

- 启动：`DSH_HOME=<临时目录> DEEPSEEK_API_KEY=<key> dsh --profile acp`（源码环境下为 `node --import tsx/esm apps/cli/src/bin.ts --profile acp`，工作目录为 dsh 仓库）。用临时 `DSH_HOME`，避免读写真实配置。
- 场景 1：`initialize` → `session/new` → prompt "读 hello.txt，再创建内容为 done 的 out.txt"。期望两个 `tool_call`（read、write），`stopReason: end_turn`，文件确实写入。
- 场景 2：新进程 `initialize` → `session/resume` → 不用工具回答"之前创建了什么文件"。期望模型记得。
- 场景 3：发长任务，3 秒后 `session/cancel`。期望 `stopReason: cancelled`。
- 不发 Key 时的 prompt：期望 `-32603` 且消息含 `DEEPSEEK_API_KEY`。
- 2026-12-07 在 dsh 0.2.2-rc.2（Windows 11、Node 24.19.0）上全部符合期望，总消耗约 2 万 token。

## 10. 实现记录（M3、M4）

- **远程主机**：`dsh` 进了 `REMOTE_PROVIDERS`、`host/providers.ts`、`host/server.ts`（二进制与模型发现）、`host/process.ts`、`host/child-backend.ts`（解析结果带 `--profile acp`）。`host/providers.test.ts` 要求每个本地 harness 都是远程 provider，漏掉会让三个 `host` CI 任务失败。
- **手机**：`Harness` 类型、筛选菜单名字、`providerSvgs.ts`（单色，随主题着色）和 iOS 原生转写用的 `transcript-artwork.json`。
- **GPUI**：`Kind::Dsh`（`provider/kind.rs`），生命周期仍走共享的 `provider/acp.rs`；dsh 与 Antigravity 共用 `agy_dialect`（`session/resume` → `session/load`、配置项、`stopReason`），审批规则和 Devin 一致（只有 `full-access` 自动放行，不提供"总是允许"）。专有部分在 `provider/dsh.rs`：路由元组与 `route/model` 键互转、工具名到类型的映射与结果解包、缺 Key 提示、`session is not resumable`、按能力决定图片内联还是给路径，以及 PATH 之外的发现（npm / pnpm / Volta / fnm / nvm / bun 全局目录，桌面版启动器）。
- **GPUI 与 Tauri 的差别**：GPUI 不读 Windows 注册表（桌面版的 `HKCU\Software\DeepSeekHarness\Command` 与卸载项），只查默认安装目录 `%LOCALAPPDATA%\Programs\DeepSeek Harness`；不向 dsh 传 MCP 服务器（和 TS 适配器一致）；没有设置页的 key 软提示；没有 `/btw` 和 Mono。
- **验证**：`natsu-core` 682 项通过（含新增的 5 项 ACP 与 6 项 `dsh.rs`）。