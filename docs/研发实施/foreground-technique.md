# 锁屏证据与 GUI 自动化技术要点（2026-12-15）

## 一、锁屏期间驱动在线性实测

本机锁屏状态下（LogonUI 存活）连续采样，`.workbuddy/lockscreen-evidence.log`：

```
[16:09:33] LOCKED | vdd: OK: pong device=\\?\root#zakovdd#0000#{...} | vmouse: 虚拟鼠标设备在线
[16:09:44] LOCKED | vdd: OK: pong ... | vmouse: 虚拟鼠标设备在线
[16:10:31] LOCKED | vdd: OK: pong ... | vmouse: 虚拟鼠标设备在线   // 连续 12 轮
```

结论：**锁屏不打断 ZakoVDD 控制接口与虚拟鼠标**。这是「RDP 登录时看到锁屏画面」
的前提条件（此前 0.16.30 已把拓扑判据修到「就绪 · 克隆拓扑」）。

## 二、为什么 SendKeys / 鼠标点击对 app 全部无效

现象：app 窗口在前台可见（PrintWindow 能抓到画面），但 {TAB}、%{DOWN}、
SetCursorPos+mouse_event 都毫无效果。

根因（两层）：
1. **系统处于锁屏态**（GetForegroundWindow 的所有者是 `LockApp`）——Windows 安全设计，
   锁屏时输入不投递给应用；
2. 未锁屏时 **pwsh 窗口自己占着前台**，而 Windows 前台锁只允许前台进程调
   SetForegroundWindow 生效。

## 三、已验证可用的置前台技术

`AttachThreadInput(appTid, myTid, true)` → `BringWindowToTop` → `ShowWindow(SW_SHOW)` →
`SetForegroundWindow` →（操作完）`AttachThreadInput(..., false)` 解除。
实测 `attach=True`，随后前台所有者变为预期进程。

注意：**锁屏态下此法也无效**（输入仍被 LockApp 收走），必须先在解锁状态操作。

## 四、配对码 60 秒轮换的干扰

主机配对码默认 60 秒自动轮换。这会让「逐步骤截图确认」类操作必然失效
（我一度把配对码自动变化误判为点击生效）。做连接类验证必须：
**同一段连续脚本内完成「读 PIN → 选设备 → 输 PIN → 连接」**，不要中间等人。

## 五、遗留

- 「点回环条目」手势仍**未自动化**：需要解锁状态 + 连续脚本。
  已固化为 `scripts/dual_instance_e2e.sh`（起双实例 + 落 PIN + 开回环入口）。
- RDP 会话下端到端画面：需真实 RDP 连接（本机无）。

