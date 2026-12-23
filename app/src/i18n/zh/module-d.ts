export default {
} as Record<string, string>;

export const patterns: [RegExp, string][] = [
  [/^Disk: A disposable machine needs (\d+) GB free on (.+) besides what is reserved for the other machines; there are (\d+) GB\.$/, "磁盘：除为其他机器保留的空间外，一次性机器还需要在 $2 上有 $1 GB 可用；当前只有 $3 GB。"],
  [/^GPU: There's no GPU matching '(.+?)'\.$/, "GPU：没有匹配“$1”的 GPU。"],
  [/^Space: (.+?) GB free on (.+?); about (.+?) GB are needed$/, "空间：$2 上可用 $1 GB；大约需要 $3 GB"],
  [/^Space: The drive for (.+) doesn't exist$/, "空间：$1 所在的驱动器不存在"],
  [/^The machine '(.+?)' has no disk\.$/, "机器“$1”没有磁盘。"],
  [/^The machine was imported but couldn't turn on: (.+)$/, "机器已导入，但无法开机：$1"],
  [/^Couldn't delete the disposable machine '(.+?)': (.+)$/, "无法删除一次性机器“$1”：$2"],
  [/^Couldn't delete (.+?): (.+)$/, "无法删除 $1：$2"],
  [/^Argument not allowed: (.+)$/, "不允许的参数：$1"],

  [/^The Host Compute Service didn't answer \((.+?)\); '(.+?)' isn't deleted now\.$/s, "主机计算服务没有响应（$1）；现在不会删除“$2”。"],
  [/^The Host Compute Service didn't answer \((.+?)\); no disposable machine is deleted now\.$/s, "主机计算服务没有响应（$1）；现在不会删除任何一次性机器。"],
  [/^There's no machine called '(.+?)'\.$/s, "没有名为“$1”的机器。"],
  [/^'(.+?)' isn't a disposable machine; it isn't deleted this way\.$/s, "“$1”不是一次性机器；不能用这种方式删除。"],
  [/^'(.+?)' is running: turn it off first\.$/s, "“$1”正在运行：请先将其关机。"],
  [/^'(.+?)' is paused: turn it off first\.$/s, "“$1”已暂停：请先将其关机。"],
  [/^'(.+?)' is saved: turn it off first\.$/s, "“$1”已保存：请先将其关机。"],
  [/^'(.+?)' is (.+?): turn it off first\.$/s, "“$1”当前状态为 $2：请先将其关机。"],
];