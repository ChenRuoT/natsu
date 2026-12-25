# Swarm 界面设计

适用范围：本地 Tauri 会话里的 Swarm 卡片（方案与运行两种状态）。尺寸使用 CSS 像素。

![Swarm 看板与方案卡](swarm-preview/card.png)

## 沿用的项目语言

卡片直接沿用 [Orchestrator 方案卡](https://github.com/ChenRuoT/natsu/blob/tauri-final/src/features/orchestration/ui/OrchestrationPreview.tsx) 的外框、标题区和页脚：`rounded-xl` 低对比边框与 `bg-content/3` 底色，32 px 图标槽，13 px 标题，11 px 辅助信息，行间 `border-stroke` 细线；主按钮用实心 `bg-content`，次按钮用淡化文字加悬停底色。成员的模型选择和简报编辑直接复用该卡片的 `AssignmentModel` 与 `InstructionsField`，页脚的单选组沿用"Parallel workers"的样式。

## 图标与入口

- **图标**：蜂巢的三个分开的六边形格子（`Swarm`，[icons.tsx](https://github.com/ChenRuoT/natsu/blob/tauri-final/src/shared/ui/icons.tsx)），与其他模式图标同为 1.5 描边、圆角线条。三格并列、没有中心，对应成员之间平等交流，和 Orchestrator 的 `Share` 图标一眼可分。
- **颜色**：绿色（`green`），与 Plan 的黄、Operator 的天蓝、Orchestrator 的紫红并列，也和 `/btw` 的 `emerald` 区分开。提示词里的 `/swarm`、模式胶囊和侧栏的团队标记取自 [modeCommands.tsx](https://github.com/ChenRuoT/natsu/blob/tauri-final/src/features/sessions/ui/modeCommands.tsx) 的 `MODE_COMMAND_STYLES.swarm`，+ 菜单行用同一图标和 `menu.iconClassName` 的颜色。
- **WIP 标记**：+ 菜单里 Swarm 行的名字后面有一个 `WIP` 小标签，样式与 Orchestrator 的 `v1` 相同（`menu.badge`，由 `ModeMenuBadge` 渲染），表示它目前还是原型。

## 发送特效

![Swarm 发送特效逐帧](swarm-preview/burst.png)

刚发出的 Swarm 消息在气泡里播放一次自己的特效（[SwarmComb.tsx](https://github.com/ChenRuoT/natsu/blob/tauri-final/src/features/sessions/ui/SwarmComb.tsx)）。光晕和扫光与 Plan、Orchestrator 共用，颜色用 Swarm 的绿色，形状取自图标的蜂巢格子：

- 3–7 个分开的六边形格子同时描边出现，相邻格子上下错开，没有哪一个在中心。它们都落在同一张蜂巢网格上。数量只取决于气泡宽度：发送时方案还没生成，它不代表成员数。
- 两个不相邻的格子先亮起，光点跨过格子之间的空隙传给邻居，落到的格子随之亮起。至少有一对格子互相回复；四个以上时还有光点越过邻居。格子之间不留连线。
- 格子亮起时像水波一样带起周围的格子：紧邻的一圈先亮，再外一圈更淡，随后消退。之后每有光点落到它身上，紧邻的一圈再淡淡地亮一次。
- 全部亮起后一起闪一下，各自紧邻的一圈也跟着亮一次，然后这些格子各自向上飘出气泡顶边。

整段不超过 3.2 秒，只在消息刚发出时播放；系统开启“减少动态效果”时不显示。Orchestrator 的消息仍然播放它的星座。

预览页 `tests/browser/swarm-comb.html` 并排放了三种长度的 Swarm 消息和一条 Orchestrator 消息，可以重播；`?theme=light` 换浅色主题，`?layout=full` 换文档布局。

## 两种状态

- **方案**：标题行显示"Swarm · Lead · 作者模型 · N members"。每个成员一行：名字、角色、`waits`（不立即开始）标记和模型选择；展开后编辑角色和"First post from the lead"，并显示写入范围或 Read-only、关注关系。页脚设定"Running at once"（1–4）和"Turn budget"（20/40/80/160）。
- **自动开始**：主会话在 Full access（或 worktree 模式下的 Auto）时方案就绪即开始。卡片在摘要下方加一行说明（`data-swarm-auto-started`），写明是哪种权限模式让它跳过了确认；页脚的"Approved"换成"Started automatically"。限额只读显示。
- **运行**：标题行加上状态（Running / Paused / Finished / Stopped），操作区为 View members、Resume、Finish、Stop。下方是可折叠的看板：顶部一行计量（回合/预算、在跑人数、帖子数、用时，预算将尽时出现 +20 turns），左栏成员，右栏帖子，底部发帖栏。

## 看板

- 成员行：状态圆点（运行中为强调色脉动，停止为琥珀色）、名字、状态文字，下面是角色、CLI 图标与模型名、写入范围或 Read-only、关注关系；被停下时显示原因。状态始终有文字，不只靠颜色。点击成员筛选与其相关的帖子（发出、收到、给所有人），再点取消。合并和退役按钮跟在成员行下方。
- 帖子：先显示"发件人 → 收件人"，编号和时间弱化在右侧；quiet 帖子标注 `quiet`。超过 600 字符或 10 行的帖子默认折叠为 6 行，可展开。
- 宽度达到 560 px（容器查询）时成员栏与帖子并排，否则按成员、帖子、发帖栏纵向排列，窄分栏也不产生水平溢出。

## 验收场景

1. 390 px 宽度下发帖、按成员筛选、展开长帖、追加回合、退役成员，没有水平溢出。
2. 宽卡片中帖子位于成员栏右侧；卡片缩到 350 px 时帖子位于成员栏下方。
3. 方案卡修改并发数、预算和简报后立即反映在方案中，Start swarm 可用。
4. Swarm 消息播放蜂巢特效，格子都在气泡之内；Orchestrator 消息仍是星座；特效结束后从页面移除，减少动态效果时隐藏。

场景 1–3 由 [tests/browser/swarm-board.spec.ts](https://github.com/ChenRuoT/natsu/blob/tauri-final/tests/browser/swarm-board.spec.ts) 覆盖，场景 4 由 [tests/browser/swarm-comb.spec.ts](https://github.com/ChenRuoT/natsu/blob/tauri-final/tests/browser/swarm-comb.spec.ts) 覆盖。
