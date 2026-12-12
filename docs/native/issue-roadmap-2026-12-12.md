# Natsu 开发者反馈路线图 · 2026-12-12

范围为 ChenRuoT/natsu 的 AmadeusZhang021 提交的 24 条反馈。12 月 12 日查询时全部开放。按 12 月 11 日更新后的 GPUI 描述排期，保留原分级。报告基于 `425adb5` 的静态阅读，实施前需在目标版本复现。本文独立跟踪本仓库反馈，与上游 MonoCode 清单分开。

P0 暂无。P1 两项阻断 [M5 切换](verification.md)，先处理 [#43](https://github.com/ChenRuoT/natsu/issues/43)。P2 六项按风险和依赖安排，P3 十六项按主题分批评估。[#51](https://github.com/ChenRuoT/natsu/issues/51) 只计入 P2 一次。勾选表示验收完成。

## P1 · 切换前必须验证

- [ ] [#43](https://github.com/ChenRuoT/natsu/issues/43) **Windows Codex 登录**。本分支已实现 Tauri 和 GPUI 启动时按文件标识移除旧凭据硬链接，保留私有会话，启动 Mono 时建立文件符号链接。自动测试覆盖默认及命名账号、重复修复、原子替换和独立文件保护。尚需执行 M5 真机升级，确认普通 CLI 登录、刷新和旧 Mono 续聊。没有文件符号链接权限时会明确报错，需在标准用户环境验证这一限制。
- [ ] [#44](https://github.com/ChenRuoT/natsu/issues/44) **退出与批量删除**。有活动任务时退出需说明影响并允许取消。批量删除显示数量和范围，取消后任务和会话完整，确认只处理选中项。

## P2 · 先保留输入，再调整导航

| 顺序 | 事项 | 最小验收 |
| --- | --- | --- |
| 1 | [#50](https://github.com/ChenRuoT/natsu/issues/50) 未发送草稿 | 分会话恢复中文、多行文本，覆盖切换、退出和异常重启。成功发送后清空，失败保留。与 [#44](https://github.com/ChenRuoT/natsu/issues/44) 一起回归。 |
| 2 | [#46](https://github.com/ChenRuoT/natsu/issues/46) 回复链接 | 优先验证 Windows 的 file URI 和空格路径。代码标签可点击，悬停可见目标，普通属性名不误判为文件。 |
| 3 | [#47](https://github.com/ChenRuoT/natsu/issues/47) Windows 文件解码 | UTF-16 和 GBK 样本正确显示。不能无损写回时保持只读并可外部打开。 |
| 4 | [#55](https://github.com/ChenRuoT/natsu/issues/55) 内存告警 | 窗口失焦且后台工作进行时继续采样，用户和 Swarm 都能收到压力提示，恢复后解除。 |
| 5 | [#51](https://github.com/ChenRuoT/natsu/issues/51) 默认字体回退 | 验证中英文、等宽代码、符号混排和缺字回退。自定义字体排序与聊天字号留到 P3。 |
| 6 | [#49](https://github.com/ChenRuoT/natsu/issues/49) 复用当前标签 | 依赖 [#50](https://github.com/ChenRuoT/natsu/issues/50)。用户可选侧栏点击复用当前标签，显式新开仍有效，往返切换不丢草稿。 |

## P3 · 按主题分批交付

| 批次 | 事项 | 最小验收 |
| --- | --- | --- |
| 日常操作 | [#45](https://github.com/ChenRuoT/natsu/issues/45) 设置生效 | 文件标签位置和 Mono 图标栏固定选项立即生效，重启后保持。 |
| 日常操作 | [#54](https://github.com/ChenRuoT/natsu/issues/54) 文件搜索 | Agent 新写入文件可搜到，结果被截断时提示。 |
| 日常操作 | [#48](https://github.com/ChenRuoT/natsu/issues/48) 跨项目置顶 | 切换项目仍可见置顶聊天，点击回到正确项目。 |
| 日常操作 | [#57](https://github.com/ChenRuoT/natsu/issues/57) 单次回复变更 | 能定位一次回复的差异，缺失检查点时明确提示无法记录。 |
| 阅读 | [#53](https://github.com/ChenRuoT/natsu/issues/53) 选区追问 | 选中文字可发起旁路提问，缺少原生支持的 CLI 有明确处理方式。 |
| 阅读 | [#59](https://github.com/ChenRuoT/natsu/issues/59) Markdown | 预览可引用原文和出处、显示图片，文件刷新保留阅读位置。 |
| 阅读 | [#65](https://github.com/ChenRuoT/natsu/issues/65) PDF | 聊天旁阅读，引用携带页码和原文。 |
| 阅读 | [#63](https://github.com/ChenRuoT/natsu/issues/63) 可回溯笔记 | 复用上述引用信息，从笔记返回原段，来源变化时提示定位失效。 |
| 项目与外观 | [#61](https://github.com/ChenRuoT/natsu/issues/61) 项目笔记 | 新会话知道项目笔记位置，切换 Agent 可复用，跨项目隔离。 |
| 项目与外观 | [#62](https://github.com/ChenRuoT/natsu/issues/62) 可读性与用量 | 分开验证各主题文字对比度、对用量数字发起带上下文的提问。 |
| 执行边界 | [#64](https://github.com/ChenRuoT/natsu/issues/64) Swarm 约束 | 分项测试只读限制、合并确认、预算和撤销。先明确各项强制执行能力。 |
| 执行边界 | [#52](https://github.com/ChenRuoT/natsu/issues/52) 自动化提案 | Agent 创建的提案默认停用，用户主动启用前不调度。 |
| 执行边界 | [#56](https://github.com/ChenRuoT/natsu/issues/56) 委派进度 | 发起会话收到完成事件，CLI 子 Agent 活动可追踪，重复事件不重复通知。 |
| 执行边界 | [#66](https://github.com/ChenRuoT/natsu/issues/66) 独立作答 | 成员交卷前互不可见，统一揭示后可讨论，工作流采用配方。 |
| 外部集成 | [#60](https://github.com/ChenRuoT/natsu/issues/60) 浏览器服务 | 复用现有浏览器服务，仅授权会话可连接，撤权后不可继续访问。 |
| 外部集成 | [#58](https://github.com/ChenRuoT/natsu/issues/58) 消息应用 | 先按用户配置单向通知完成与待处理事项，再评估 ACP 双向接入及权限。 |

每项完成时附实现提交、自动化结果和必要的实机记录。复现出不可恢复的数据损失或核心流程完全阻断时重新评估 P0。
