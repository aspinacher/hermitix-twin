# v0.16.26 发布说明（2026-12-14）

## 虚拟鼠标端到端恢复（真机实测全绿）

**关键修复：设备栈回归正统 HID minidriver 形态。**

- devnode `Service = mshidumdf` —— HID 传递驱动，负责注册 HID 设备接口
- devnode `LowerFilters = WUDFRd` —— UMDF 反射器，加载随包驱动 DLL
- 架构依据：微软《Creating WDF HID Minidrivers》—— HID minidriver 是 MsHidUmdf.sys 之下的 lower filter

此前一版曾照虚拟显示器（IddCx）的形态改设备栈，导致「设备状态 OK 但驱动 DLL 从不被加载」→
HID 子设备 Unknown → 用户被报「未找到虚拟鼠标设备」。本版已完整回退该错误改动。

**真机实测**：

```
vmouse probe      → 虚拟鼠标设备在线
vmouse selftest   → 打开成功，移动 + 滚轮 + 五键全部通过
PnP               → 新出现 Mouse 类子设备（Status OK），Windows 已识别为鼠标
```

## 虚拟显示器：装好屏不再被报「生效后端: 无」

后端探测原先只认帧通道命名对象，而帧通道要在「开启共享、系统投递第一帧」后才创建
（安装阶段必然离线，属设计正常态）→ 装好屏的用户被误报不可用。
本版增加 PnP devnode 兜底判定。实测：

```
vdd list → 生效: zako   zako available=true displays=1
vdd info → 生效后端: ZakoVDD（自研）→ 可用（1 块虚拟屏）
```

## 提权链路：不再「说解决了但什么都没做」

1. **假成功根治**：驱动操作等到子进程结束不算完成——必须看到结果文件真的落盘，
   否则退出码 1 并明说「提权通道未真正执行（ShellExecute runas 返回成功但目标程序未运行）」。
2. **自举提权降级链**：当本机 runas 通道失效时，非提权进程也能完成驱动运维——
   经「已注册的计划任务 → 干净进程树 → runas」全链实测可用（安装十步全部成功回传）。
3. **随包 driver-fix-admin.bat**：右键以管理员身份运行，一键完成
   「建虚拟屏 → 装虚拟鼠标 → 复检」，幂等可反复运行。

## 远程玩游戏相关验证

- 锁屏画面采集：进程内直抓安全桌面成功（1600x900 JPEG，内容为锁屏画面）——
   这正是 RDP / 锁屏远程场景必须具备的能力。
- 键鼠回传：HID 五键 + 移动 + 滚轮全部实测通过。

## 质量门禁

- cargo test 单线程 428 passed / 0 failed / 2 ignored；clippy 0 warning；fmt exit 0
- 证据文档：docs/交付成果/专题-驱动与远程游戏-验证报告-2026-12-14.md
