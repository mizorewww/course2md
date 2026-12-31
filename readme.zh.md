<div align="center">

<img src="desktop/assets/128x128@2x.png" width="96" alt="course2md 应用图标">

# course2md

**把课程视频变成图文笔记，随时阅读、查找和保存。**

粘贴 YouTube 或 Bilibili 链接，或拖入本地视频。course2md 在每次换页时截图，把讲解的话整理在截图下方，并保存在你电脑上的笔记库里。

[![最新版本（含预览版）](https://img.shields.io/github/v/release/mizorewww/course2md?include_prereleases&sort=semver&label=%E7%89%88%E6%9C%AC)](https://github.com/mizorewww/course2md/releases)
[![License: MIT](https://img.shields.io/github/license/mizorewww/course2md)](LICENSE)
![macOS · Windows · Linux](https://img.shields.io/badge/desktop-macOS%20%C2%B7%20Windows%20%C2%B7%20Linux-blue)

[English](readme.md) · **中文** · [下载](#下载) · [Wiki](https://github.com/mizorewww/course2md/wiki)

</div>

## 下载

[![下载 macOS 版](https://img.shields.io/badge/%E4%B8%8B%E8%BD%BD-macOS-000000?style=for-the-badge&logo=apple&logoColor=white)](https://github.com/mizorewww/course2md/releases/download/v3.0.5/course2md-gui-macos-arm64.dmg)
[![下载 Windows 版](https://img.shields.io/badge/%E4%B8%8B%E8%BD%BD-Windows-0078D4?style=for-the-badge&logo=data%3Aimage%2Fsvg%2Bxml%3Bbase64%2CPHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAyNCAyNCI%2BPHBhdGggZmlsbD0id2hpdGUiIGQ9Ik0wIDBoMTEuNHYxMS40SDB6TTEyLjYgMEgyNHYxMS40SDEyLjZ6TTAgMTIuNmgxMS40VjI0SDB6TTEyLjYgMTIuNkgyNFYyNEgxMi42eiIvPjwvc3ZnPg%3D%3D)](https://github.com/mizorewww/course2md/releases/download/v3.0.5/course2md-desktop-windows-x64-setup.exe)
[![下载 Linux 版](https://img.shields.io/badge/%E4%B8%8B%E8%BD%BD-Linux-FCC624?style=for-the-badge&logo=linux&logoColor=black)](https://github.com/mizorewww/course2md/releases/download/v3.0.5/course2md-desktop-linux-x86_64.tar.gz)

当前版本 3.0.5：[macOS DMG](https://github.com/mizorewww/course2md/releases/download/v3.0.5/course2md-gui-macos-arm64.dmg)（Apple 芯片，macOS 15 及以上）· [Windows 安装程序](https://github.com/mizorewww/course2md/releases/download/v3.0.5/course2md-desktop-windows-x64-setup.exe)（x64；另有[便携版 ZIP](https://github.com/mizorewww/course2md/releases/download/v3.0.5/course2md-desktop-windows-AMD64.zip)）· [Linux tar.gz](https://github.com/mizorewww/course2md/releases/download/v3.0.5/course2md-desktop-linux-x86_64.tar.gz)（x86_64）· [全部版本](https://github.com/mizorewww/course2md/releases)

macOS 也可以用 Homebrew 安装：`brew install --cask mizorewww/tap/course2md-gui`。每个安装包都自带转换引擎和视频工具，各系统的安装步骤见[安装](#安装)。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/zh/reader-dark.png">
  <img src="docs/images/zh/reader-light.png" alt="course2md 阅读器：带摘要、目录和排版公式的课程笔记">
</picture>

## 为什么用 course2md

- **笔记跟着课件走。**每页幻灯片一张截图，对应的讲解按段落排在下方，保存为普通的 `course.md` 加截图，在哪里都能打开；需要时可以导出网页、.zip 或 JSON。
- **默认在本机处理。**语音识别在你的电脑上完成：Apple 芯片开箱即用，其他系统可用显卡、CPU 或 Intel Core Ultra 的 NPU。只有选择云端服务时音频才会上传。
- **有字幕先用字幕。**视频自带字幕时直接使用，无需语音识别。
- **跟随视频的语言。**识别、校对和摘要按每个视频自己的语言进行，换语言时不用改设置。
- **AI 可选。**校对、摘要、双语笔记和数学公式排版，支持任意 OpenAI 兼容服务、本地 Ollama 或 ChatGPT 订阅，默认关闭；设了备用服务，限流或额度用完时会自动接着处理。
- **四种界面语言。**English、简体中文、繁體中文和日本語，默认跟随系统。

## 看看应用

### 添加视频

在「主页」（启动后的首页，点左上角的 course2md 标志可返回）粘贴链接或拖入文件。course2md 会先读取视频信息，你可以确认标题、时长和文字来源后再开始转换。笔记怎么生成（语音识别、AI 处理、导出格式）统一在「设置」中设定，每次转换都使用开始处理时的设置。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/zh/home-dark.png">
  <img src="docs/images/zh/home-light.png" alt="主页：已预览的视频">
</picture>

### 阅读、查找和复制

阅读器以摘要和要点开头，旁边是章节目录，可在整篇笔记中查找文字。公式会排版显示，复制一段文字时得到原文，公式保留原始 LaTeX。

### 浏览每一页截图

「截图」视图一眼看完整节课。点开任意一页可放大、缩放和拖动，并阅读这页讲了什么。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/zh/screenshots-dark.png">
  <img src="docs/images/zh/screenshots-light.png" alt="截图视图：课程幻灯片网格">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/zh/viewer-dark.png">
  <img src="docs/images/zh/viewer-light.png" alt="放大的幻灯片和这一页对应的讲解">
</picture>

### 整理笔记库

笔记库支持嵌套文件夹、拖放整理和包含子文件夹的搜索，可以同时使用多个保存位置；删除的笔记移到废纸篓（Windows 和 Linux 为回收站）。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/zh/library-dark.png">
  <img src="docs/images/zh/library-light.png" alt="笔记库：文件夹树和笔记卡片">
</picture>

### 在后台处理

转换作为任务在后台运行，可以暂停、继续和调整顺序。每一步都显示进度，模型下载显示大小、速度和剩余时间。某一部分失败时，可以先阅读已完成的内容，只补做失败的部分。关闭窗口后任务会继续：macOS 点程序坞图标、Windows 点通知区域图标可重新打开窗口。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/zh/tasks-dark.png">
  <img src="docs/images/zh/tasks-light.png" alt="任务页：正在运行的转换及其进度">
</picture>

### 按自己的习惯设置

在「设置 → 外观」选择 10 套主题之一，或减少动态效果。界面缩放支持 75% 到 200%，每次调整 5%。拖动滑条时在浮窗中预览，松开鼠标后应用。点击「恢复 100%」可恢复默认比例。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/zh/settings-dark.png">
  <img src="docs/images/zh/settings-light.png" alt="外观设置：主题预览">
</picture>

## 安装

桌面应用自带转换引擎和它用到的视频工具（`ffmpeg`、`ffprobe` 和 `yt-dlp`），下载下面的安装包即可使用，无需另装其他程序，也不需要命令行工具。

### macOS（Apple 芯片，macOS 15 及以上）

使用 [Homebrew](https://brew.sh) 时，这条命令会安装应用以及 `yt-dlp` 和 `aria2`（加快模型下载）：

```sh
brew install --cask mizorewww/tap/course2md-gui
```

然后从「应用程序」打开 **course2md**。不使用 Homebrew 时，[下载 DMG](https://github.com/mizorewww/course2md/releases/download/v3.0.5/course2md-gui-macos-arm64.dmg)，把 **course2md** 拖入「应用程序」即可，详见 [macOS 指南](https://github.com/mizorewww/course2md/wiki/%E5%AE%89%E8%A3%85%E6%A1%8C%E9%9D%A2%E5%BA%94%E7%94%A8#macos-apple-silicon)。

### Windows（x64）

1. [下载安装程序](https://github.com/mizorewww/course2md/releases/download/v3.0.5/course2md-desktop-windows-x64-setup.exe)并运行。它只为当前用户安装，不需要管理员权限，之后的版本会原地升级。安装程序尚未签名，SmartScreen 会先询问：选择「更多信息 → 仍要运行」。
2. 从「开始」菜单打开 **course2md**。应用已包含 `ffmpeg`、`yt-dlp`、`aria2`、`uv`（Intel NPU 识别）和用于显卡（Vulkan）与 CPU 识别的 `llama-server`。显卡和 CPU 识别还需要 [Microsoft Visual C++ 运行库](https://aka.ms/vs/17/release/vc_redist.x64.exe)；缺少时，「运行检查」会提示并给出安装程序链接。

不想安装时，可[下载便携版 ZIP](https://github.com/mizorewww/course2md/releases/download/v3.0.5/course2md-desktop-windows-AMD64.zip)，**完整解压**到固定文件夹，打开其中的 **course2md-desktop.exe**，其他文件保持在同一目录。卸载会保留设置、已下载的模型和笔记。

### Arch Linux / CachyOS（x86_64）

```sh
yay -S course2md-gui-bin
```

（或 `paru -S course2md-gui-bin`）。这会安装应用、系统的视频工具和图形库；显卡需要可用的 Vulkan 驱动，详见 [Linux 指南](https://github.com/mizorewww/course2md/wiki/%E5%AE%89%E8%A3%85%E6%A1%8C%E9%9D%A2%E5%BA%94%E7%94%A8#arch-linux--cachyos)。

### Ubuntu 及其他 Linux（x86_64）

[下载 tar.gz](https://github.com/mizorewww/course2md/releases/download/v3.0.5/course2md-desktop-linux-x86_64.tar.gz)，按 [Linux 指南](https://github.com/mizorewww/course2md/wiki/%E5%AE%89%E8%A3%85%E6%A1%8C%E9%9D%A2%E5%BA%94%E7%94%A8#其他-linux-x64)安装图形库，解压后运行 `./course2md-desktop`。基于 Ubuntu 24.04 构建，已内置 `ffmpeg`、`yt-dlp`、`uv` 和 `llama-server`（显卡识别使用系统的 Vulkan 驱动）。

Intel Mac 和 Linux ARM64 暂无桌面应用，可以使用[命令行工具](#命令行工具)。

## 开始使用

1. 打开 **course2md**，按引导选择语音识别方式，可选连接 AI 服务和 Bilibili，再下载识别模型（1–2.4 GB，只需一次）。
2. 如有缺失，「设置 → 关于应用 → 运行检查」会提示需要安装的工具。
3. 在「主页」粘贴链接或拖入视频，确认预览后点击「开始转换」，完成的笔记出现在「笔记库」。

笔记保存在默认笔记库，可在「设置 → 存储」添加其他文件夹。界面语言默认跟随系统，可在「设置 → 外观 → 界面语言」修改。更多见[首次使用指南](https://github.com/mizorewww/course2md/wiki/%E5%AE%89%E8%A3%85%E6%A1%8C%E9%9D%A2%E5%BA%94%E7%94%A8#首次启动)。

## 常见问题

**转换时提示缺少 `ffmpeg`。**下载的应用把自带的 `ffmpeg` 放在 `course2md-desktop` 旁边，请完整解压或重新安装整个安装包。命令行工具和 Arch 软件包使用系统的 `ffmpeg`，需要先安装（macOS 用 `brew install ffmpeg`，Windows 用 `winget install --id Gyan.FFmpeg -e`，Linux 用系统包管理器）。「设置 → 关于应用 → 运行检查」（CLI 用 `course2md doctor`）会显示每个工具的来源。

**Bilibili 视频失败或清晰度低。**在「设置 → 服务与账号 → Bilibili 账号」扫码登录，也可以用密码或短信验证码登录。

**YouTube 要求登录。**在「设置 → 服务与账号 → YouTube 账号」选择已登录 YouTube 的浏览器。打开 YouTube 视频时由 yt-dlp 读取该浏览器的 Cookie，course2md 不保存这些 Cookie。用账号下载可能让 YouTube 限制这个账号，请适度使用。

**模型有多大，保存在哪里？**Apple 芯片约 1–2.3 GB（`~/Library/Caches/qwen3-speech/`），其他平台约 2.4 GB（`~/.cache/course2md/models/`）。系统地区或时区为中国大陆时从国内镜像（ModelScope / hf-mirror.com）下载，其他地区以镜像作为备用。可用 `HF_ENDPOINT` 直接指定地址；设置 `COURSE2MD_IP_LOOKUP=1` 后，course2md 会向公共服务查询所在国家，这会把你的 IP 地址发送给这些服务。下载中断后可以续传，GPU/CPU 模型另按 SHA-256 校验。

**怎样使用千问语音识别（`qwen3-asr-flash`）？**在「设置 → 服务与账号」添加语音服务，服务类型选「千问语音识别（如 qwen3-asr-flash）」，接口地址填 `https://maas.qianwenaiapi.com/compatible-mode/v1`（或阿里云百炼所在地域的 `…/compatible-mode/v1` 地址），模型填 `qwen3-asr-flash`，再填 API Key。千问不以「专用转写」或「多模态对话」方式提供这个模型：它只接收音频本身，course2md 按千问的格式发送，每段音频不超过两分钟，远低于单次请求的上限（5 分钟、10 MB）。命令行工具在 `config.toml` 中设置：

```toml
[defaults]
provider = "api"

[asr_api]
mode = "qwen-chat"
base_url = "https://maas.qianwenaiapi.com/compatible-mode/v1"
model = "qwen3-asr-flash"
# 密钥：COURSE2MD_ASR_API_KEY
```

**从 1.7 升级后，旧笔记在哪里？**1.x 生成的笔记仍以 `course.md` / `course.html` 保存在原目录，可以用任意编辑器或浏览器打开，但 2.0 的笔记库只列出 2.0 生成的笔记。已下载的模型、Bilibili 登录和 CLI 的 `config.toml` 继续可用；识别方式和 AI 服务需要在首次引导中重新设置。

更多解答见[故障排查](https://github.com/mizorewww/course2md/wiki/%E6%95%85%E9%9A%9C%E6%8E%92%E6%9F%A5)。

## 命令行工具

习惯终端或脚本？`course2md` 命令行工具完成同样的转换，可以和桌面应用同时安装。两者共用 Bilibili、YouTube 和 ChatGPT 登录以及已下载的语音模型，各自保存设置。

```sh
curl -fsSL https://raw.githubusercontent.com/mizorewww/course2md/main/install.sh | bash   # macOS / Linux，安装到 ~/bin
brew install mizorewww/tap/course2md                                                      # 或 Homebrew
yay -S course2md-bin                                                                      # 或 Arch
```

需要 `ffmpeg`；处理在线链接还需要 `yt-dlp`（安装脚本会在缺失时安装），装有 `aria2` 时模型多线程下载。非 Apple 系统在本机识别还需要 `llama-server`。用 `course2md doctor` 检查。

```sh
course2md ./lecture.mp4                        # 本地文件
course2md https://www.youtube.com/watch?v=…    # 或 YouTube / Bilibili 链接
course2md ./lecture.mp4 -o ./notes             # 指定笔记保存位置
```

第一次转换没有字幕文件的本地视频时，会询问用什么方式识别语音。每个视频一份笔记，即输出目录下的 `<网站>/<编码>/` 文件夹（本地文件是 `local/<编码>/`）；编码根据视频生成，命令完成时会显示完整路径。再次转换同一视频会直接替换这份笔记（你手动改过的 `course.md` 会以 `course.edited.md` 保留在旁边），新的转换失败时原笔记保持不变。处理中的数据放在笔记旁的 `.course2md/` 里。

识别模型不会在未经询问时下载。转换需要的模型尚未下载时，CLI 会说明模型名称、大小和保存位置，并询问 `[y/N]`；没有终端时（管道、脚本、`--json`、`--quiet`）直接停止，退出码为 1（`--json` 的错误代码为 `model_required`）。可先运行 `course2md models prepare --provider … --model …` 准备模型，或加 `--download-models`（或设置 `COURSE2MD_DOWNLOAD_MODELS=1`）允许本次下载。这样停止的转换在模型就绪后从中断处继续。

| 命令 | 用途 |
| --- | --- |
| `course2md --login bilibili` / `--logout bilibili` | 扫码登录 Bilibili（`--method password` 或 `sms` 改用密码或短信验证码）/ 清除保存的登录 |
| `course2md --login youtube` / `--logout youtube` | 使用浏览器中的 YouTube 登录（`--browser chrome`，指定配置文件用 `--browser "chrome:Profile 1"`）/ 停止使用 |
| `course2md --login ollama` / `--login codex` | 使用本地 Ollama 服务 / 通过 Codex 登录使用 ChatGPT 订阅 |
| `course2md doctor` | 检查依赖、识别后端和配置 |
| `course2md models list` / `models prepare` | 检查已下载模型 / 预先下载模型 |
| `course2md llm setup` / `llm status` / `llm disable` | 配置、查看或关闭 AI 校对 |
| `course2md summarize ./notes` | 为已有笔记生成 AI 摘要 |
| `course2md config init` / `config show` | 生成配置模板 / 显示设置 |

CLI 的设置保存在 `~/.config/course2md/config.toml`（Windows 为 `%APPDATA%\course2md\config.toml`），命令行参数优先。`course2md remove` 清除 CLI 的 AI 服务设置和 ChatGPT 登录。`--lang en|zh-Hans|zh-Hant|ja`（或 `COURSE2MD_LANG`）设置语言；`--json` 输出固定为简体中文，便于脚本使用。详见 `<命令> --help` 和 [CLI 指南](https://github.com/mizorewww/course2md/wiki/CLI-%E6%8C%87%E5%8D%97)。

## 帮助与参与

[全部文档（Wiki）](https://github.com/mizorewww/course2md/wiki) · [升级与卸载](https://github.com/mizorewww/course2md/wiki/%E5%AE%89%E8%A3%85%E6%A1%8C%E9%9D%A2%E5%BA%94%E7%94%A8#升级与卸载) · [故障排查](https://github.com/mizorewww/course2md/wiki/%E6%95%85%E9%9A%9C%E6%8E%92%E6%9F%A5) · [反馈问题](https://github.com/mizorewww/course2md/issues) · [发布说明](https://github.com/mizorewww/course2md/releases)

开发者：[参与贡献](AGENTS.md) · [桌面开发](desktop/README.md) · [crate 结构](docs/CRATES.md) · [引擎架构](docs/DESIGN.md) · [性能基准](docs/BENCHMARKS.md) · [发布流程](docs/PACKAGING.md) · [更新日志](CHANGELOG.md)

course2md 以 [MIT 许可证](LICENSE)发布。
