export default {
  "Copying the GPU driver to the machine": "正在把 GPU 驱动复制到机器",
  "Sunshine encodes in software (the machine has no GPU)": "Sunshine 使用软件编码（该机器没有 GPU）",
  "Sunshine encodes on the GPU again": "Sunshine 重新使用 GPU 编码",

  "Windows' folder isn't known.": "未知 Windows 文件夹位置。",
  "Updating games mode's files in the machine": "正在更新机器中的游戏模式文件",
  "Override goes with a games mode change made with the machine off.": "Override 需配合在机器关机状态下进行的游戏模式更改。",
} as Record<string, string>;

export const patterns: [RegExp, string][] = [
  [/^Windows on this PC \((.+?)\) lacks the July 2026 security update that closes a way out of a machine through the shared GPU \(CVE-2026-50382\)\. Update Windows to (.+?) or later to give a machine the GPU\.$/,
    "本机（$1）的 Windows 缺少 2026 年 7 月安全更新，该更新封堵了通过共享 GPU 逃出机器的途径（CVE-2026-50382）。请将 Windows 更新到 $2 或更高版本，才能为机器提供 GPU。"],
  [/^GpuVM couldn't read this PC's Windows version, so it can't confirm the July 2026 security update that closes a way out of a machine through the shared GPU \(CVE-2026-50382\)\. No machine gets the GPU\.$/,
    "GpuVM 无法读取本机的 Windows 版本，因此无法确认已安装封堵通过共享 GPU 逃出机器途径（CVE-2026-50382）的 2026 年 7 月安全更新。所有机器都不会获得 GPU。"],
  [/^GpuVM doesn't know which update of Windows build (\d+) closes a way out of a machine through the shared GPU \(CVE-2026-50382\), so no machine gets the GPU\. Use a supported Windows 10 or 11 version, up to date\.$/,
    "GpuVM 不知道 Windows 内部版本 $1 的哪个更新封堵了通过共享 GPU 逃出机器的途径（CVE-2026-50382），因此没有机器获得 GPU。请使用受支持且保持更新的 Windows 10 或 11 版本。"],
  [/^The machine '(.+?)' started without the GPU: (.+)$/, "机器“$1”在未获得 GPU 的情况下启动：$2"],
  [/^(.+?) is running; its GPU changes with it off\.$/, "$1 正在运行；其 GPU 设置需要在关机状态下更改。"],
  [/^(.+?) didn't turn off; its GPU changes with it off\.$/, "$1 未关机；其 GPU 设置需要在关机状态下更改。"],
  [/^The GPU driver couldn't be copied to (.+?) \((.+)\); it is copied the next time you open it\.$/, "无法将 GPU 驱动复制到 $1（$2）；下次打开时会再次复制。"],

  [/^The driver's folder for (.+?) wasn't found in the DriverStore\.$/s, "在 DriverStore 中找不到 $1 的驱动文件夹。"],
  [/^Couldn't update games mode's files in the machine: (.+?)$/s, "无法更新机器中的游戏模式文件：$1"],
  [/^(.+?) is running; games mode changes with it off\.$/s, "$1 正在运行；游戏模式需要在关机状态下更改。"],
  [/^(.+?) didn't turn off; games mode changes with it off\.$/s, "$1 未关机；游戏模式需要在关机状态下更改。"],
  [/^Windows in (.+?) didn't take games mode now \(exit (.+?)\); it is applied at its next start\.$/s, "$1 中的 Windows 现在未能应用游戏模式（退出码 $2）；将在下次启动时应用。"],
  [/^Windows in (.+?) didn't take games mode now \((.+?)\); it is applied at its next start\.$/s, "$1 中的 Windows 现在未能应用游戏模式（$2）；将在下次启动时应用。"],
  [/^'(.+?)' isn't an option of games mode\.$/s, "“$1”不是游戏模式的选项。"],
  [/^A file games mode needs isn't in this GpuVM build \((.+?): (.+?)\)\.$/s, "此 GpuVM 版本缺少游戏模式所需的文件（$1：$2）。"],
  [/^Another machine on the GPU kept changing power for (.+?) s; '(.+?)' goes ahead anyway\.$/s, "另一台使用 GPU 的机器持续改变电源状态达 $1 秒；“$2”仍会继续。"],
  [/^unknown GPU choice (.+?)$/s, "未知的 GPU 选择：$1"],
  [/^(.+?) is running; how its GPU presents changes with it off$/s, "$1 正在运行；其 GPU 呈现方式需要在关机状态下更改"],
  [/^NVIDIA's (.+?) isn't in the machine's Windows: its GPU driver isn't copied\. Update the GPU driver from the machine's menu, then turn games mode on\.$/s, "NVIDIA 的 $1 不在机器的 Windows 中：其 GPU 驱动尚未复制。请从机器菜单更新 GPU 驱动，然后开启游戏模式。"],
  [/^NVIDIA's (.+?) isn't kept beside GpuVM's in the machine's Windows\. Update the GPU driver from the machine's menu, then turn games mode off\.$/s, "NVIDIA 的 $1 未保存在机器 Windows 中 GpuVM 驱动的旁边。请从机器菜单更新 GPU 驱动，然后关闭游戏模式。"],
];