[English](README.md) | [Español](README.es.md) | 简体中文

<p align="center">
  <img src=".github/assets/logo.svg" width="72" alt="GpuVM logo">
</p>

<h1 align="center">GpuVM</h1>

<p align="center">
  使用你自己 GPU 的 Windows 10/11 虚拟机 —— 一键创建、启动并串流。
</p>

<p align="center">
  <a href="https://github.com/alenj0x1/gpuvm/releases"><img src="https://img.shields.io/github/v/release/alenj0x1/gpuvm?label=version" alt="Version"></a>
  <a href="https://gpuvm.alenj.dev/"><img src="https://img.shields.io/badge/website-gpuvm.alenj.dev-2f5bd3" alt="Website"></a>
  <a href="https://gpuvm.alenj.dev/docs/"><img src="https://img.shields.io/badge/docs-English%20%7C%20Espa%C3%B1ol%20%7C%20%E7%AE%80%E4%BD%93%E4%B8%AD%E6%96%87-2f5bd3" alt="Documentation"></a>
  <a href="CHANGELOG.md"><img src="https://img.shields.io/badge/changelog-latest-6b6e75" alt="Changelog"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-2f9e6a" alt="MIT license"></a>
</p>

<p align="center">
  <a href="https://github.com/alenj0x1/gpuvm/releases/latest"><b>下载 Windows 版</b></a> · <a href="https://gpuvm.alenj.dev/">官网</a> · <a href="https://gpuvm.alenj.dev/docs/">文档</a>
</p>

<p align="center">
  <img src=".github/assets/home-en-dark.webp" alt="GpuVM 首页：正在使用的机器以全息方块的形式显示在它的空间里，旁边是占用情况">
</p>

## 它能做什么

- **每台机器都是一个全息影像。** 每台机器都以玻璃方块内的全息影像呈现：主板、处理器、内存、显卡和磁盘，各部件工作时会亮起闪电，并在你保存之前就跟随你的改动变化。你可以旋转、缩放和装饰它：专属颜色、环绕玻璃的 LED 灯牌、贴纸和积木人偶。
- **各有世界观的空间。** 按用途给机器分组；每个空间都有自己的世界（工作室、主板，或白天/傍晚/夜晚的积木世界），首页一次只显示一个空间。你可以把机器拖到其他空间，并按喜欢的顺序排列。
- **等待时的小游戏。** 四款小游戏可以在机器的空间里游玩（*Overclock*、*Bit by bit*、*Stack* 和 *Cache*），你的机器就是飞船，可单人也可组队。
- **简体中文、英语和西班牙语。** 整个应用、托盘以及服务返回的内容都会跟随 Windows 语言，或在“设置”中选择。
- **在任何 Windows 版本中都能让虚拟机用上你的 GPU。** GPU 半虚拟化（GPU-PV）把宿主机 GPU 共享给虚拟机，虚拟机运行与宿主机相同的驱动。无需直通，也无需第二块显卡。机器运行在 Windows 的主机计算服务（HCS）之上，只需要虚拟机平台（GpuVM 会帮你启用），因此 Windows 家庭版也能用。
- **一键打开。** “开机并打开”会启动虚拟机、等待 Windows、修正会话和显示器、配对查看器并打开由 GPU 绘制和编码（Sunshine + NVENC）的画面，带声音。已开机的机器约 14 秒出画面，再次打开约 3 秒。
- **AI 智能体可以使用你的机器。** GpuVM 是一个 MCP 服务器：Claude Code 可一键连接，任何 MCP 客户端都能在一台一次性 Windows 机器中以标准用户身份工作，而你可以在画面上看到它的光标、点击和按键。点一下即可接管；管理员权限、网络和文件都在 GpuVM 中批准，而不是在聊天里，且每次会话都有记录。
- **GpuVM 自带的查看器。** 基于 Moonlight，可在应用内或全屏显示机器画面。**首页**（或 Ctrl+Alt+Shift+H）会保持机器连接，再次打开直接回到画面。显示画面期间应用的动画会停止，把 GPU 让给机器。
- **侧边面板。** Ctrl+Alt+Shift+G 在画面旁打开小组件面板：机器、操作、画面数据、文件、剪贴板、捕获、时钟、游戏和天气，可用**编辑**自由排列。
- **不需要 Hyper-V，不需要 PowerShell，速度很快。** 安装包 47.8 MB（原先 125.6 MB），应用查询响应 0–15 毫秒，机器启动中位数 0.8 秒，从模板复制一台 0.7 秒，新建 20 GB 共享磁盘 0.75 秒。
- **低延迟，跟随显示器刷新率。** 从按键、点击、移动鼠标或手柄按键到画面变化，在 120 FPS 及以上约 16.6 毫秒，仅比本机游玩多约 11 毫秒。虚拟机按显示器刷新率串流，垂直同步不会增加延迟，卡顿减半。
- **每台机器一种用途。** 游戏、电影与视频或办公会设定帧率、垂直同步、帧节奏和鼠标模式；编解码器、画质等可按机器单独调整。
- **游戏模式。** 一个开关即可为机器优化 Windows：帧直达 GPU、处理器不休眠、OpenGL 和 Vulkan 走 GPU，以及 NVIDIA DLSS。
- **手柄。** 连接到电脑的手柄会以 Xbox 360 手柄的形式进入虚拟机（ViGEmBus，由 GpuVM 安装）。
- **自我修复。** 宿主机驱动变化时会重新复制 GPU 驱动，把 Windows 会话放回 GPU 显示输出，并让显示分辨率与画面匹配。
- **不用安装器也能创建机器。** 选择官方 Windows ISO 和配置：映像会直接应用到磁盘并完成无人值守设置。
- **状态与选项。** 实时显示 CPU、内存和 GPU 占用；每台虚拟机的处理器、内存、磁盘和串流质量都可调整。
- **库。** 你自己的配置（处理器、内存、GPU、磁盘、ISO、应用、画面打开方式）、删除虚拟机后保留下来的磁盘，以及用过的 ISO。
- **模板与共享磁盘。** 把一台虚拟机保存为模板，几秒钟就能在其上创建新机器，并在后台保持更新；把游戏库放在可在虚拟机之间迁移的共享磁盘上，可从电脑的 Steam 库导入。
- **干净的 Windows。** 选择清理级别（隐私、无额外应用、最精简）以减少遥测、广告、建议、Copilot 和预装应用，同时不会改动 Defender、Windows Update 或防火墙。
- **一步安装应用。** 16 款应用（游戏平台、浏览器、影音、Discord、7-Zip、WinRAR、Proton VPN），带搜索和分类，只有在发布者签名或哈希匹配时才会装入虚拟机。
- **画面中的管理员提示。** 虚拟机里的 Windows 管理员提示会显示在画面中，用鼠标或键盘即可回应；对于你没在看的机器，GpuVM 会以带“允许”和“拒绝”的卡片提示，且只能从你的电脑上回应。连接后几秒即出画面，独占全屏的游戏也一样。
- **文件、剪贴板和捕获。** 把文件拖到画面上即可复制进虚拟机，保留最近 8 次复制以便粘贴，还可以用快捷键截图、录制或保存最近 30 秒。
- **还原点、一次性机器、导出。** 约一秒即可恢复到还原点；打开模板的一次性副本，关机即删；把机器打包成单个 `.gpuvm` 文件迁移到另一台电脑。
- **每台机器独立密码锁。** 在 Windows 专业版、企业版或教育版上，机器可以存放在独立的 BitLocker 加密磁盘中，连同其还原点、捕获和设置：只有你的密码（Argon2id）或其 48 位恢复密钥才能打开。关机、退出 GpuVM、锁定 Windows 会话或电脑睡眠时，以及超过你设定的空闲时间后都会上锁；上锁后只显示名称和图标，对其的所有命令、代理程序和控制台调用都会被拒绝。
- **与宿主机隔离。** 应用以非管理员权限运行，查看器运行在独立的 AppContainer 中，每台机器有独立的配对标识和网络过滤，只能访问自己机器的画面；运行机器的是只有 GpuVM 自身应用才能调用的 Windows 服务，删除时会弹出 Windows 管理员确认框。隔离的机器可以上网，但无法访问你的电脑、局域网、路由器、网络的公网地址以及其他机器；即使允许访问局域网的机器也无法访问你的电脑，这层限制在虚拟机外部强制执行。GpuVM 从不跟随虚拟机磁盘中留下的链接。每个模板副本都有自己随机的 Windows 密码，只有应用能显示。剪贴板只能从电脑到虚拟机，绝不反向。
- **GPU 按机器授权。** 共享 GPU 会让机器与电脑的显卡驱动通信，因此每台机器单独选择：你自己的机器默认共享，一次性机器和智能体机器默认使用基础图形（除非你主动选择），只有通过应用窗口才能把 GPU 授权给已存在的机器。若 Windows 未安装 2026 年 7 月的共享 GPU 安全更新（CVE-2026-50382），任何机器都不会获得共享 GPU。
- **诊断报告。** **设置 → 服务 → 保存报告**会把应用和服务的日志汇总到一个文本文件，反馈问题时附上。

<p align="center">
  <img src=".github/assets/agents-en-dark.webp" alt="智能体：智能体正在工作、它做了什么及其控制项、交付的文件和会话历史">
</p>

<p align="center">
  <img src=".github/assets/personalize-en-dark.webp" width="49%" alt="个性化机器：颜色、LED 灯牌、贴纸和摆件">
  <img src=".github/assets/options-en-dark.webp" width="49%" alt="画面与控制：用途类型、帧率及其他">
</p>

<p align="center">
  <img src=".github/assets/create-en-dark.webp" width="49%" alt="创建机器：左侧分区，右侧摘要">
  <img src=".github/assets/games-en-dark.webp" width="49%" alt="机器空间里的小游戏">
</p>

<p align="center">
  <img src=".github/assets/library-en-dark.webp" width="49%" alt="库：以卡片显示的配置、模板、磁盘和 ISO">
  <img src=".github/assets/settings-en-dark.webp" width="49%" alt="带主题与强调色实时预览的设置界面">
</p>

## 系统要求

- Windows 10 或 11，64 位，任意版本（家庭版、专业版、企业版、教育版、工作站专业版）。
- 已在 BIOS/UEFI 中开启虚拟化。
- Windows 的虚拟机平台：如果未开启，GpuVM 会提示开启，然后要求重启。
- 一块使用 WDDM 2.5 或更高版本驱动的 GPU，且 Windows 能将其共享给虚拟机（GPU-PV；已在 NVIDIA GeForce RTX 4060 上测试）。
- 电脑上的一个管理员账户。
- 一份官方 Windows 10 或 11 ISO。
- 仅密码锁功能需要：Windows 专业版、企业版或教育版（BitLocker）。

## 安装

从 [Releases](https://github.com/alenj0x1/gpuvm/releases) 下载 `GpuVM_x.y.z_x64-setup.exe` 并运行。GpuVM 会为所有用户安装到 Program Files，并安装 **GpuVM** 服务来运行机器，不需要 PowerShell。应用本身无需管理员权限即可打开；删除机器或磁盘时会弹出 Windows 管理员确认框。会变化的数据（下载的组件、代理程序数据）存放在 `%ProgramData%\GpuVM`。

## 快速开始

1. 打开 GpuVM，点击**创建机器**：填写名称、Windows ISO、配置、Windows 用户名和密码。
2. 等待就绪；Windows 会在几分钟内自行完成设置。
3. 点击**打开**。就绪后机器画面会在 GpuVM 内打开。
4. 想让 Claude Code 使用机器，点击**智能体 → 连接**，然后用自然语言告诉它，例如：*拿一台一次性 GpuVM 机器，把我的应用在上面跑一下试试*。

GpuVM 支持简体中文、英文和西班牙语：默认跟随 Windows 语言，也可以在 **设置 → 外观 → 语言** 中固定。

## 文档

完整指南、CLI 参考、架构与故障排查：**[gpuvm.alenj.dev/docs](https://gpuvm.alenj.dev/docs/)**（英文和西班牙语；前几页另有简体中文）。

## 工作原理

| 组件 | 作用 |
|---|---|
| `app/` | 桌面应用（Tauri 2 + React），无需提权，以及 `gpuvm` 控制台。`app/host` 是 GpuVM 服务（`gpuvm-host.exe`）：位于命名管道之后，其工作进程执行应用和控制台的所有命令（`app/host/src/commands`：创建、配置、驱动同步、串流、智能体机器），并在主机计算服务上运行机器（`app/host/src/hcs`）。 |
| `guest/` | 在虚拟机内运行的脚本：首次启动、优化、串流、显示分辨率、管理员提示、GpuVM 代理程序。 |
| `profiles/` | 带继承关系的 JSON 配置（`balanced`、`max-performance`）。 |
| `streaming/components.json` | 按版本和 SHA-256 固定的第三方组件。 |
| `viewer/` | GpuVM 的查看器，构建自独立的 [gpuvm-viewer](https://github.com/alenj0x1/gpuvm-viewer) 仓库，由安装器打包。 |
| `labs/` | 每个决策背后的实测数据。 |

## 开发

```powershell
npm --prefix app install
npm --prefix app run dev          # 浏览器中带示例数据的界面（?mock=empty、?mock=noservice、?vms=30）
npm --prefix app run i18n         # 每个英语文本都有对应的西班牙语和简体中文（app/src/i18n/es、app/src/i18n/zh）
node tools/screenshots/shoot.mjs  # README、文档与官网的截图（需要 :1430 上的开发服务器）
npm --prefix app run installer    # 在 app/src-tauri/target/release/bundle/nsis/ 生成安装包
cargo test --manifest-path app/host/Cargo.toml       # 服务测试
cargo test --manifest-path app/src-tauri/Cargo.toml  # 应用测试
python tests/layers.py            # 快速测试层：示例数据上的界面、假 Hyper-V 上的服务、MCP 契约（GitHub 会在每个 pull request 上运行）
pwsh -File tests/real/run.ps1     # 真实层：已安装应用在真实机器上运行（需提权；发版需要全部测试层）
npm --prefix docs run dev         # 文档站
node scripts/site/changelog.mjs   # 官网（site/）：根据更新日志生成“新变化”
npm --prefix app run build:embed  # 官网：应用的实时组件（site/assets/embed.js）
python scripts/release.py 1.0.0   # 发版：更新日志、版本号、提交与打标签（--dry-run、--next）
```

在发布之前，改动写在 `CHANGELOG.md` 的 **Unreleased** 和 `CHANGELOG.es.md` 的 **Sin publicar** 下。

控制台覆盖相同的功能：`gpuvm check`、`new`、`list`、`sync-driver`、`set`、`remove`、`start`、`call` 等，位于 `C:\Program Files\GpuVM`（详见文档）。

## 第三方组件

GpuVM 会在虚拟机内下载并安装以下组件，均经 SHA-256 校验：

- [Sunshine](https://github.com/LizardByte/Sunshine)（GPL-3.0）—— 游戏串流主机。GpuVM 的自有构建 [gpuvm-sunshine](https://github.com/alenj0x1/gpuvm-sunshine)（GPL-3.0，含 Windows.Graphics.Capture 辅助程序）随安装器附带并覆盖其自带版本。
- [Virtual Display Driver](https://github.com/VirtualDrivers/Virtual-Display-Driver) —— 由 GPU 绘制的虚拟显示器。
- [nefcon](https://github.com/nefarius/nefcon) —— 驱动安装器。
- [usbip-win2](https://github.com/vadimgrn/usbip-win2)（BSD-2-Clause）—— 带 Microsoft 签名驱动的 USB/IP 客户端；它在虚拟机内接入 GpuVM 自有的 USB 扬声器。
- [ViGEmBus](https://github.com/nefarius/ViGEmBus)（BSD-3-Clause）—— 虚拟手柄总线驱动，用于查看器转发的手柄。

GpuVM 的代理程序附带 [Wintun](https://www.wintun.net/) 0.14.1（WireGuard LLC，未修改，按其预编译二进制许可），隔离的机器通过 GpuVM 的中继上网。

在宿主机上，GpuVM 的查看器基于 [Moonlight](https://github.com/moonlight-stream/moonlight-qt)（moonlight-qt，GPL-3.0）。其分支保存在独立的 [gpuvm-viewer](https://github.com/alenj0x1/gpuvm-viewer) 仓库（`gpuvm` 分支），遵循 GPL-3.0，由安装器打包。

应用目录显示每款应用自己的图标，图标取自其官方安装包或网站；图标和名称是其所有者的商标，仅用于标识对应应用。

## 更新日志

见 [CHANGELOG.md](CHANGELOG.md)。

## 许可

[MIT](LICENSE)。第三方组件保留各自的许可。