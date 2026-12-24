<h1 align="center">Natsu</h1>

<p align="center"><strong>Your next ADE, in full bloom.</strong></p>

<p align="center">
  Natsu 是为多 Agent 协作打造的下一代开源开发环境（ADE）。<br>
  从讨论方案到审查代码，让 Claude Code、Codex 等 Agent 在同一个工作台分工协作。
</p>

<p align="center">
  <a href="https://github.com/ChenRuoT/natsu/releases">下载</a> ·
  <a href="docs/providers.md">接入 Agent</a> ·
  <a href="README.md" lang="en">English</a> · 简体中文
</p>

<!-- Hero · zh-CN · 在 macOS 上展示 Komorebi 工作区全景。 -->

## 一个工作台，多个 Agent

把多个 Agent 的会话并排打开，随时查看各自的进展，无需在不同的终端窗口间来回切换。

沿用已安装的 CLI、现有账号和订阅。为每个 Agent 设好默认模型，再按任务选择合适的 Agent。

**零行为追踪。** Natsu 不向我们或第三方分析服务上报你的使用行为。你接入的 Agent 和服务各有自己的数据处理政策。

<!-- Harnesses · zh-CN · Agent 标志与设置。#93 发布后，演示一项配置改动及其在选择器中的实际效果。 -->

## 随时接续之前的会话

按项目和工作树浏览会话，也可以直接搜索过去的讨论。并排打开两个会话，既能比较不同方案，也能一边写代码，一边对照当初的设计思路。

<!-- Sessions · zh-CN · #90 发布后，循环演示从工作区地图回到最初的设计会话。 -->

## 多个分支，并行开发

为每项任务创建独立的 Git 工作树，让多个 Agent 在不同分支上同时开发，各有自己的工作目录。你可以在一个分支上审查改动、运行测试，另一个分支上未提交的代码原样保留。

<!-- Worktrees · zh-CN · 展示 feat/forecast 和 fix/calendar-layout，选中后者审查改动。 -->

## 让多个 Agent 分工协作

给 [Swarm](docs/swarm.md) 一个目标，Agent 会自行分工，直接在共享看板上互相提问、分享进展。你可以随时跟进讨论、审查代码，无需在会话之间来回传话。

每个文件只由一个成员修改，只有主会话可以合并改动。

<!-- Swarm · zh-CN · 循环展示团队方案、关于缓存时间戳的问答和审查时的代码差异。 -->

## 开始使用

1. [下载 Natsu](https://github.com/ChenRuoT/natsu/releases)，选择适合你的 macOS、Windows 或 Linux 版本。
2. [安装并登录一个支持的 CLI](docs/providers.md)。已经在用的话，可以跳过这一步。
3. 打开项目文件夹，选一个 Agent，让它带你读一遍项目代码。

Natsu 从 `PATH` 或你指定的路径查找 CLI，不捆绑第三方专有 Agent 程序，也不出售 Token。

[从源码构建](docs/native/README.md) · [旧版 Tauri 构建（待删除）](docs/building.md) · [Linux 安装](docs/install.md) · [远程会话](docs/remote-access.md) · [移动端](mobile/README.md) · [Agent 访问权限](docs/agent-access.md)

## 为什么叫 Natsu？

「夏」在日语里读作 *Natsu*。名字的灵感来自[无尽夏绣球](docs/brand.md)，它的老枝和新枝都能开花。重新拾起的老分支和今天刚开的新分支，也能在同一个夏天盛放。

## 项目渊源与致谢

Natsu 是从 [MonoCode](https://github.com/hardbeat920/monocode) 独立发展而来的开源分支。感谢 Nick 和所有参与 MonoCode 开发的贡献者，为 Natsu 打下了基础。

[反馈问题](https://github.com/ChenRuoT/natsu/issues) · [参与贡献](CONTRIBUTING.md) · [MIT 许可证](LICENSE) · [第三方声明](NOTICE)

原作 © 2026 Nick。Natsu 修改部分 © 2026 ChenRuoT。各提供方的名称和标志均为相应权利人的商标。
