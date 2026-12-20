export default {
  "This edition of Windows has no BitLocker, which the lock uses: it needs Windows Pro, Enterprise or Education.": "此版本的 Windows 没有锁定功能所需的 BitLocker：需要 Windows 专业版、企业版或教育版。",
  "Shutting the machine down": "正在关闭机器",
  "Moving the machine into its vault": "正在加密其磁盘",
  "Locking it": "正在锁定",
  "Moving the machine out of its vault": "正在解密其磁盘",
  "Wrong password.": "密码错误。",
  "Too many wrong tries: wait before trying again.": "错误次数过多：请稍后再试。",

  "The attached vault has no disk number.": "所挂载的加密磁盘没有磁盘编号。",
  "not a GpuVM vault header": "不是 GpuVM 加密磁盘头",
  "vault header without a version": "加密磁盘头缺少版本",
  "unknown passphrase encoding": "未知的密码编码",
  "unknown key derivation": "未知的密钥派生",
  "vault header: key derivation costs out of range": "加密磁盘头：密钥派生开销超出范围",
  "vault header: bad salt": "加密磁盘头：盐值无效",
  "vault header too large": "加密磁盘头过大",
  "The password must have between 1 and 1024 bytes.": "密码长度必须在 1 到 1024 字节之间。",
  "That file can't be written.": "无法写入该文件。",
};

export const patterns: [RegExp, string][] = [
  [/^'(.+)' is locked: it can only be deleted together with its disk \(everything in it is lost for good\), or unlocked first\.$/, "“$1”已锁定：只能连同它的磁盘一起删除（其中所有内容都将永久丢失），或者先解锁。"],
  [/^'(.+)' has a lock: take the lock off to rename it\.$/, "“$1”已加锁：请先解除锁定再重命名。"],

  [/^mount the vault on (.+?): (.+?)$/s, "无法将加密磁盘挂载到 $1：$2"],
  [/^unmount the vault from (.+?): (.+?)$/s, "无法卸载 $1 上的加密磁盘：$2"],
  [/^vault header version (.+?) is newer than this GpuVM$/s, "加密磁盘头版本 $1 比此 GpuVM 版本更新"],
  [/^vault header: bad (.+?)$/s, "加密磁盘头：$1 无效"],
  [/^vault header: (.+?)$/s, "加密磁盘头：$1"],
  [/^key derivation: (.+?)$/s, "密钥派生：$1"],
  [/^The recovery key couldn't be saved: (.+?)$/s, "无法保存恢复密钥：$1"],
];