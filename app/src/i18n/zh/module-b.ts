export default {
  "Couldn't read the process's token.": "无法读取进程的令牌。",
  "The Administrators SID isn't valid.": "Administrators SID 无效。",
  "Couldn't tell where a file is; nothing is sent.": "无法确定文件所在位置；未发送任何内容。",
  "Couldn't copy the disk: The base disk ended sooner than expected.": "无法复制磁盘：基础磁盘比预期提前结束。",
  "nothing was receiving": "没有接收方",

  "Couldn't act as your user; nothing is sent.": "无法以你的用户身份操作；未发送任何内容。",
  "Nothing is receiving in the machine.": "机器内没有程序在接收。",
} as Record<string, string>;

export const patterns: [RegExp, string][] = [
  [/^tar still running: (.*)$/s, "tar 仍在运行：$1"],
  [/^That restore point isn't valid: (.+)$/, "还原点无效：$1"],
  [/^The disk (.+) isn't connected to the machine '(.+)'\.$/, "磁盘 $1 未连接到机器“$2”。"],
  [/^The point's disk was already gone \((.+)\)\.$/, "该还原点的磁盘已经不存在了（$1）。"],
  [/^Couldn't create the user's token \((.+)\)\.$/, "无法创建用户令牌（$1）。"],
  [/^Your user can't access (.+); nothing is sent\.$/, "你的用户无法访问 $1；未发送任何内容。"],
  [/^(.+) couldn't be opened \(error (-?\d+)\); nothing is sent\.$/, "无法打开 $1（错误 $2）；未发送任何内容。"],
  [/^(.+) changed while it was being prepared; try again\.$/, "$1 在准备过程中发生了变化；请重试。"],
  [/^(.+) now leads outside the chosen folder; nothing is sent\.$/, "$1 现在指向所选文件夹之外；未发送任何内容。"],

  [/^The copy didn't arrive whole in (.+?) \((.+?) of (.+?) files, (.+?) of (.+?) bytes in (.+?)\)\.$/s, "副本未能完整到达 $1（$3 个文件中的 $2 个，$5 字节中的 $4 个，耗时 $6）。"],
  [/^Couldn't mark the boot configuration to be checked again: (.+?)$/s, "无法把启动配置标记为需要重新检查：$1"],
  [/^(.+?) was still in use; it stays as an empty layer on the merged disk\.$/s, "$1 仍在使用中；它会作为空层保留在合并后的磁盘上。"],
  [/^The point was merged, but (.+?) couldn't be linked to it again: (.+?)$/s, "还原点已合并，但无法将 $1 重新链接到它：$2"],
];