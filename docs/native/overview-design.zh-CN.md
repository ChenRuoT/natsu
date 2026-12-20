# GPUI 信息面板设计规范 · Mono Overview

基准为 1454858d。下文路径相对 `crates/natsu-gpui/src/`。先找用户打开界面要判断的事情，再选择信息密度。Overview 要回答「谁在做什么、最近怎样、下一步是什么」。数据页可以扩大图形，运行面板要给对话和输入留空间。

## 可复用的现有做法

| 层级 | 尺寸与字色 | 来源 |
| --- | --- | --- |
| 身份 | 左侧 48px 槽放 44px 头像，间距 12px。标题 15/20 semibold，content(1.)，单行省略 | monos/dashboard.rs 的 dashboard、header |
| 即时状态 | 12px，content(0.55)，活跃时配 6px 实心点，间距 6px。需要用户处理时用 accent_color()，状态要有文字 | 同文件 ticker |
| 组标题 | 11px medium，content(0.4)，内缩 4px。组内 gap_2，组间 gap_6，滚动体 px_3 | 同文件 section 与 dashboard |
| 核心读数 | 20/26 semibold，content(0.95)，用 right_panel::tabular() 开启等宽数字。说明 11px、0.45。并列独立指标才用 3% 底、5% 描边、小圆角，横 12 纵 10 | 同文件 figure、tile |
| 列表 | 内容和组标题对齐，整行向外延伸 6px 接收悬停，横 10 纵 8，hover 5%。主行 12/20、0.85，次行 11/16、0.4 可参考文档列表 | 同文件 ROW_HANG，monos/panels.rs 的 document_list |
| 工具 | 面板工具栏 36px，12px medium、0.85。图标按钮 20px 槽配 14px 图，禁用降低不透明度并移除操作 | right_panel.rs 的 pane_header、icon_action，theme.rs |

尺寸以默认缩放为例。正文默认 regular。content(alpha) 使用当前主题的墨色。分隔用 right_panel::stroke() 的 4%，选中用 selection() 的 10%。警示文字用 theme::warning_ink()。用户色、提供方标志和语义色优先；颜色以外还要有标签、位置或形状提示。

- 外层 min_w_0、min_h_0，固定头部 flex_shrink_0，长列表独立滚动。优先省略可恢复的次要说明，保留操作和状态。right_panel.rs 的 220–640px（默认 288px）是侧栏自身约束。
- monos/overview.rs 用焦点句柄和互斥的交互层，覆盖后阻止穿透，切页考虑 reduce_motion。按钮提供稳定 ID、Role、可访问名称与选中状态。不要让图形抢走文本选择或输入焦点。
- monos/dashboard.rs 的 contributions_for 在后台获取历史，绘制只读已加载数据。贡献图按可用宽度排周，使用 visuals/dither.rs 的 Grid、inked、pointer 和 readout。密度适合表达相对强度，具体值要能读到。仅在过渡或数据变化时重绘。
- 翻译使用 natsu_core::i18n 的 tr / tr_fmt。提供方、模型、原始错误、协议和持久化字段保留原文。

## 本次应用选择

这些是两处界面自己的规则，不要求其他面板照搬。

- Usage 先定范围和提供方，再读指标、时间分布、模型贡献和效率。指标横排在上方。图表左侧竖排切换趋势图和热力图，右侧竖排切换合并和分开。分开时自动切到趋势图，按模型绘制曲线，线色与表格、悬浮提示一致。曲线经过各采样点，在峰谷处收平，缺失值处断开。切换到热力图时恢复合并显示。保留完整时间桶和缺数提示；不沿用 Overview 窄屏只看最近几周的裁切策略。趋势图沿用 visuals/dither.rs 的 Grid 和 inked，只在宽柱顶端 48px 内绘制网点，保留精确高度。窄于 640px 时读数分两列。效率图可点击距数据点 14px 内的最近点，与表格共享模型选择，悬停只读。费用保持报告值和估算值分列说明，效率图只比较已有观测量。
- Swarm 在对话内保留可折叠看板和成员分栏入口。标题、运行状态和预算常驻，成员色对应帖子作者。区分可用回合与已完成工作量。宽版名册与帖子分栏，看板实际宽度低于 560px 时名册在上，按 330px 和 500px 分界显示一、二、三列，最高 96px，完整角色、模型和范围可悬停查看。帖子高度按窗口高度的 31% 计算，窄版扣除 80px，限制在 96–320px。筛选后可从帖子区清除。危险操作用警示色，暂停说明与异常保留原文。
- 会话列表和卡片复用 input/command.rs 的 Swarm 模式色和蜂巢标记。shell/rails.rs 按 Swarm 解释共享状态，completed 表示当前空闲。transcript/swarm_prose.rs 仅在挂载 Swarm 卡片的对话中，将独占行起始的结构化提案显示为成员数摘要，保留前后正文、代码示例和原始复制内容。
- 复核时在浅深主题、英中语言、短窗口及窄分栏切换。检查长名称、无数据、无价格、多提供方、筛选无结果、长帖展开与复制、预算用尽和暂停恢复。留意滚动边界，缩窄再展开不应丢失选择和草稿。
