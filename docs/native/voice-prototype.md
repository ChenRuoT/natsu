# Windows 本地听写原型（#257）

Windows x64 用户可按需启用。普通会话和 Mono 共用听写逻辑。先用 20–30 句真人口述评估，再决定是否保留 X-ASR。安装包没有包含 Python、推理库或权重。

## 准备

从仓库根目录运行。使用独立的 CPython 3.11 x64 环境，依赖文件固定了六个 Windows 适用的 wheel 及 SHA-256。请使用自己信任的解释器和目录。

```powershell
$voice = Join-Path $env:LOCALAPPDATA 'Natsu Voice Trial'
py -3.11 -m venv "$voice\env"
$env:NATSU_VOICE_PYTHON = "$voice\env\Scripts\python.exe"
$env:NATSU_VOICE_MODEL = "$voice\model"
& $env:NATSU_VOICE_PYTHON -m pip install --only-binary=:all: --require-hashes -r scripts/voice/requirements.txt
& $env:NATSU_VOICE_PYTHON -m pip check
```

安装运行环境并重启 Natsu 后，在「设置 → 聊天 → 本地听写」中选择「从 GitHub 下载」或「导入压缩包」。默认使用上面的本地目录，另设环境变量可覆盖。下载仅在点击后开始。取消会在当前网络读取或解压步骤结束后清理临时目录。

### 命令行安装（可选）

模型来源为 [k2-fsa 的 asr-models 发布页](https://github.com/k2-fsa/sherpa-onnx/releases/tag/asr-models)。使用中英自动识别、480 ms、int8、不带标点的 2026-06-05 版本。任选一种方式，在空目标路径导入。第一条完全离线。第二条仅在用户运行命令时访问 GitHub，下载 134,369,642 字节。Ctrl+C 中止，重试需从头下载。

```powershell
& $env:NATSU_VOICE_PYTHON scripts/voice/model.py $env:NATSU_VOICE_MODEL --archive 'D:\Downloads\sherpa-onnx-x-asr-480ms-streaming-zipformer-transducer-zh-en-int8-2026-06-05.tar.bz2'
# 或
& $env:NATSU_VOICE_PYTHON scripts/voice/model.py $env:NATSU_VOICE_MODEL --download
```

脚本按 GitHub Release 资产 460927306 的大小和 SHA-256 验证压缩包，只读取四个数据文件，完成后在同一磁盘改名。已有目标不会被覆盖。每次冷启动都会校验四个文件。更换磁盘上的模型后，请重启试用版以重新校验。没有镜像、后台下载或对外发布。磁盘紧张时可在关闭应用后手动移除专用模型目录。

## 词表

在「设置 → 聊天 → 本地听写」中编辑全局词表和当前项目词表，点击保存。每行写成「标准写法 = 别名一 | 别名二」。在行首加 # 暂停该规则。全局词表预填常见编程词，可整段复制或粘贴。恢复默认只会改写全局编辑框，确认保存后生效。

替换只作用于本次定稿。匹配忽略 ASCII 大小写，保留标识符边界，较长的匹配优先。同一别名以项目规则为准，同一词表内最后一条生效。替换结果不会再次替换。定稿后继续编辑前，可点击恢复原文按钮查看未替换的转写，或撤销整次听写。

「使用本地项目术语」默认关闭。开启后仅在本地听写准备期间提取项目名、已缓存的分支名、最多 256 个顶层条目和不超过 256 KiB 的 package.json 的依赖名称。仅处理 ASCII 标识符大小写和连字符，跳过隐藏文件、冲突名称和远程项目。后台提取未及时完成时仍使用手动词表。不会根据后续编辑学习，也不写入项目文件。

## 主动试用

```powershell
$env:NATSU_NATIVE_DATA_DIR = "$voice\trial-data"
cargo run --manifest-path crates/natsu-gpui/Cargo.toml --profile native-dev
```

1. 在独立的本地测试会话中输入“请替换这里。”，选中“替换这里”。点麦克风，等到显示“录音中”后说话。也可聚焦输入框按 Ctrl+Shift+M，在设置里的快捷键页面搜索“听写”可以重新绑定或禁用。
2. 看音量、计时和临时文字。再次按快捷键、点“完成”或按 Enter 定稿。五分钟自动结束。检查文字只替换选区，中文旁没有多余空格，消息仍在草稿中。继续编辑前可点撤销图标或按 Ctrl+Z 恢复原文和选区。
3. 再次启动，分别试 Esc、取消、切换会话、切到另一窗口、关闭窗口和修改草稿。确认没有跨会话插入或意外发送，Windows 的麦克风占用指示消失。测试权限时检查 Windows 的“隐私和安全性 → 麦克风”和默认输入设备。
4. 在普通会话和 Mono 各试一次。用 20–30 句日常指令覆盖中文、英文、中英混说、停顿、长句、环境噪声和常用技术词。例如“检查 worktree 里的 SQLite 迁移”和“把 useEffect 的依赖补齐”。只需记录技术词正确数、首字等待、结束等待、漏字和需要修正的地方。无需保存或上传音频。

首次听写时加载模型。正常结束后立即关闭麦克风，丢弃本次解码状态，整个应用最多保留一个空闲识别进程。下次点击时重新打开设备并创建新的解码流。空闲 10 分钟或系统物理内存、提交量任一达到 90% 时释放缓存，每 5 秒检查一次，复用前也会检查。正在听写时不会因回收缓存而中断。取消、失焦或失败会退出本次进程，下一次需要重新加载。

只有用户触发后才启动本地进程。默认输入设备的音频留在内存，预览仅在当前窗口显示。定稿后文字按普通草稿处理，可能由应用保存。手动发送后适用当前 Agent 的数据处理方式。关闭试用进程并从未设置上述变量的环境启动即可停用。

## 准备阶段排查

冷启动后依次显示运行库加载、模型校验、模型加载和麦克风初始化。准备时可以点取消或按 Esc。总准备时间达到 15 秒会释放进程并提示卡住的阶段，之后可再次点击麦克风。开始录音后计时重新从零开始。

用相同环境运行以下命令可检查 Windows 子进程启动、依赖、模型、管道和停止协议。它在打开数据库前退出，输入为内存中的静音块，不加载 PortAudio。输出冷启动和复用时的阶段与累计毫秒数。内存压力过高时跳过复用。若本项成功而实际听写卡在打开麦克风，请检查默认输入设备、Windows 权限和设备占用。

```powershell
cargo run --manifest-path crates/natsu-gpui/Cargo.toml --profile native-dev -- --check-voice
```

Windows 的控制线程先检查管道中的可读字节，再读取停止指令。避免在加载 NumPy 原生模块时阻塞读取标准输入。模拟设备也必须等 worker 自行加载 NumPy，否则可能掩盖启动故障。

## 工程验证

`scripts/voice/worker.py` 嵌入 GPUI，通过独立进程与界面通信。替换识别器时保持 feed(rate, samples) 和 finish(rate) 接口与 JSON 行事件协议。停止命令为 stop，收到 done 后可通过 start 再次听写，管道关闭即取消。预览显示最近 70 个字符。

```powershell
# 仅使用明确的合成单声道 PCM16 WAV。测试在导入音频库前注入模拟设备。
& $env:NATSU_VOICE_PYTHON -X utf8 scripts/voice/check_local.py $env:NATSU_VOICE_MODEL 'D:\samples\synthetic.wav'
python scripts/voice/test_model.py
node scripts/build-native.mjs test gpui -- conversation::voice::
node scripts/build-native.mjs test gpui -- dictation::
```

原型只支持默认设备和自动中英识别。设备选择、语言强制、模型更新和删除界面、非 Windows 真机验证、分发许可及本地运行库打包仍待评估。参考 [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx)、[X-ASR](https://huggingface.co/GilgameshWind/X-ASR-zh-en) 和 [python-sounddevice](https://github.com/spatialaudio/python-sounddevice)。
