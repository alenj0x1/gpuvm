---
title: 系统要求
description: 运行 GpuVM 需要什么样的电脑。
---

GpuVM 在创建虚拟机之前会替你检查这些项目：`gpuvm check -Profile <profile>`（[CLI](/docs/cli/)）会逐项列出 Ok、Warn 或 Fail，`New-GpuVM` 也会先执行同样的检查。

## 宿主机

- **Windows 10 或 11，64 位，任意版本**：家庭版、专业版、企业版、教育版或工作站专业版。
- **已在 BIOS/UEFI 中开启硬件虚拟化**（Intel VT-x 或 AMD-V）。
- **虚拟机平台。** GpuVM 通过 Windows 的主机计算服务运行机器，所有版本都只需要可选功能**虚拟机平台**（也就是 WSL 2 使用的那个）；如果未开启，应用会帮你启用并要求重启。参见[安装](/docs/zh-cn/install/#虚拟机平台)。
- **一块使用 WDDM 2.5 或更高版本驱动的 GPU**，且 Windows 能够将其共享给虚拟机（GPU-PV），并保持驱动为最新。内置配置会选择名称匹配 `NVIDIA` 的 GPU（[配置](/docs/profiles/)中的 `gpu.match`），Sunshine 使用 NVENC 编码。
- **Windows 需为 GPU 保持最新。** 只有当 Windows 已安装 2026 年 7 月的共享 GPU 安全更新（CVE-2026-50382）且 GpuVM 认识该版本的修复时，机器才能获得 GPU；未安装的机器仍可运行，但使用基础图形。参见[GPU 按机器授权](/docs/architecture/#the-gpu-per-machine)。
- **使用[密码锁](/docs/lock/)**（可选）需要：Windows 专业版、企业版或教育版（带 BitLocker）。其余功能在所有版本上都可用。
- **一个管理员账户。** Windows 只允许管理员创建和控制虚拟机。应用本身不要求提权：**GpuVM** 服务以你账户的管理员权限运行机器，删除机器或磁盘时会弹出 UAC 确认。

## 虚拟机所需资源

- **可用内存：** 虚拟机的内存是固定的，启动时必须是*空闲*内存，而不仅仅是已安装的内存。两个内置配置都使用 8 GB。
- **磁盘空间**（虚拟机文件夹所在驱动器，默认 `C:\GpuVM`）：动态磁盘约需 40 GB，另外每个 ISO 和版本准备 Windows 约需 13 GB；固定磁盘（自定义配置）需要其完整大小再加 10 GB。动态磁盘会随写入增长到设定大小，因此 GpuVM 会把这块空间视为已承诺：新磁盘或扩容只能使用"该驱动器上所有机器磁盘写满后"剩余的空间，并为 Windows 保留 20 GB。
- **网络：** 机器使用 GpuVM 自行创建的网络：每台隔离机器有独立网络，需要访问局域网的机器使用 GpuVM 的共享网络，但它们仍无法访问本机（参见[网络隔离](/docs/architecture/#network-isolation)）。

## Windows 映像

一份官方 Windows 10 或 11 ISO：

- [Windows 11](https://www.microsoft.com/software-download/windows11)
- [Windows 10](https://www.microsoft.com/software-download/windows10)

创建向导会列出“下载”和“桌面”文件夹中的 ISO，也可以浏览选择其他位置的 ISO。