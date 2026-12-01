# Monocode 桌面设计语言与 Natsu 首次启动

研究对象为本地上游快照 `09d04436babb39ad72198cdf22f735067027fc04` 的 Tauri / React 桌面端。以下约定从实际控件归纳，尺寸取自对应组件。

| 场景 | 上游做法 | Natsu 使用方式 |
| --- | --- | --- |
| 表面与层级 | 背景与正文从同一组主题参数派生。结构线默认取正文色的 7%，选中和悬停分别使用可随主题调整的 selection 色阶。 | 用细线划分导航、内容和操作区，选中步骤及勾选行共享主题底色。[主题定义](https://github.com/hardbeat920/monocode/blob/09d04436babb39ad72198cdf22f735067027fc04/src/styles/index.css#L30-L82) |
| 设置行 | 设置名用 13px 中等字重，说明用 12px 弱化正文。左侧标签可伸缩，右侧控件可换行。上游设置容器窄于 560px 时将多数设置行改成纵向排列。 | 保持标签和值的对齐；可变长度的项目路径放在项目名下方。[设置行](https://github.com/hardbeat920/monocode/blob/09d04436babb39ad72198cdf22f735067027fc04/src/features/settings/ui/SettingsView.tsx#L4449-L4476) · [窄容器规则](https://github.com/hardbeat920/monocode/blob/09d04436babb39ad72198cdf22f735067027fc04/src/styles/index.css#L13-L28) |
| 列表状态 | 设置搜索用 12px 主标签和 11px 辅助标签。活动项有 selection 底色和对应的可访问性状态。 | 步骤使用 aria-current，项目采用原生勾选框。可返回的步骤支持键盘操作。[设置搜索结果](https://github.com/hardbeat920/monocode/blob/09d04436babb39ad72198cdf22f735067027fc04/src/features/settings/ui/SettingsView.tsx#L800-L835) |
| 操作按钮 | 次要按钮使用 12px 字号、小圆角、细边框和强调色焦点描边。主要按钮统一适配浅色、深色、自选强调色及禁用状态。 | 每步保留一个主要动作，返回、重扫、选目录和重试复用 SecondaryButton。[次要按钮](https://github.com/hardbeat920/monocode/blob/09d04436babb39ad72198cdf22f735067027fc04/src/shared/ui/SecondaryButton.tsx) · [主要操作](https://github.com/hardbeat920/monocode/blob/09d04436babb39ad72198cdf22f735067027fc04/src/styles/index.css#L1978-L2024) |

## 首次启动的交互取舍

宽窗左侧用「外观」「Agent」「项目」帮助定位，右侧标题描述当前任务。正文独立滚动，底部持续显示主操作。窗口宽度降到 640px 时导航移到顶部，为路径和控件腾出整行空间。这个断点由引导页自身的内容宽度决定。

用户按顺序进入各步，可以直接返回前面的步骤修改设置。切换后焦点落到标题，重新前进时保留 Agent 与项目选择。登录按钮与 Agent 勾选标签分开。目录选择和导入期间锁定导航，导入失败后可以重试或打开所选目录。

### 窗口材质与绣球花

确认是首次启动后，居中的启动标记就开始使用工作台的窗口材质。标记移入导航区时，用户能透过磨砂面板看到两侧的花枝。深色窗口遵循现有平台的透明设置，Windows 使用 Acrylic。切换浅色时，桌面底色变为实色，花枝仍可透过面板显色。语言、字体和配色在当前页即时预览。

花景取自 Natsu 品牌的绣球形态。左下的花冠从冰蓝过渡到长春花紫，右上以淡紫和雾粉呼应。每簇有四萼片小花和带锯齿的叶片。两张透明像素图各含 12 帧，枝梗、花冠和叶尖在同一阵风里错拍摆动，4.8 秒循环一遍。美术源文件可用 Python 和 Pillow 重新生成。[品牌说明](brand.md) · [花枝绘制脚本](../assets/first-launch/hydrangeas.py)

标题栏的暂停键会停在当前帧。系统开启「减少动态效果」时直接显示静止花景和面板，「减少透明度」使用实色底板，强制颜色模式隐藏装饰画。结束或跳过引导时，花景随页面卸载。

实现见 [首次启动组件](../src/app/ui/FirstLaunch.tsx) 和 [布局样式](../src/app/ui/FirstLaunch.css)。[浏览器用例](../tests/browser/first-launch.spec.ts) 使用模拟桌面 IPC，覆盖步骤往返、恢复选择、导入失败及跳过。
