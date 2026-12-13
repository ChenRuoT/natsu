# Natsu 协作者反馈路线图 · 2026-12-12

2026-12-13（香港时间）复核 [AmadeusZhang021 的开放 Issue](https://github.com/ChenRuoT/natsu/issues?q=is%3Aissue%20is%3Aopen%20author%3AAmadeusZhang021)，共 26 条。保留 12 月 12 日首批 24 条的分级，新加入的 #73、#74 暂列 P3。本文跟踪本仓库的反馈，与上游 MonoCode 清单分开。

**先验收 #43，再验收 #44。** P0 暂无，P1 两条，P2 六条，P3 十八条。优先级表示原始风险和排期，本轮已提前处理能确认的缺陷。默认按协作者更新后的 GPUI 描述核查。分支 `fix/native-open-issues` 基于 `22d7c09d`，下列提交均为本地修复记录，远端工单仍开放。

- **本地已修** 表示缺陷已改并做过自动化验证。[M5 实机清单](verification.md) 另行验收。
- **仅修缺陷** 表示混合提案中有可复现的现有行为错误。其余功能和设计未进入开发。
- **暂缓** 适用于 #50。未增加未发送草稿的持久化或恢复逻辑。
- **待确认** 的提案只保留索引。本轮明确获准的功能扩展属于 #54 和 #55。

## P1 · 切换前验收

### [#43](https://github.com/ChenRuoT/natsu/issues/43) Windows Codex 登录和旧 Mono 续聊

**本地已修** · `b947d3b2`、`119cf1e2`、`80cbe7a1`。Tauri 和 GPUI 启动时检查默认及命名账号。只有确认指向同一个文件的旧硬链接才会从 Mono 侧移除。独立凭据不会被覆盖。创建账号目录或同步配置前先拒绝重定向的 Mono 存储目录。既有对话仍保留在私有目录。启动 Mono 时使用文件符号链接指向账号的 `auth.json` 和 `.credentials.json`，并覆盖先启动、后登录的顺序。

参考 [Codex 文件凭据的保存逻辑](https://github.com/openai/codex/blob/main/codex-rs/login/src/auth/storage_file.rs)，在一次性目录里用 Codex CLI 0.177.3 和虚构的离线测试值执行 `login --with-api-key`。旧硬链接可复现拒绝保存。调用实际迁移代码后，普通 CLI 保存、Mono 保存和普通 CLI 再次替换均成功，原文件只有一个硬链接。可按 [M5 检查步骤](verification.md) 重跑登录测试。

另做了一次离线升级实测。用安装的 Codex `app-server` 创建测试线程，在旧版 `legacy` 记录中写入一轮虚构的用户消息和助手回复，关闭进程后调用本分支的 `repair` 和 `prepare`。迁移后原对话文件逐字节相同。再次启动进程并仅按 ID 调用 `thread/resume`，返回原 ID 和这一轮的两条消息。用 `thread/inject_items` 追加的测试内容保存在同一个私有文件里，普通账号目录没有新增会话。未发起模型请求。

仍需在升级安装中验证真实 OAuth 登录、令牌刷新和旧 Mono 续聊。Windows 没有文件符号链接权限且使用文件凭据时，旧硬链接仍会解除，私有 Mono 会提示权限要求。不会复制凭据、修改系统设置或把私有历史迁入普通 Codex。

### [#44](https://github.com/ChenRuoT/natsu/issues/44) 退出、更新和批量删除

**本地已修** · `abc324b3`、`7756a4e2`。多选删除统一确认数量，并按打开对话框时的选中项执行。退出和安装更新会提示活动任务及未保存文件，可取消。在已启用托盘且能恢复窗口时，也可选择留在托盘。Windows 先关闭 CLI 标准输入，给进程两秒退出时间。仍需在安装版检查托盘、更新重启和任务管理器。Windows 系统关机拦截属于另外的产品决策。

## P2 · 文件、资源与输入

| Issue | 状态 | 本轮结果与待确认边界 |
| --- | --- | --- |
| [#46](https://github.com/ChenRuoT/natsu/issues/46) 回复链接 | 本地已修 | `52bb2565` 按真实目标处理代码样式的链接，悬停可查看地址。修正 Windows 文件 URI、空格与代码属性名误判。 |
| [#47](https://github.com/ChenRuoT/natsu/issues/47) Windows 文本文件 | 本地已修 | `7f57b083`、`6ffb73d8` 原生编辑器保留 UTF-16 LE/BE 的 BOM 和混合换行。推测为 GBK 的文本及远端 UTF-16 只读。修正 BMI 开头的 CSV 和含空格的外部打开路径。 |
| [#55](https://github.com/ChenRuoT/natsu/issues/55) 后台资源告警 | 本地已修 | `d74a0ae0`、`6b15ed13`、`7756a4e2` 失焦且有任务时继续采样，Windows 同时检查物理内存和系统提交量。运行列表补充空闲 CLI 和终端，Swarm 显示内存。后台通知遵循本机偏好，恢复时撤回。Windows 在已有日志内记录有限的 Rust panic 位置。不自动限流或停止任务。 |
| [#50](https://github.com/ChenRuoT/natsu/issues/50) 未发送草稿 | 暂缓 | 涉及本地保存隐私。保留现有行为，等待明确保存范围和删除规则。 |
| [#51](https://github.com/ChenRuoT/natsu/issues/51) 字体与字号 | 待确认 | 默认回退和地区字形选择与自定义字体顺序、字号一起留待确认，本条只计一次。 |
| [#49](https://github.com/ChenRuoT/natsu/issues/49) 复用当前标签 | 待确认 | 与 #50 的草稿保留策略一起评估。 |

## P3 · 已处理的缺陷与批准的扩展

| Issue | 状态 | 本轮结果与待确认边界 |
| --- | --- | --- |
| [#45](https://github.com/ChenRuoT/natsu/issues/45) 设置生效 | 本地已修 | `b45bbffd` 文件标签遵循顶部或聊天旁的选择，Mono 图标栏读取当前设置并兼容旧值。 |
| [#54](https://github.com/ChenRuoT/natsu/issues/54) 项目搜索与聊天内查找 | 本地已修 | `9b546117`、`55627963`、`4de10875`、`d51e1295`、`5d96b5cb` 原生、Tauri 和 Host 的 Git 搜索包含未跟踪文件并跳过二进制诊断。原生端补查 UTF-16 和 GBK，按去重总数展开结果，索引或服务端受限、补查文本超过 2 MiB 或无法读取时标明下限。取消时清理 Git 辅助进程。聊天内按 Ctrl+F 或 ⌘F 定位匹配消息，Enter 和 Shift+Enter 循环跳转，Esc 退出。 |
| [#52](https://github.com/ChenRuoT/natsu/issues/52) Agent 提议自动化 | 仅修缺陷 | `e9ec4f2d` Windows 定时任务定位可用的用户目录，避免意外在进程目录运行。提案、权限和启用流程待确认。 |
| [#56](https://github.com/ChenRuoT/natsu/issues/56) Operator 与子 Agent | 仅修缺陷 | `264ecac7` 非活动轮次拒绝应用调用，已停止的线程不能重放旧请求。补充 PowerShell 输出用法和 [Codex 联网说明](../agent-access.md)。委派进度与 ACP 子会话待确认。 |
| [#57](https://github.com/ChenRuoT/natsu/issues/57) 单次回复的变更 | 仅修缺陷 | `478dfb36` 空列表也显示记录失败、非 Git 目录或共享写入归属不全。保留现有归属保护。按回复切换范围待确认。 |
| [#59](https://github.com/ChenRuoT/natsu/issues/59) Markdown 阅读 | 仅修缺陷 | `ec646eca` 磁盘刷新时保留仍存在的可见段落及其偏移，段落被改写时尽量就近定位。引用原文、图片和 Obsidian 支持待确认。 |
| [#61](https://github.com/ChenRuoT/natsu/issues/61) 项目记忆 | 仅修缺陷 | `58aa76d1`、`6ffb73d8` Mono 记忆主题支持中文，保留路径和 Windows 保留名称检查。项目笔记及可见性规则待确认。 |
| [#62](https://github.com/ChenRuoT/natsu/issues/62) 文字可读性与用量 | 仅修缺陷 | `301af162` 修正按钮文字透明度、浅色主题丢弃警告及背景遮罩。内置明暗配色有对比度测试。调色器、用量读取和图表待确认。 |
| [#64](https://github.com/ChenRuoT/natsu/issues/64) Swarm 边界 | 仅修缺陷 | `f65e8e8a` 本地回合登记实际工作目录直到最终检查点，合并与其他会话写入互斥。只读成员仍与主会话共享目录，现有检查无法发现所有 shell 写入。强制隔离、用户批准合并、费用预算和撤销待确认。 |

## P3 · 其余提案待确认

| Issue | 主题 |
| --- | --- |
| [#48](https://github.com/ChenRuoT/natsu/issues/48) | 跨项目置顶会话 |
| [#53](https://github.com/ChenRuoT/natsu/issues/53) | 选区追问与跨 CLI 旁路提问 |
| [#58](https://github.com/ChenRuoT/natsu/issues/58) | 外部消息应用通知和 ACP 连接 |
| [#60](https://github.com/ChenRuoT/natsu/issues/60) | 浏览器服务复用与会话授权 |
| [#63](https://github.com/ChenRuoT/natsu/issues/63) | 可回溯到原文的笔记 |
| [#65](https://github.com/ChenRuoT/natsu/issues/65) | PDF 阅读和带页码引用 |
| [#66](https://github.com/ChenRuoT/natsu/issues/66) | Swarm 独立作答与工作流配方 |
| [#73](https://github.com/ChenRuoT/natsu/issues/73) | 聊天拆分到独立窗口 |
| [#74](https://github.com/ChenRuoT/natsu/issues/74) | 长期不活跃会话与项目归档建议、大历史量验证 |

## 验证记录

以下检查在 Windows 上使用测试数据运行。安装版交互、真实账号和其他操作系统的验收单列在 [M5 清单](verification.md)。

- `npm run native:check` 通过。原生 Rust 测试通过 1,839 项，跳过 3 项。构建脚本测试通过 24 项，跳过 2 项。两套 Rust 工作区的格式和 Clippy 检查均通过。
- `npm run check:web` 通过。Vitest 通过 5,669 项，跳过 18 项。应用与测试的 TypeScript 类型检查均通过。
- `npm run check:rust` 通过。Tauri 工作区通过 680 项，跳过 1 项。覆盖 #43 的默认及命名账号、无符号链接权限、首次登录、目录重定向和私有文件保留。
- `npm run test:host` 构建及测试通过，105 项通过，16 项跳过。
- `npm run test:browser -- transcript-scroll.spec.ts resource-pressure.spec.ts theme-transparency.spec.ts` 在 Chromium 与 WebKit 合计通过 16 项。这些检查覆盖 Web 前端。GPUI 交互另由原生测试和 M5 清单跟踪。
- 按 M5 命令单独运行 `codex_cli_login_survives_a_legacy_mono_upgrade`，1 项通过。仅使用临时目录和模拟登录值，不访问真实账号。
