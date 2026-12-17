# Hermitix Twin — Android Kotlin 壳（P9）

单 Activity 经典 View 壳（无 Compose）：设备发现（listHosts 1500ms + 3s 轮询）→ 6 位 PIN 校验 →
connect → startMedia（视频 BGRA8→Bitmap ≤30fps 最新帧槽 / 音频 AudioTrack 48k stereo i16 LE 环形缓冲）→
键鼠/触摸/滚轮回传（sendInput）。行为语义逐条对齐 `platforms/macos/`（其又循鸿蒙 demo），实现独立。

## 构建

```powershell
# 仓库根；前置：双 target release dylib（.localdata\android-env\scripts\build-dylib.ps1 -Profile release）
.\scripts\build-android-apk.ps1 -Jdk17        # assembleRelease（.localdata dev keystore 签名，可安装）
.\scripts\build-android-apk.ps1 -Jdk17 -Debug # 另加 assembleDebug
```

脚本自包含（无机器绝对路径）：JDK（JAVA_HOME 或 .localdata Temurin 17）、ANDROID_HOME（.localdata\sdk）、
JNA 原生库 staging（缺失时自动从 Termux 源拉取）、dev keystore（.localdata，永不入库）。

## 版本栈（2026-12-17 核实，按当前发布说明）

| 组件 | 版本 | 说明 |
|---|---|---|
| AGP | 8.13.2 | 最新稳定 8.x；9.x 新一线主版本，迁移风险高，未采用 |
| Gradle | 8.14.9 | 最新稳定 8.x（wrapper 在 gradle/）；发布说明明示 Java 24 支持 |
| Kotlin | 2.4.21 | KGP；2.5.0 亦测过，见下方补丁说明（版本不是阻塞因素） |
| JDK | Temurin 17.0.21.1 | 机器 JDK 25 被拒："Gradle 8.14.9 cannot compile Kotlin DSL scripts on Java 25" → .localdata\jdk\temurin17 |
| compileSdk / minSdk / targetSdk | 34 / 24 / 34 | 与已装 platform 34 + build-tools 34.0.0 + NDK r26d API-24 linker 对齐 |
| JNA | 5.19.1 | uniffi 0.29 Kotlin 生成物的 FFI 运行层 |

## JNA 在 Android 上的原生库（非 uniffi 缺陷，是平台分发问题）

uniffi 0.29 的 Kotlin 后端经 JNA 调 FFI；JNA 在 Android 上走 `System.loadLibrary("jnidispatch")`
（JNA Native.java:1071-1074，Platform.java 注释「Native libraries on android must be bundled with
the APK」）。Maven `jna` jar 只带桌面平台原生库（linux-* 为 glibc 构建，Bionic ABI 不兼容），因此：

- `libjnidispatch.so`：Termux 官方源 jna **5.19.1-2** deb（与 Maven jar 5.19.1 版本对齐，Bionic 构建）；
- `libffi.so`：Termux libffi **3.8.3** deb（libjnidispatch 的 NEEDED 依赖；依赖干净：仅 libc/libdl）；
- 构建期由 `copyNativeLibs` task 与 cargo .so 一并注入 `app/src/main/jniLibs/{arm64-v8a,x86_64}/`（gitignored）。

许可注记：JNA = LGPL-2.1-or-later / Apache-2.0 双许可；libffi = MIT 系。当前仅开发冒烟 APK 内部使用；
对外分发前请过一遍许可合规（源码可得性声明等）。

## 生成绑定补丁（Generated-binding patch）——lead 批准的 Option A，2026-12-17

**缺陷**：uniffi_bindgen 0.29.5–0.33.0 Kotlin ErrorTemplate 非平坦分支对字段名 `message` 的
[Error] 变体生成三重声明冲突（构造 `val message` × 父类 open `message` × 体内 `override val message`），
Kotlin 1.9.25–2.5.0 全败；上游 0.33 模板同病（升级无解）。新鲜度已验：仓库 hermitix.kt 与锁定
0.29.5 工具链对仓库 UDL 的再生成 SHA256 逐字节一致。

**补丁**（`app/build.gradle.kts` 的 `patchUniffiKotlin` task，机械、确定性、可审计）：

- 锚1（恰 13 处）：构造参数行 `val `message`: kotlin.String` → 插入 `override `（String 协变覆写 String?）；
- 锚2（恰 13 处 ×2 行）：体内 `override val message` + `get() = "code=...` 块整体删除；
- SHA256 守卫：源文件哈希必须等于 `expectedHermitixKtSha256`（0E95BDE9...D561793），不等 = 构建响亮失败；
- 计数硬校验：13/13，任一锚定不匹配 = 失败（绝不部分 patch）；
- 产物落 `app/build/generated/patched-kotlin/`（gitignored）；**仓库绑定文件零改动**；wire 格式不受影响。

**before/after 样例（InvalidArgument 变体，13 个同构）**：

```kotlin
// before（上游生成，编译失败）
class InvalidArgument(
    val `code`: kotlin.UShort, 
    val `message`: kotlin.String
) : HermitixFfiException() {
    override val message
        get() = "code=${ `code` }, message=${ `message` }"
}

// after（构建副本，编译通过）
class InvalidArgument(
    val `code`: kotlin.UShort, 
    override val `message`: kotlin.String
) : HermitixFfiException() {
}
```

**撤销步骤（上游修复后一键撤销）**：

1. 升级 uniffi 到修复版并 `scripts/gen-bindings.sh` 再生绑定（新 SHA256 更新到 task 的期望值，或删除补丁逻辑）；
2. 过渡期可用 `-Phermitix.skipKtPatch` 旗标跳过补丁（原样使用仓库真相源——上游未修复时该旗标下编译会失败，属预期）；
3. 删除 `app/build.gradle.kts` 的 `patchUniffiKotlin` task 与 sourceSets 条件分支即可完全移除。

上游 issue 草稿见 `UPSTREAM-ISSUE-draft.md`（含最小复现，待提交 mozilla/uniffi-rs）。

## 手动主机地址与 e2e 统计（2026-12-17 阶段3 增量，已 e2e 实跑验证）

- **手动地址栏**（`addr` 输入框，连接按钮优先读它）：绕过 mDNS——模拟器 slirp 不过组播、真机 mDNS
  失效或跨网段时同样需要；格式校验 `host:port`（如 `10.0.2.2:48010`，10.0.2.2 = 模拟器看宿主机的
  网关地址）。mDNS 发现与手动地址可共存：填了地址就用地址，没填才用列表选中项。
- **e2e 统计日志**（logcat tag `HermitixShell`）：`video stats: submitted=N displayed=M`（每 30 上屏帧
  一条；submitted = 到达 Rust 分发、displayed = 实际上屏）、`audio stats: submitted=N underrun=M`
  （每 100 入环帧一条；underrun = 欠载补零次数，core 语义=全零静音帧）。
- **e2e 实跑结论**（2026-12-17，Windows 主机 × 模拟器客户端）：配对/会话/视频上屏/音频入环/
  输入回传拒收/拆链全链通过。主机侧视频编码需 `video_encoder=jpegsw`（Android 无 H.264 解码器，
  仅 Windows Media Foundation 路径；auto 档在 Windows 主机会选 H.264）。
- **配对安全语义**（e2e 必知）：配对成功即写信任库且新设备权限位为全位（DEFAULT_PERMISSIONS=0x1f，
  含 INPUT）；且**客户端 X25519 密钥每次 connect 新生成**（指纹逐次变化）。发输入测试前必须用主机
  `trust perms <指纹> view,audio` 收窄（去 INPUT 后主机只回 Nack 不注入，见 hermitix-twin
  runtime/io.rs R-13 日志）。
- **轮询状态行**（shell-statusline-fix，2026-12-17）：3s 轮询/刷新在**已连接态只更新设备列表区**，
  状态行留给会话事件（连接成功/断开/Nack/lost/错误）——空结果的「未发现主机」不再冲掉已连接文案；
  未连接态行为不变（仍刷新状态行）。macOS 壳有同坑（ShellController 轮询空结果覆盖状态行），
  随用户 Mac 反馈迭代时按同法修（轮询分支加会话态门）。e2e 观察建议仍含统计日志与截图兜底。
- **状态保持窗口**（阶段3b R3/R4 修复）：teardown（断开/会话终断）与连接失败（含 PinMismatch）
  等可操作消息设 6s 保持窗口（`statusHoldUntilMs` + `pollSetStatus` 让路），窗口内轮询不冲掉；
  窗口后轮询恢复接管。错误码话术单前缀（`0x1003` 样式；`ErrorText.hex` 返回纯 hex，调用方模板
  自带 `0x`——修复前出 `0x0x1003` 双前缀）。

## 调试钩子：假主机注入（磁贴视觉验证，2026-12-17）

- **背景**：模拟器 slirp 不过 mDNS 组播 → `listHosts` 恒空 → HostTile 磁贴网格无数据可渲染
  （`moonlight-home.png` 空态实证），Moonlight 观感核心元素视觉未验证。
- **钩子形态**（`shell/DebugFakeHost.kt`）：开启后在 `listHosts` 结果追加一条仿真 DeviceEntry
  （name「测试主机（假）」/ addr `10.0.2.2:48010` / 在列表即在线；字段以生成绑定
  `DeviceEntry(id, name, addr, paired)` 签名为准）；状态行按含注入的列表计数。
- **触发**（两通道任一，5s 缓存读取，触发后约 5s 内生效，无需重启；反向操作即关闭）：
  ① 标志文件（模拟器实测可用——SELinux 拒绝 shell setprop 未知前缀，故为主通道；应用可读自身
  包目录下 shell 创建的文件，FUSE 按属主放行，无需 chmod；目录由应用首启自动创建）：
  `adb shell "mkdir -p /sdcard/Android/data/com.hermitix.twin.shell/files && touch /sdcard/Android/data/com.hermitix.twin.shell/files/hermitix-fakehost.flag"`（删除文件关闭）；
  ② 系统属性（部分环境可 setprop 时）：`adb shell setprop hermitix.debug.fakehost 1`。
  属性读取途径 = 反射 `SystemProperties.get`，被屏蔽时回落 `getprop` 子进程。
- **release 口径**：与 Rust 侧 `HT_DUMP_PIN` 同口径——属性未设（默认）行为零影响。差异：
  HT_DUMP_PIN 在 v0.9.1 起经 `cfg(debug_assertions)` 编译期剔除，本钩子因验证对象就是 release
  APK 制品，故为运行时开关而非编译期开关。

## v1 已知假设（实机可调项）

- 视频字节序：UDL 声明 BGRA8 非预乘；Android ARGB_8888 内存字节序恰为 B,G,R,A → 免通道交换。若红蓝互换 = 对端实际 RGBA。
- 坐标：Android 视图原点即左上，与主机约定一致（macOS 壳需 1-y 翻转是 AppKit 所致），nx/ny 直接归一化。
- 滚轮：AXIS_HSCROLL/VSCROLL 像素累积 → 60px≈1 格（v1 近似）；方向反了取反即可。
- 键名表 = 主机 key_from_name 接受集（US ANSI 口径）；表外键跳过（不发=不吃 Nack）。
- onSessionLost 不自动重连（壳驱动语义，同 macOS 壳）。
