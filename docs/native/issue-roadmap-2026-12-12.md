# Natsu 协作者反馈路线图

2026-12-21（香港时间）核对 [GitHub 开放 Issue](https://github.com/ChenRuoT/natsu/issues?q=is%3Aissue%20is%3Aopen)。以远端 main `e7c9e5cb` 为准。上次 63 条中 #102–#106、#109、#132、#140–#144、#146 已关闭，新增 #175–#178，当前开放 54 条。[开放 PR](https://github.com/ChenRuoT/natsu/pulls) 共 3 个，#95–#97 均为草稿。[#179](https://github.com/ChenRuoT/natsu/pull/179) 已合并，覆盖用量图表联动与 Swarm 看板交互。

**验收安排。** #43 由项目负责人交给 Amadeus 验收。#44 已由负责人确认通过，#55 已部分实测，可进入验收。下一轮关闭 #44，#55 验收后关闭。[M5 实机清单](verification.md) 保留具体步骤。

## 前一批待决定的 12 条提案

以下是讨论顺序建议，未经确认不开发。部分缺陷修复已经随 #75 合并，讨论范围限于剩余需求。

- **外观** · #51 字体顺序与聊天字号、#62 主题和用量。可读性缺陷已修，主题工具和向 Agent 提供用量数据分开决定。
- **阅读与追问** · #53 选区追问、#59 Markdown、#63 原文回跳、#65 PDF。先定选中文字后送往哪里，以及如何记录来源。
- **Agent 协作** · #56 子会话结束通知、#52 自动化提案、#66 独立作答。确定哪些动作只提示、哪些需要用户批准。
- **数据与权限** · #61 项目记忆、#60 浏览器、#58 外部通知。分别确定哪些内容可进入新会话、哪些会话可连接浏览器、哪些消息可发到外部。

#50 继续暂缓，#64、#57、#74 暂不推进。以下优先级保留风险记录，不代表已批准排期。

| 优先级 | 开放数 | 处理顺序 |
| --- | ---: | --- |
| P0 | 0 | #141–#143 已关闭，保留误删回归步骤 |
| P1 | 6 | #136 已合入 #168，待验证。#77 跟踪 #83、#84 及已合入修复的实机验收，#43 待协作者验收，#44 待关闭 |
| P2 | 20 | 优先复现 #178、#176，再处理 #175、#145、#147。#55、#86、#133、#148 待验收，其余沿用下文安排 |
| P3 | 28 | #177、#130、#135、#139、#149 待讨论，#131、#150 待验收。工作区验收后评审 #90，结合 #92、#93 的草稿 PR 讨论范围 |

## 12 月 21 日 · 新增与验收

- **P2** · [#178](https://github.com/ChenRuoT/natsu/issues/178) 将统计页停在 24 小时视图，跨刷新周期检查加载状态和窗口响应。与 #179 的图表交互分开验收。
- **P2** · [#176](https://github.com/ChenRuoT/natsu/issues/176) 从工作区侧栏切换长短会话，分别记录首次和重复切换到可输入的耗时。
- **P2** · [#175](https://github.com/ChenRuoT/natsu/issues/175) 验证 Codex 文件引用可点击、路径正确，代码块中的示例保留原文。
- **P3** · [#177](https://github.com/ChenRuoT/natsu/issues/177) 讨论延迟显示附件进度，快速添加时无闪烁，慢文件仍有反馈，失败立即提示。
- **已合并，Issue 仍开放** · #86 对应 PR #163，#131 对应 #162，#133 的 None 场景对应 #138，#136 对应 #168，#148 对应 #174，#150 对应 #167。按下文逐项回归。PR #134 也已合并，复核首次发送与重启行为。

以下日期章节保留当时的评审和验收步骤，当前状态以上表为准。

## 12 月 20 日 · P3 移动端提案

- [#150](https://github.com/ChenRuoT/natsu/issues/150) 配对客户端目前只能读取内联可视化的初始选项卡。先讨论按需读取其他选项卡的接口和授权范围。验收时用两个不同数字验证手机和文本客户端都能读到第二页，且不改变桌面选中项。

## 12 月 19 日 · 新增 PR 评审

- **[PR #134](https://github.com/ChenRuoT/natsu/pull/134) 暂缓合并**（`1ca661a7`）。同项目、同工作副本复用未完成的输入框，普通本地会话首次写入时才入库。与 #50 分开处理，跨重启恢复仍暂缓。三平台 GPUI 检查失败。[Windows 日志](https://github.com/ChenRuoT/natsu/actions/runs/50423558755/job/155579495775) 显示 `onboarding/shell_glue.rs` 第 210、312 行均期望 1 条已保存会话，实际为 0。先确定引导完成后是否应立即保存空会话。若沿用延迟写入，测试应核对当前目录、首次发送只落库一次，以及发送前重启仍保留所选项目。复跑三平台检查。
- **[PR #138](https://github.com/ChenRuoT/natsu/pull/138) 建议先做视觉验收**（`e0c02e8b`）。仅 None 跳过纵向渐隐，已有设置也生效。参考渲染和 GPUI 遮罩测试覆盖空会话、已有会话与预览，三平台 GPUI 检查通过。Windows 上对照深浅主题、玻璃背景、底部文字对比度及圆角裁切，确认其他效果仍渐隐。覆盖 #133 的 None 场景，#137 需独立验证。

## 12 月 19 日 · 新增 Issue

12 月 20 日在合并后的代码上复核了下列三项 P0。均待安装版交互验证，破坏性操作只使用可丢弃的测试数据。

### P0 · 误删与丢失修改

1. [#141](https://github.com/ChenRuoT/natsu/issues/141) **先修中文 Mono 误确认。** 从 `vendor/gpui-pre/src/platform.rs` 和 `crates/natsu-gpui/src/modal.rs` 提取按钮转换、取消和默认选择方法做独立 Rust 测试。英文 Cancel 对应取消索引 0、默认索引 1，中文“取消”被归为普通按钮，结果恰好相反。Esc 和遮罩点击共用取消索引，`monos/files.rs` 对索引 1 执行重置或删除。建议显式传递取消与危险操作角色，避免按译文推断。中英文分别验证 Esc、外部点击、双击、Enter、按钮顺序和警示色，取消后逐项检查数据。
2. [#142](https://github.com/ChenRuoT/natsu/issues/142) **合并差异视图丢弃文件。** `diff_view.rs` 的 DiscardFile 经 `review.rs` 直接调用 `scm::discard_file`。未跟踪文件可被直接删除，已跟踪文件的工作区修改会被还原。建议复用 Changes 的确认流程，绑定原路径。分别验证取消后文件和暂存区不变、滚动后不会误删另一文件、暂存仍可直接执行。
3. [#143](https://github.com/ChenRuoT/natsu/issues/143) **笔记删除。** `notes.rs` 点击后直接调用 `delete_note` 并选中剩余首条，连续点击有连删风险。建议确认时锁定笔记 ID，取消后保留最新编辑和待保存状态，双击不能删除相邻笔记。

### P1 · 工作区隔离和运行中任务

- [#136](https://github.com/ChenRuoT/natsu/issues/136) Windows 任务栏分别固定默认和 `--dev-data` 实例。退出后交替启动，验证各自打开正确数据库，再点时聚焦对应实例。
- [#140](https://github.com/ChenRuoT/natsu/issues/140) 防止误点归档直接中止 Agent。经典与专注布局均检查取消后任务继续，批量归档只确认一次。

### P2 · 状态、外观和阅读

- [#132](https://github.com/ChenRuoT/natsu/issues/132) Antigravity 切换至 Helium XHigh 后，流式标题应显示实际模型，覆盖配置失败和后续切换。[#144](https://github.com/ChenRuoT/natsu/issues/144) 用量查询临时失败后按 1、2、4、8、15 分钟退避，成功或手动刷新后重置，退出登录保持 15 分钟。
- [#133](https://github.com/ChenRuoT/natsu/issues/133) 核对聊天背景下半部与玻璃侧栏的衔接，结合 PR #138 验收。[#137](https://github.com/ChenRuoT/natsu/issues/137) 单独比较从高用量提示打开运行任务弹窗前后，侧栏和窗口栏是否变黑。
- [#145](https://github.com/ChenRuoT/natsu/issues/145) 中日文行首避开逗号、句号和闭括号。[#146](https://github.com/ChenRuoT/natsu/issues/146) 检查行内代码后的中日文换行，覆盖 110% 缩放和可点击路径，保留 PR #127 的回归测试。[#147](https://github.com/ChenRuoT/natsu/issues/147) 中文标点结尾的粗体应正确解析，覆盖流式回复、列表、表格和笔记。
- [#148](https://github.com/ChenRuoT/natsu/issues/148) 先修复空间充足时图表标签缺失或重叠。桌面与手机检查热力图和条形图，仪表盘与环形图长名称应在边界内截断。

### P3 · 待负责人确认

- [#130](https://github.com/ChenRuoT/natsu/issues/130) 按文件夹隐藏无 Git 提示，刷新后保持，初始化仓库后正常审查改动。
- [#131](https://github.com/ChenRuoT/natsu/issues/131) 讨论仅剩一个 Agent 时保留 Working，覆盖待批准、零任务与关闭设置。[#135](https://github.com/ChenRuoT/natsu/issues/135) 讨论在项目栏切换到跨项目最近 10 个聊天，与全局置顶分开。
- [#139](https://github.com/ChenRuoT/natsu/issues/139) 先评审独立 Swarm 设置页，保留六项偏好和搜索，再决定整体设置导航。
- [#149](https://github.com/ChenRuoT/natsu/issues/149) 在 #148 修复后评估 `visual_check` 对缺失或重叠标签的警告，避免误报且不阻止发布。

## 12 月 18 日 · 评审记录

以下三个 PR 仍为草稿。#90、#92、#93 分别对应 PR #96、#95、#97，先确认功能范围。Markdown 金额显示、行内代码缩放和编辑器空闲性能已分别通过 [PR #116](https://github.com/ChenRuoT/natsu/pull/116)、[PR #127](https://github.com/ChenRuoT/natsu/pull/127)、[PR #117](https://github.com/ChenRuoT/natsu/pull/117) 合入。表格溢出 #104、滚轮方向 #105 和 Git 索引开销 #102 仍需独立验证。

- **P2 · 先定展示规则** [#121](https://github.com/ChenRuoT/natsu/issues/121) 规划和自动修复时，原始 `<natsu_proposal>` JSON 与卡片重复展示。先确认流式等待提示、失败时如何查看原文、卡片位置及是否覆盖 Orchestrator。验收需跨 GPUI、Tauri 和移动端重开同一会话，检查历史消息。

## 12 月 17 日新增排期建议

以下依据 GitHub 报告排期，尚未在本地复现。关联 PR 供评审，未合入。功能和设计仍待负责人确认。

### P2 · 下一轮原生预览

- **性能** · [#102](https://github.com/ChenRuoT/natsu/issues/102) 减少无变更回合重复构建 Git 索引，验证编辑、删除、切分支和多工作树，保留部分暂存状态。
- **查找** · [#103](https://github.com/ChenRuoT/natsu/issues/103) Inbox 分别用 41 条开放 Issue 和 41 条开放 PR 查找最早一条，翻页失败保留结果并可重试，搜索不触发自动化。[#109](https://github.com/ChenRuoT/natsu/issues/109) 全屏与面板搜索均用 Tab 和 Shift+Tab 双向切换范围，保留查询、焦点和输入法组合状态，接续 #82 验证打开结果。
- **阅读** · [#104](https://github.com/ChenRuoT/natsu/issues/104) 窄窗表格长路径在单元格内换行且可选可打开。[#105](https://github.com/ChenRuoT/natsu/issues/105) 纵向滚轮只滚文档，宽代码块保留横向操作。
- **CLI 数据** · [#106](https://github.com/ChenRuoT/natsu/issues/106) 在 #79 前校正 Claude 压缩后和多次调用时的上下文读数，计费累计独立保留。[#108](https://github.com/ChenRuoT/natsu/issues/108) 在 #78 前核对 Codex 插件 Skills 在设置与输入补全中一致可见，覆盖同名、禁用和配置切换。

### P3 · 待确认的功能与设计

- [#92](https://github.com/ChenRuoT/natsu/issues/92) 与 #53 一起评审 [PR #95](https://github.com/ChenRuoT/natsu/pull/95)，让加入聊天的多段引用在草稿中可辨认、编辑和撤销，发送仍用 Markdown。
- [#93](https://github.com/ChenRuoT/natsu/issues/93) 按补充调查分 CLI 讨论插件、模组和模型提供方配置。[PR #97](https://github.com/ChenRuoT/natsu/pull/97) 仅覆盖 Claude 用户插件查看与启停，单独确认写入范围和生效验证。
- [#110](https://github.com/ChenRuoT/natsu/issues/110) 先明确本地会话附加目录的授权与撤销，保持主工作目录不变，检查 Windows 联接变化及 CLI 无法执行权限限制时的处理。
- [#111](https://github.com/ChenRuoT/natsu/issues/111) 与 #59 一起评审按 Markdown 源文件目录解析图片，跨目录遵守 #110 的授权范围。测试同名图、越界、撤权及加载后滚动位置。
- [#112](https://github.com/ChenRuoT/natsu/issues/112) 与 #61、#63 一起评审确认后保存单条结论并可回跳原文。取消不写入，重试不重复，重启可查，共享目录不串项目记忆。

## 12 月 14–15 日新增排期建议

### P1 · 切换前按 [#77](https://github.com/ChenRuoT/natsu/issues/77) 走完四条 M5 路径

按更正后的正文，#77 只作验收索引。以下按建议处理顺序排列。#81、#82 有 Windows 10 用户报告，#83、#84 来自代码阅读。前两项已合入，四项仍需在 [M5 清单](verification.md) 记录实机结果。

1. [#83](https://github.com/ChenRuoT/natsu/issues/83) 触发真实限额并选择自动继续，重启后不打开该会话，到期只恢复一次。取消后不恢复，多会话错峰。
2. [#84](https://github.com/ChenRuoT/natsu/issues/84) 通知关闭时设置提醒能看出限制。通知和声音开启时到期只提示一次，点击回到会话并清除提醒，静音项目保持安静。

### P2 · 移动端与工作区评审

- [#88](https://github.com/ChenRuoT/natsu/issues/88) 移动端扩大推广前，用配对真机核对审批提示和 Full access 切换权限。按补充评论，先让通知说明需在桌面审批，锁屏隐藏详情。提问与审批分开静音，桌面处理后手机清除等待状态。单次允许、拒绝本次请求、停止整轮及权限提升边界分别确认，暂不扩大授权。
- [#86](https://github.com/ChenRuoT/natsu/issues/86) 工作区验收后讨论常驻布局入口。仅用鼠标就能在 Classic 和 Focused 间往返，双语提示显示快捷键。
- [#89](https://github.com/ChenRuoT/natsu/issues/89) 与 #62 一起评审。先对比标签栏改动前后，确认活动标签、待输入会话和新建入口容易辨认，再决定是否推广到其他视图。检查键盘焦点和禁用态。

### P3 · 工作区扩展与切换后提案

- [#90](https://github.com/ChenRuoT/natsu/issues/90) **工作区地图**参考 [PR #96](https://github.com/ChenRuoT/natsu/pull/96)，待 #48、#49、#73 验收后评审。从 Workspace 选择器预览全仓库的工作树、当前分支及会话，保留空工作树，归档默认折叠且可搜索。预览只读元数据，明确选择后才跳转。验证重启后归档仍可查且保持归档，切换分支不改写历史分支，同路径重建工作树不误关联旧会话。

切换后另分两组讨论。

- **回复工具**先评审 [#85](https://github.com/ChenRuoT/natsu/issues/85) 富文本复制，保留 Markdown 纯文本，验证中文表格粘贴及代码块纯文本复制。再评审 [#87](https://github.com/ChenRuoT/natsu/issues/87) 单条或选区翻译，独立请求并缓存，会话上下文和交接内容保留原文。
- **Skills 与上下文**先评审 [#78](https://github.com/ChenRuoT/natsu/issues/78) 只读展示来源、日期、最近使用、描述大小和同名遮蔽。并行讨论 [#79](https://github.com/ChenRuoT/natsu/issues/79) 上下文分类，区分估算和实测，缺少明细时只显示总量，不打断当前会话。等 #78 落地后再评审 [#80](https://github.com/ChenRuoT/natsu/issues/80)，由 Agent 提议停用或更新，用户逐项批准后由 Natsu 执行。来源未知不更新，内容变更后旧提案失效。

## P1 · 切换前验收

### [#43](https://github.com/ChenRuoT/natsu/issues/43) Windows Codex 登录和旧 Mono 续聊

**已合并，待 Amadeus 验收** · `b947d3b2`、`119cf1e2`、`80cbe7a1`。Tauri 和 GPUI 启动时检查默认及命名账号。只有确认指向同一个文件的旧硬链接才会从 Mono 侧移除。独立凭据不会被覆盖。创建账号目录或同步配置前先拒绝重定向的 Mono 存储目录。既有对话仍保留在私有目录。启动 Mono 时使用文件符号链接指向账号的 `auth.json` 和 `.credentials.json`，并覆盖先启动、后登录的顺序。

参考 [Codex 文件凭据的保存逻辑](https://github.com/openai/codex/blob/main/codex-rs/login/src/auth/storage_file.rs)，在一次性目录里用 Codex CLI 0.177.3 和虚构的离线测试值执行 `login --with-api-key`。旧硬链接可复现拒绝保存。调用实际迁移代码后，普通 CLI 保存、Mono 保存和普通 CLI 再次替换均成功，原文件只有一个硬链接。可按 [M5 检查步骤](verification.md) 重跑登录测试。

另做了一次离线升级实测。用安装的 Codex `app-server` 创建测试线程，在旧版 `legacy` 记录中写入一轮虚构的用户消息和助手回复，关闭进程后调用修复后的 `repair` 和 `prepare`。迁移后原对话文件逐字节相同。再次启动进程并仅按 ID 调用 `thread/resume`，返回原 ID 和这一轮的两条消息。用 `thread/inject_items` 追加的测试内容保存在同一个私有文件里，普通账号目录没有新增会话。未发起模型请求。

Windows 模拟升级已通过，四份测试凭据解除硬链接，私有历史标记保留。下一步用可回滚的旧版数据验证真实 OAuth 登录、旧 Mono 同一线程续聊及重启后历史隔离。另行记录令牌自然刷新，不能用登录成功代替刷新结果。Windows 没有文件符号链接权限且使用文件凭据时，旧硬链接仍会解除，私有 Mono 会提示权限要求。不会复制凭据、修改系统设置或把私有历史迁入普通 Codex。

### [#44](https://github.com/ChenRuoT/natsu/issues/44) 退出、更新和批量删除

**验收通过，待关闭** · `abc324b3`、`7756a4e2`。多选删除统一确认数量，并按打开对话框时的选中项执行。退出和安装更新会提示活动任务及未保存文件，可取消。在已启用托盘且能恢复窗口时，也可选择留在托盘。Windows 先关闭 CLI 标准输入，给进程两秒退出时间。Windows 已实测批量删除、取消退出、托盘恢复和未保存提示。负责人已确认 #44 验证通过。有可用更新时再验证取消安装能保留任务和编辑内容。Windows 系统关机拦截属于另外的产品决策。

## P2 · 资源告警验收与下一批讨论

| Issue | 状态 | 已合并的改动与剩余范围 |
| --- | --- | --- |
| [#55](https://github.com/ChenRuoT/natsu/issues/55) 后台资源告警 | 部分实测，待验收 | `d74a0ae0`、`6b15ed13`、`7756a4e2` 失焦且有任务时继续采样，Windows 同时检查物理内存和系统提交量。运行列表补充空闲 CLI 和终端，Swarm 显示内存。后台通知遵循本机偏好，恢复时撤回。Windows 在已有日志内记录有限的 Rust panic 位置。不自动限流或停止任务。 **待验收** 在独立测试环境确认 Swarm 状态行、后台系统告警及恢复后撤回，核对任务持续运行。 |

### 写入安全与变更记录

暂缓 #64 和 #57。两条都已有部分修复，剩余设计尚未批准。

| Issue | 状态 | 已合并的改动与剩余范围 |
| --- | --- | --- |
| [#64](https://github.com/ChenRuoT/natsu/issues/64) Swarm 边界 | 部分已合并 | `f65e8e8a` 本地回合登记实际工作目录直到最终检查点，合并与其他会话写入互斥。只读成员仍与主会话共享目录，现有检查无法发现所有 shell 写入。强制隔离、用户批准合并、费用预算和撤销待确认。 |
| [#57](https://github.com/ChenRuoT/natsu/issues/57) 单次回复的变更 | 部分已合并 | `478dfb36` 空列表也显示记录失败、非 Git 目录或共享写入归属不全。保留现有归属保护。按回复切换范围待确认。 |

### 大项目、阅读与会话切换

| Issue | 主题 | 下一步讨论 |
| --- | --- | --- |
| [#74](https://github.com/ChenRuoT/natsu/issues/74) | 长期不活跃会话与项目归档建议、大历史量验证 | 暂缓。恢复后先用大历史量测试评估卡顿，再讨论归档阈值和恢复。 |

| Issue | 状态 | 已合并的改动与剩余范围 |
| --- | --- | --- |
| [#51](https://github.com/ChenRuoT/natsu/issues/51) 字体与字号 | 待确认 | 默认回退和地区字形选择与自定义字体顺序、字号一起留待确认，本条只计一次。 |
| [#59](https://github.com/ChenRuoT/natsu/issues/59) Markdown 阅读 | 部分已合并 | `ec646eca` 磁盘刷新时保留仍存在的可见段落及其偏移，段落被改写时尽量就近定位。位置保持已通过 Windows 实测。引用原文、图片和 Obsidian 支持待确认。 |
| [#50](https://github.com/ChenRuoT/natsu/issues/50) 未发送草稿 | 暂缓 | 涉及本地保存隐私。保留现有行为，等待明确保存范围和删除规则。 |

## P3 · 工作区与扩展

### 工作区与阅读

| Issue | 主题 | 下一步讨论 |
| --- | --- | --- |
| [#53](https://github.com/ChenRuoT/natsu/issues/53) | 选区追问与跨 CLI 旁路提问 | 先定义选区、上下文和旁路回复的去向，供文档引用复用。 |
| [#65](https://github.com/ChenRuoT/natsu/issues/65) | PDF 阅读和带页码引用 | 在 #59 的选区引用上增加页码定位。 |
| [#63](https://github.com/ChenRuoT/natsu/issues/63) | 可回溯到原文的笔记 | 先确定 #59、#65 引用来源的定位方式，再设计笔记回跳。 |

### 项目上下文与界面

| Issue | 状态 | 已合并的改动与剩余范围 |
| --- | --- | --- |
| [#61](https://github.com/ChenRuoT/natsu/issues/61) 项目记忆 | 部分已合并 | `58aa76d1`、`6ffb73d8` Mono 记忆主题支持中文，保留路径和 Windows 保留名称检查。项目笔记及可见性规则待确认。 |
| [#62](https://github.com/ChenRuoT/natsu/issues/62) 文字可读性与用量 | 部分已合并 | `301af162` 修正按钮文字透明度、浅色主题丢弃警告及背景遮罩。内置明暗配色有对比度测试。调色器、用量读取和图表待确认。 |

### Agent 协作与外部连接

| Issue | 状态 | 已合并的改动与剩余范围 |
| --- | --- | --- |
| [#56](https://github.com/ChenRuoT/natsu/issues/56) Operator 与子 Agent | 部分已合并 | `264ecac7` 非活动轮次拒绝应用调用，已停止的线程不能重放旧请求。补充 PowerShell 输出用法和 [Codex 联网说明](../agent-access.md)。委派进度与 ACP 子会话待确认。 |
| [#52](https://github.com/ChenRuoT/natsu/issues/52) Agent 提议自动化 | 部分已合并 | `e9ec4f2d` Windows 定时任务定位可用的用户目录，避免意外在进程目录运行。提案、权限和启用流程待确认。 |

| Issue | 主题 | 下一步讨论 |
| --- | --- | --- |
| [#60](https://github.com/ChenRuoT/natsu/issues/60) | 浏览器服务复用与会话授权 | 明确会话授权、撤销和浏览器服务生命周期。 |
| [#58](https://github.com/ChenRuoT/natsu/issues/58) | 外部消息应用通知和 ACP 连接 | 先讨论外发通知的隐私边界，再讨论 ACP 连接。 |
| [#66](https://github.com/ChenRuoT/natsu/issues/66) | Swarm 独立作答与工作流配方 | 先明确 #64 的权限与合并规则，再讨论工作流。 |

## 已关闭 · 不计入开放优先级

### 12 月 20 日 · GPUI 导入与文件打开

两个 PR 各有 26 项检查成功，3 项按工作流跳过。GitHub 已将两条 Issue 标记为完成。以下保留 #77 的实机回归步骤。

1. [#81](https://github.com/ChenRuoT/natsu/issues/81) 已由 [PR #151](https://github.com/ChenRuoT/natsu/pull/151) 合入（`951ab0f0`）。实机复查首启导入识别新版 Codex 历史，区分跳过原因。超过 128 MiB 时重试继续导入，最终各项合计与发现的文件数一致。
2. [#82](https://github.com/ChenRuoT/natsu/issues/82) 已由 [PR #152](https://github.com/ChenRuoT/natsu/pull/152) 合入（`afe76b49`），接续 #54。实机复查时，关闭全部聊天后搜索、打开文件并读到命中行，返回仍保留查询和结果。另测快速打开和文件树。
### 12 月 18 日 · 工作区、Swarm 和原生界面

以下 7 条已随对应 PR 合入 main 并关闭。保留回归检查项，本轮未做实机验收。

- [#48](https://github.com/ChenRuoT/natsu/issues/48)、[#49](https://github.com/ChenRuoT/natsu/issues/49)、[#73](https://github.com/ChenRuoT/natsu/issues/73) · [PR #128](https://github.com/ChenRuoT/natsu/pull/128)（`49729276`）验证跨项目置顶排序、默认新建与智能复用、双击或输入保留预览标签、跨窗口拖动和双屏恢复。关闭独立窗口后会话应回到主窗口。#50 仍暂缓。
- [#119](https://github.com/ChenRuoT/natsu/issues/119) · [PR #124](https://github.com/ChenRuoT/natsu/pull/124)（`cb8858bb`）首轮和恢复时，Working 的列表、溢出计数和完成提示均不重复列出成员，保留独立聊天。
- [#122](https://github.com/ChenRuoT/natsu/issues/122) · [PR #125](https://github.com/ChenRuoT/natsu/pull/125)（`3eab7dfe`）主动查看成员时在主会话旁分屏。切换成员和跨窗口聚焦时保留草稿、审批及其他分屏。
- [#76](https://github.com/ChenRuoT/natsu/issues/76) · [PR #126](https://github.com/ChenRuoT/natsu/pull/126)（`9ea889fe`）Windows 11 开启透明效果后检查深浅主题下工具调用列表两端渐隐，短列表无黑带，回归 macOS。
- [#91](https://github.com/ChenRuoT/natsu/issues/91) · [PR #123](https://github.com/ChenRuoT/natsu/pull/123)（`dadf404c`）验证模型选择器冷启动、重复打开及并发切换 CLI，检查列表跳动与缓存刷新。[PR #94](https://github.com/ChenRuoT/natsu/pull/94) 已关闭，未合并。

### Mono · 12 月 18 日核对

以下 Issue 已关闭，对应 PR 已合入 main。下列回归要点留作后续检查，本轮未做实机验收。

- [#99](https://github.com/ChenRuoT/natsu/issues/99) · [PR #113](https://github.com/ChenRuoT/natsu/pull/113)（`bee77044`）无到期任务时文件应逐字节不变，启用日程时保留未知字段、不支持的条目和其他行的并发修改。
- [#98](https://github.com/ChenRuoT/natsu/issues/98) · [PR #118](https://github.com/ChenRuoT/natsu/pull/118)（`a794af0c`）升级后找回旧记忆和日程，覆盖旧 agents 目录及重复启动，确保只导入一次。与 #81 的 CLI 历史导入分开验收。
- [#100](https://github.com/ChenRuoT/natsu/issues/100) · [PR #114](https://github.com/ChenRuoT/natsu/pull/114)（`dc461e39`）发送失败的 A 可手动重试或丢弃，后续 B 只执行一次，重启不自动重发 A。正常等待保存的消息仍按序处理。
- [#101](https://github.com/ChenRuoT/natsu/issues/101) · [PR #115](https://github.com/ChenRuoT/natsu/pull/115)（`5ca3fdde`）连续切换模型后检查日程和子会话实际启动的模型，显式覆盖优先。与 #91 的选择器性能分开验证。
- [#107](https://github.com/ChenRuoT/natsu/issues/107) · [PR #120](https://github.com/ChenRuoT/natsu/pull/120)（`3fc53cbf`）后台更新 Mono 文档 B 时保留 A 的选区、复制菜单、焦点和滚动位置，A 自身修改或删除仍刷新。

### 早期实机验收

以下条目经 Windows 实机验收和自动化验证后关闭。#54 的布局反馈随后通过原生预览确认，最终提交的搜索相关测试通过 16 项。

| Issue | 状态 | 已合并的改动与剩余范围 |
| --- | --- | --- |
| [#45](https://github.com/ChenRuoT/natsu/issues/45) 设置生效 | 已关闭 | `b45bbffd` 文件标签遵循顶部或聊天旁的选择，Mono 图标栏读取当前设置并兼容旧值。 |
| [#46](https://github.com/ChenRuoT/natsu/issues/46) 回复链接 | 已关闭 | `52bb2565` 按真实目标处理代码样式的链接，悬停可查看地址。修正 Windows 文件 URI、空格与代码属性名误判。 |
| [#47](https://github.com/ChenRuoT/natsu/issues/47) Windows 文本文件 | 已关闭 | `7f57b083`、`6ffb73d8` 原生编辑器保留 UTF-16 LE/BE 的 BOM 和混合换行。推测为 GBK 的文本及远端 UTF-16 只读。修正 BMI 开头的 CSV 和含空格的外部打开路径。 |
| [#54](https://github.com/ChenRuoT/natsu/issues/54) 项目搜索与聊天内查找 | 已关闭 | `9b546117`、`55627963`、`4de10875`、`d51e1295`、`5d96b5cb` 原生、Tauri 和 Host 的 Git 搜索包含未跟踪文件并跳过二进制诊断。原生端补查 UTF-16 和 GBK，按去重总数展开结果，索引或服务端受限、补查文本超过 2 MiB 或无法读取时标明下限。取消时清理 Git 辅助进程。聊天内按 Ctrl+F 或 ⌘F 定位匹配消息，Enter 和 Shift+Enter 循环跳转，Esc 退出。 `0226f173` 将计数和展开按钮居中放到列表下方，独立页和浮层共用。 |

## 历史验证记录（此前批次）

以下检查在 Windows 上使用测试数据运行。安装版交互、真实账号和其他操作系统的验收单列在 [M5 清单](verification.md)。

- `npm run native:check` 通过。原生 Rust 测试通过 1,839 项，跳过 3 项。构建脚本测试通过 24 项，跳过 2 项。两套 Rust 工作区的格式和 Clippy 检查均通过。
- `npm run check:web` 通过。Vitest 通过 5,669 项，跳过 18 项。应用与测试的 TypeScript 类型检查均通过。
- `npm run check:rust` 通过。Tauri 工作区通过 680 项，跳过 1 项。覆盖 #43 的默认及命名账号、无符号链接权限、首次登录、目录重定向和私有文件保留。
- `npm run test:host` 构建及测试通过，105 项通过，16 项跳过。
- `npm run test:browser -- transcript-scroll.spec.ts resource-pressure.spec.ts theme-transparency.spec.ts` 在 Chromium 与 WebKit 合计通过 16 项。这些检查覆盖 Web 前端。GPUI 交互另由原生测试和 M5 清单跟踪。
- 按 M5 命令单独运行 `codex_cli_login_survives_a_legacy_mono_upgrade`，1 项通过。仅使用临时目录和模拟登录值，不访问真实账号。
