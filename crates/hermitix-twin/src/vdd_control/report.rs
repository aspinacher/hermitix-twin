//! vdd_control 的report段（按规则 22 从 vdd_control.rs 拆出）。

use super::*;

// ---- CLI（驱动调试入口）------------------------------------------------

// ---- 驱动安装态检测（v0.38.0：自动识别 / 一键重装 / 自动配置的地基）------

/// 驱动安装态的一页快照（纯查询，无需提权）。
///
/// # 为什么检测是其余能力的地基
///
/// 「一键重装」「自动配置」都要先回答「现在装没装、装的是哪版、设备节点在不在」。
/// 这些查询全是只读的（文件检查 + 注册表 + SetupAPI），不需要管理员权限，
/// 所以设置页可以每次渲染都调。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DriverReport {
    /// 系统里是否注册了 ZakoVDD 驱动包（注册表 HKLM\\INF\\OEM*.inf 命中）。
    pub package_registered: bool,
    /// 已注册驱动包的发布名（oemXX.inf），未注册为空。
    pub published_name: String,
    /// 驱动版本（注册表 DriverVersion 值），取不到为空。
    pub driver_version: String,
    /// 已安装的 UMDF DLL 哈希（前 16 位十六进制），文件不存在为空。
    pub installed_dll_hash: String,
    /// 随项目分发的 INF 是否存在（自包含安装的前提）。
    pub bundled_inf_present: bool,
    /// 随项目分发的 INF 路径（供安装命令使用）。
    pub bundled_inf_path: String,
    /// 帧通道是否在线（有活动虚拟屏）。
    pub frame_channel_online: bool,
    /// 显示驱动控制接口是否就绪（驱动**真在跑** ✓）。
    ///
    /// 为什么必须单独一列 ✓：2026-12-11 独立复核（driver-audit 中等项 ✓）指出 ——
    /// 「包已注册 ✓ + 设备节点在 ✓ + **接口不在** ✗」时旧 `summary()` 只有二分 ✓ →
    /// 落进「尚无活动虚拟屏，可在设置页一键创建」✗ → 而那条路（config/建屏 ✓）
    /// 在该状态下**必然失败** ✗（控制接口是驱动用户态通道 ✓ 不在=没在跑 ✓）✓ →
    /// **误导用户反复点一个注定失败的动作** ✗。（`StartupCheck` 早有
    /// `display_control_ready` ✓ → 这是「一处有一处没有」的同型补齐 ✓）
    pub control_ready: bool,
}

impl DriverReport {
    /// 一句话结论：给 UI 状态行直接显示。
    pub fn summary(&self) -> String {
        if !self.bundled_inf_present {
            return "未找到随包分发的 ZakoVDD.inf——无法自包含安装".into();
        }
        if !self.package_registered {
            return "驱动包未注册（可在设置页一键安装）".into();
        }
        let ver = if self.driver_version.is_empty() {
            "版本未知".to_string()
        } else {
            self.driver_version.clone()
        };
        if self.frame_channel_online {
            format!("驱动已注册（{ver}）且帧通道在线")
        } else if !self.control_ready {
            // 第三档 ✓：包在、节点在，但驱动没在跑 —— 建屏必败 ✓ →
            // 指向**重装/重启** ✓ 而不是「一键创建」✗（那条路此刻打不开控制接口 ✗）。
            "驱动包已注册，但控制接口未就绪（驱动未在跑）——请点「一键重装」把它拉起来；仍无效则重启机器".into()
        } else {
            format!("驱动已注册（{ver}），但尚无活动虚拟屏（可在设置页一键创建）")
        }
    }
}
/// 随项目分发的驱动 INF 路径（自包含安装的唯一事实源）。
///
/// 按 exe 同级目录推导：发布形态为 `<install>/hermitix-twin.exe` + `<install>/drivers/`。
/// 开发形态（target/debug）下回落到仓库 `.driver/alt/`。两处都找不到就返回 None，
/// **不编造路径**——调用方必须如实告知「无法自包含安装」。
pub fn bundled_inf_path() -> Option<std::path::PathBuf> {
    let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    // 发布形态：exe 同级 drivers/ZakoVDD.inf
    let release = exe_dir.join("drivers").join("ZakoVDD.inf");
    if release.is_file() {
        return Some(release);
    }
    // 开发形态：仓库 .driver/alt/ZakoVDD.inf（相对 exe 上溯若干层）
    let mut dir = exe_dir.clone();
    for _ in 0..5 {
        let cand = dir.join(".driver").join("alt").join("ZakoVDD.inf");
        if cand.is_file() {
            return Some(cand);
        }
        if !dir.pop() {
            break;
        }
    }
    None
}

/// 已安装 UMDF DLL 的 SHA-256 前 16 位（文件不在返回空串）。
///
/// 为什么只取前 16 位：UI 状态行放不下 64 位；而「校验装的是哪一版」
/// 只需要足够区分。完整哈希由调用方按需再算。
#[cfg(windows)]
pub fn installed_dll_hash() -> String {
    let path = std::path::Path::new(r"C:\Windows\System32\drivers\UMDF\ZakoVDD.dll");
    let Ok(bytes) = std::fs::read(path) else {
        return String::new();
    };
    // sha2 已是工作区依赖（updater 与 session 同款 Digest API）。
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(&bytes);
    let hex: String = digest.iter().take(8).map(|b| format!("{b:02X}")).collect();
    hex
}

/// Windows 驱动存储目录（Win10/11 固定路径）。
///
/// 每个已注册驱动包是 `FileRepository\<inf名>_amd64_<hash>` 一个目录，内含
/// INF/CAT/DLL。安装后由 SetupAPI 建立，卸载后删除——因此「**存在对应目录**」
/// 就等价于「驱动包已注册」。
///
/// 选它而不是注册表/pnputil 的理由：
/// - 注册表：实测 `HKLM\INF` 与 `HKLM\SYSTEM` 全库搜驱动名零命中，信息在别处；
/// - pnputil：外部进程，且输出按控制台代码页编码、字段标签随语言本地化。
pub const DRIVER_STORE: &str = r"C:\Windows\System32\DriverStore\FileRepository";

/// 驱动包注册态（纯 Win32/文件系统查询，**不启动任何外部进程**）。
///
/// 数据源是驱动存储目录，不是 `pnputil`（外部进程，且输出按控制台代码页编码、
/// 字段标签随语言本地化——中文系统解析必然失败）。也不依赖注册表：实测
/// `HKLM\INF` 与 `HKLM\SYSTEM` 全库搜 `zakovdd` 均零命中，注册信息在别处。
///
/// 本机实测（v0.38.0）：`zakovdd.inf_amd64_17836d4d997dba8c`，
/// 内含 ZakoVDD.cat / ZakoVDD.dll / zakovdd.inf。
fn query_driver_store(report: &mut DriverReport) {
    let Ok(entries) = std::fs::read_dir(DRIVER_STORE) else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        if !name.starts_with("zakovdd.inf") {
            continue;
        }
        report.package_registered = true;
        // 发布名用目录名（SetupAPI 的 oemNN.inf 只是别名；目录名才是真实身份）。
        report.published_name = e.file_name().to_string_lossy().to_string();
        // 版本：INF 文件里 DriverVer 行。
        let inf = e.path().join("zakovdd.inf");
        if let Ok(text) = std::fs::read_to_string(&inf) {
            if let Some(ver) = parse_inf_driver_ver(&text) {
                report.driver_version = ver;
            }
        }
        return;
    }
}

/// DriverStore 里同一 INF 的一份拷贝（只读探测用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreCopy {
    /// FileRepository 目录名（SetupAPI 里这才是真实身份，oemNN.inf 只是别名）。
    pub dir_name: String,
    /// 该拷贝 INF 的内容哈希（sha256 前 16 位十六进制；读不到为空）。
    pub inf_hash: String,
}

/// 枚举 DriverStore 里某个 INF 的全部拷贝（目录名按 `<inf>_amd64_*` 匹配）。
///
/// `store_dir` 作为参数传入（而非直接用 `DRIVER_STORE`）是为了可测——
/// 单测用临时目录造假拷贝即可，不必碰真实 DriverStore。
pub fn store_copies_in(store_dir: &std::path::Path, inf_basename: &str) -> Vec<StoreCopy> {
    let prefix = format!("{}.inf_", inf_basename.to_ascii_lowercase());
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(store_dir) else {
        return out;
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        if !name.starts_with(&prefix) {
            continue;
        }
        let inf = e.path().join(format!("{inf_basename}.inf"));
        let hash = std::fs::read(&inf)
            .ok()
            .map(|b| sha256_hex16(&b))
            .unwrap_or_default();
        out.push(StoreCopy {
            dir_name: e.file_name().to_string_lossy().to_string(),
            inf_hash: hash,
        });
    }
    out.sort_by(|a, b| a.dir_name.cmp(&b.dir_name));
    out
}

/// 当前随包 INF 相对 Store 里的拷贝是否算「升级版」（内容不同 = 旧副本该让位）。
///
/// 用途：安装前判断要不要先卸旧副本。同内容 = 重复安装（幂等，不卸）；
/// 不同内容 = 包换过（如 Win11 风格 INF 换成 Win10 风格、或换了签名），
/// 旧副本留着会出两份同 DriverVer 的包（2026-12-07 真机实测踩到）。
pub fn install_is_upgrade(
    store_dir: &std::path::Path,
    inf_basename: &str,
    current_inf: &std::path::Path,
) -> bool {
    let Ok(bytes) = std::fs::read(current_inf) else {
        return false; // 读不到随包 INF：调用方后面会自己报错，不在这儿卸
    };
    let mine = sha256_hex16(&bytes);
    store_copies_in(store_dir, inf_basename)
        .iter()
        .any(|c| !c.inf_hash.is_empty() && c.inf_hash != mine)
}

/// sha256 前 16 位十六进制（与 `installed_dll_hash` 同口径，日志/UI 可直接展示）。
fn sha256_hex16(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let d = Sha256::digest(bytes);
    d.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// 从 INF 文本里取 DriverVer 行的版本串。
///
/// 形如 `DriverVer = 06/04/2026, 10.17.39.409`——我们取逗号后那半
/// （点分四段才是版本；日期部分对用户无意义）。
pub fn parse_inf_driver_ver(inf: &str) -> Option<String> {
    for line in inf.lines() {
        let t = line.trim();
        let Some(rest) = t.strip_prefix("DriverVer") else {
            continue;
        };
        let rest = rest.trim_start_matches([' ', '=', '\t']);
        // 取逗号后的部分。
        let ver = match rest.split_once(',') {
            Some((_, v)) => v.trim(),
            None => rest.trim(),
        };
        if !ver.is_empty() {
            return Some(ver.to_string());
        }
    }
    None
}
/// 启动自检（v0.43.1）：首屏要不要提示用户授权装驱动/开虚拟屏，以及提示什么。
///
/// 两条需求的汇合点：
/// - 「启动时检测驱动，没装就提示授权安装」→ 显示/鼠标驱动未装；
/// - 「默认配置客户端要能看到 RDP 锁屏界面」→ 显示驱动已注册但**帧通道离线**
///   （没有活动虚拟屏 = 没有克隆镜像 = 锁屏画面到不了客户端）。
///
/// 判定与文案都是纯函数（不碰系统），真机探测单独走 `probe()`，
/// 因此不提权也能完整单测。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StartupCheck {
    /// ZakoVDD 驱动包已注册（DriverStore 里有包）。
    pub display_installed: bool,
    /// 随包 INF 在（能自包含安装；不在则提示也没有行动可给）。
    pub display_can_install: bool,
    /// 帧通道在线（有活动虚拟屏；离线 = 锁屏画面不可用）。
    pub display_channel_online: bool,
    /// 虚拟鼠标 HID 设备在。
    pub mouse_installed: bool,
    /// 显示驱动控制接口就绪（驱动真在跑；包注册≠在跑）。
    pub display_control_ready: bool,
}

impl StartupCheck {
    /// 真机探测（Windows only；非 Windows 下驱动能力本就不存在，全 false）。
    #[cfg(windows)]
    pub fn probe() -> Self {
        let d = probe_driver();
        Self {
            display_installed: d.package_registered,
            display_can_install: d.bundled_inf_present,
            display_channel_online: d.frame_channel_online,
            mouse_installed: crate::vmouse_bridge::VmouseBridge::probe(),
            display_control_ready: control_interface_present(),
        }
    }

    /// 显示驱动包未注册。
    pub fn display_missing(&self) -> bool {
        !self.display_installed
    }

    /// 显示驱动在但虚拟屏没开（帧通道离线）——锁屏画面的直接前提。
    pub fn display_monitor_missing(&self) -> bool {
        self.display_installed && !self.display_channel_online
    }

    /// 虚拟鼠标设备不在。
    pub fn mouse_missing(&self) -> bool {
        !self.mouse_installed
    }

    /// **安装是否成功**（给 UI 的成功提示用 ✓；三态而非布尔 ✓）。
    ///
    /// 为什么不能只回一个 ok 位 ✓：用户实测提过「驱动装完没提示」✓ ——
    /// 根因之一是把「包注册成功 ✓」当成「安装成功 ✓」✓，而设备装不上 ✓ / 虚拟屏没建 ✓
    /// 时界面同样显示「完成」✓ → 用户以为成功了 ✓ → 实际不可用 ✓。
    ///
    /// 现在按**两个驱动各自的最终态**判 ✓：
    /// - `Succeeded` ✓：两个驱动都装好且显示驱动帧通道在线 ✓（真正能用 ✓）✓；
    /// - `PartlyDone` ✓：至少一个驱动到位 ✓（还剩的如实列出 ✓）✓；
    /// - `Failed` ✓：两个都没到位 ✓。
    pub fn install_verdict(&self) -> InstallVerdict {
        // **display_ok 必须含 display_control_ready** ✓（2026-12-11 独立复核
        // 抓到的高危缺口 ✓）：只用 installed+channel 会把「包在 ✓、节点在 ✓、
        // **接口不在** ✗」也判成显示器侧就绪 ✗ → 界面说「部分完成：还差虚拟
        // 显示器驱动」✓ 而 banner body 同时说「已注册但未激活——需先重装一次」✗
        // → **两条结论自相矛盾** ✓ → 用户被误导去点「安装虚拟鼠标驱动」✗。
        // 加 control_ready 后该状态归入「未到位」✓ 与 prompt_body 口径一致 ✓。
        let display_ok =
            self.display_installed && self.display_control_ready && self.display_channel_online;
        let mouse_ok = self.mouse_installed;
        match (display_ok, mouse_ok) {
            (true, true) => InstallVerdict::Succeeded,
            (false, false) => InstallVerdict::Failed,
            _ => InstallVerdict::PartlyDone(
                if !display_ok {
                    "虚拟显示器驱动"
                } else {
                    "虚拟鼠标驱动"
                }
                .to_string(),
            ),
        }
    }

    /// 首屏是否需要提示（纯函数）。
    pub fn needs_prompt(&self) -> bool {
        (self.display_missing() && self.display_can_install)
            || self.display_monitor_missing()
            || self.mouse_missing()
            || self.display_needs_activate()
    }

    /// 包已注册但驱动没在跑（控制接口不在）——需要 install 把它激活。
    /// 2026-12-07 真机实测：包注册≠在跑；这种状态只给 config 必然失败。
    pub fn display_needs_activate(&self) -> bool {
        self.display_installed && !self.display_control_ready
    }

    /// 需要执行的操作序列（纯函数；顺序即执行顺序）。
    ///
    /// 前缀 `vdd:` 走 [`crate::vdd_control::run_driver_op`]，`vmouse:` 走
    /// [`crate::vmouse_bridge::run_elevated_op`]——两者内部都自行处理提权。
    /// 新机器「装包 + 建虚拟屏」两步都做：只装包不建屏，锁屏照样看不到。
    pub fn ops(&self) -> Vec<&'static str> {
        let mut v: Vec<&'static str> = Vec::new();
        // 未激活（控制接口不在）= 包在库里但驱动没跑：先 install 建/启设备节点，
        // 再 config 建屏。跳过 install 直接 config 会在第一步就失败（真机实测）。
        if (self.display_missing() || self.display_needs_activate()) && self.display_can_install {
            v.push("vdd:install");
            v.push("vdd:config");
        } else if self.display_monitor_missing() {
            v.push("vdd:config");
        }
        if self.mouse_missing() {
            v.push("vmouse:install");
        }
        v
    }

    /// 主按钮文案（纯函数）。
    pub fn cta_label(&self) -> &'static str {
        let ops = self.ops();
        if ops.len() >= 2 {
            "一键安装并配置"
        } else if ops.first() == Some(&"vdd:config") {
            "开启虚拟屏"
        } else if ops.first() == Some(&"vmouse:install") {
            "安装鼠标驱动"
        } else {
            "安装驱动"
        }
    }

    /// 横幅标题（纯函数）。
    pub fn prompt_title(&self) -> String {
        if self.display_missing() || self.display_monitor_missing() {
            "虚拟屏未就绪——锁屏画面暂不可用".to_string()
        } else {
            "虚拟鼠标驱动未安装".to_string()
        }
    }

    /// 横幅正文（纯函数）：缺什么、为什么、点了会发生什么，一次说清。
    pub fn prompt_body(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.display_needs_activate() {
            parts.push(
                "虚拟屏驱动已注册但未激活（设备节点不在，控制接口不可达）——需先重装一次把它拉起来"
                    .to_string(),
            );
        }
        if self.display_missing() && self.display_can_install {
            parts.push("虚拟显示驱动未安装".to_string());
        }
        if self.display_monitor_missing() {
            // v0.43.8：用归因句替代笼统的「帧通道离线」（ETW 实证过三种状态的差别，
            // 其中「包在+接口在+通道不在」反复点配置也没用，必须让人看到真相）。
            let hint = frame_channel_hint(
                self.display_installed,
                self.display_control_ready,
                self.display_channel_online,
            );
            if hint.is_empty() {
                parts.push("虚拟屏还没开（客户端将看不到锁屏画面）".to_string());
            } else {
                parts.push(hint);
            }
        }
        if self.mouse_missing() {
            parts.push(
                "虚拟鼠标驱动未安装：装好后游戏内鼠标走 HID（raw input 可见，不被合成输入过滤）"
                    .to_string(),
            );
        }
        if parts.is_empty() {
            return String::new();
        }
        format!(
            "{}。上述操作需要管理员权限：点击后会弹 UAC 授权窗口，请点「是」；不装则继续用当前能力（看不到锁屏画面）。",
            parts.join("；")
        )
    }
}
/// 安装结论（三态 ✓）。
///
/// 布尔位在这里不够用 ✓：「部分完成」必须说清**缺哪一个驱动** ✓
/// （用户要求两驱动分开看 ✓）——含糊的「已安装」会被当成两个都装好了 ✓。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallVerdict {
    /// 两驱动都到位 ✓ 且显示驱动帧通道在线 ✓（真的能用 ✓）✓。
    Succeeded,
    /// 一个到位 ✓，另一个没有 ✓；附带**未到位**的那个 ✓。
    PartlyDone(String),
    /// 两个都没到位 ✓。
    Failed,
}

/// **按 INF 名探测其在 DriverStore 的发布名**（真实身份 = FileRepository 目录名 ✓）。
///
/// 为什么必须泛化 ✓：`probe_driver` 只匹配 `zakovdd.inf*` ✓ —— 驱动**鼠标**包的
/// 发布名要用它去推 ✓ 会得到**显示器**包的发布名 ✗ → 卸错包 ✗（语义错配 ✓）。
/// 2026-12-11 修 vmouse 侧同型缺陷时发现 ✓：不同驱动包必须各自探测 ✓。
/// 按 INF 名取发布名（**便捷包装** ✓，现仅供测试/诊断 ✓）。
///
/// 2026-12-11 起生产路径已统一走 `unregister_all_copies` ✓（按目录名枚举 ✓ 不
/// 需要「单个发布名」这个中间量 ✗）→ 本函数保留仅为测试与诊断 ✓（删掉会让
/// `published_name_for_in` 失去可测入口 ✗）。
#[cfg(test)]
pub fn published_name_for(inf_basename: &str) -> String {
    published_name_for_in(std::path::Path::new(DRIVER_STORE), inf_basename)
}

/// 可测变体：按 INF 名在某目录里取发布名（目录名 `<inf>_amd64_*` 才是真实身份 ✓）。
/// 可测变体 ✓（`published_name_for` 的实体 ✓）。`#[cfg(test)]` 的理由同上 ✓。
#[cfg(test)]
pub fn published_name_for_in(store_dir: &std::path::Path, inf_basename: &str) -> String {
    let prefix = format!("{}.inf_", inf_basename.to_ascii_lowercase());
    let Ok(entries) = std::fs::read_dir(store_dir) else {
        return String::new();
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        if !name.starts_with(&prefix) {
            continue;
        }
        return e.file_name().to_string_lossy().to_string();
    }
    String::new()
}

pub fn probe_driver() -> DriverReport {
    let inf = bundled_inf_path();
    let mut report = DriverReport {
        bundled_inf_present: inf.is_some(),
        bundled_inf_path: inf
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
        ..Default::default()
    };

    #[cfg(windows)]
    {
        // 驱动包注册态：读注册表 HKLM\INF\OEM*.inf。
        //
        // 提供」；且其输出按控制台代码页编码、字段标签随语言本地化，解析必然脆弱。
        // 注册表是这些信息的权威来源，纯 Win32 即可读，且字段名固定为英文。
        query_driver_store(&mut report);
        report.installed_dll_hash = installed_dll_hash();
        report.frame_channel_online = crate::vdd_channel::VddChannel::probe().is_some();
        // 控制接口就绪态 ✓（real probe ✓ 不是猜 ✓）—— 与 `StartupCheck::probe()`
        // 的 `display_control_ready` **同一事实源** ✓（`control_interface_present()` ✓）。
        report.control_ready = control_interface_present();
    }

    report
}

/// 两个自研驱动的设备安装类 GUID（来自各自 INF 的 [Version] 段，勿手改）。
///
/// 创建根设备节点必须带对类：Display 类走显示类安装器、HIDClass 走 HID。
pub const VDD_CLASS_GUID: windows::core::GUID = windows::core::GUID::from_values(
    0x4D36E968,
    0xE325,
    0x11CE,
    [0xBF, 0xC1, 0x08, 0x00, 0x2B, 0xE1, 0x03, 0x18],
); // Display
pub const VMOUSE_CLASS_GUID: windows::core::GUID = windows::core::GUID::from_values(
    0x745A17A0,
    0x74D3,
    0x11D0,
    [0xB6, 0xFE, 0x00, 0xA0, 0xC9, 0x0F, 0x57, 0xDA],
); // HIDClass
#[cfg(test)]
mod tests {

    /// 造假一个 DriverStore 拷贝：`<inf>_amd64_<hash>\<inf>.inf`。
    fn fake_store(root: &std::path::Path, inf: &str, suffix: &str, content: &str) {
        let d = root.join(format!("{inf}.inf_amd64_{suffix}"));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(format!("{inf}.inf")), content).unwrap();
    }

    /// 反例（2026-12-11 独立复核中等项 ✓）：「包在 + 节点在 + **接口不在**」时
    /// `summary()` **不得**建议「一键创建」✓ —— 那条路此刻打不开控制接口 ✗ 必败 ✗。
    /// 必须指向重装/重启 ✓。（`StartupCheck` 早有 control_ready ✓ 本处补齐同源 ✓）
    #[test]
    fn summary_blames_control_not_channel_when_interface_absent() {
        let r = DriverReport {
            package_registered: true,
            driver_version: "1.0.0".into(),
            bundled_inf_present: true,
            frame_channel_online: false,
            control_ready: false,
            ..Default::default()
        };
        let s = r.summary();
        assert!(
            s.contains("控制接口") && (s.contains("重装") || s.contains("重启")),
            "接口不在必须指向重装/重启 ✓：{s}"
        );
        assert!(
            !s.contains("一键创建"),
            "接口不在时不得建议一键创建 ✓（那条路必败 ✗）：{s}"
        );
    }

    /// 正例：接口就绪 + 通道不在 → 才建议建屏 ✓（这条路此刻**有效** ✓）。
    #[test]
    fn summary_suggests_create_when_control_ready() {
        let r = DriverReport {
            package_registered: true,
            driver_version: "1.0.0".into(),
            bundled_inf_present: true,
            frame_channel_online: false,
            control_ready: true,
            ..Default::default()
        };
        let s = r.summary();
        assert!(s.contains("一键创建"), "接口就绪才建议建屏 ✓：{s}");
    }

    /// 正例：`published_name_for_in` 按 INF 名取**该包自己的**发布名 ✓ ——
    /// 不得把 zakovdd 的发布名返给 zakovirtualmouse ✗（2026-12-11 vmouse 侧
    /// 同型缺陷的根因 ✓：不同驱动包必须各自探测 ✓）。
    #[test]
    fn published_name_for_in_filters_by_inf_name() {
        let tmp = std::env::temp_dir().join(format!("pubname-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        fake_store(&tmp, "ZakoVDD", "aaaa1111", "x");
        fake_store(&tmp, "ZakoVirtualMouse", "bbbb2222", "y");
        let vdd = published_name_for_in(&tmp, "ZakoVDD");
        let vm = published_name_for_in(&tmp, "ZakoVirtualMouse");
        assert!(
            vdd.to_lowercase().contains("zakovdd.inf_"),
            "应取到 VDD 包：{vdd}"
        );
        assert!(
            vm.to_lowercase().contains("zakovirtualmouse.inf_"),
            "应取到鼠标包：{vm}"
        );
        assert_ne!(vdd, vm, "两个包必须各自取到自己的 ✓ 不得混用 ✗");
        // 便捷包装（DRIVER_STORE 真值 ✓）必须与可测变体同口径 ✓ —— 它现仅供
        // 测试/诊断 ✓（生产走 unregister_all_copies ✓）→ 本断言守住它没烂 ✗。
        let real = published_name_for("ZakoVirtualMouse");
        assert!(
            real.is_empty() || real.to_lowercase().contains("zakovirtualmouse.inf_"),
            "便捷包装必须按 INF 名取 ✓（不得返回显示器包 ✗）：{real}"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    use super::{
        published_name_for, published_name_for_in, DriverReport, InstallVerdict, StartupCheck,
    };

    /// 全就绪（2026-12-07 之前的理想态）。
    const ALL_ON: StartupCheck = StartupCheck {
        display_installed: true,
        display_can_install: true,
        display_channel_online: true,
        mouse_installed: true,
        display_control_ready: true,
    };

    #[test]
    fn all_ready_install_verdict_is_success() {
        // 两驱动齐备且帧通道在线 ✓ → 才配得上「安装成功」✓。
        assert_eq!(ALL_ON.install_verdict(), InstallVerdict::Succeeded);
    }

    /// 反例：**只注册了包、设备没起来、鼠标也没装** ✓ → 必须判失败 ✓。
    ///
    /// 这条正是用户实测缺口 ✓：旧逻辑在这里也显示「完成」✓ → 用户以为装好了 ✓。
    #[test]
    fn registered_but_device_absent_is_not_success() {
        let c = StartupCheck {
            display_installed: true,
            display_can_install: true,
            display_channel_online: false,
            mouse_installed: false,
            display_control_ready: false,
        };
        assert_eq!(
            c.install_verdict(),
            InstallVerdict::Failed,
            "包注册 ≠ 安装成功 ✓：设备不在线 ✓ → 不得显示成功 ✓"
        );
    }

    /// 反例：一个到位、另一个没到位 ✓ → 部分完成 ✓ 并指明缺哪个 ✓。
    #[test]
    fn one_driver_in_place_is_partly_done() {
        let only_mouse = StartupCheck {
            display_installed: false,
            display_can_install: true,
            display_channel_online: false,
            mouse_installed: true,
            display_control_ready: false,
        };
        assert_eq!(
            only_mouse.install_verdict(),
            InstallVerdict::PartlyDone("虚拟显示器驱动".into())
        );
        let only_display = StartupCheck {
            display_installed: true,
            display_can_install: true,
            display_channel_online: true,
            mouse_installed: false,
            display_control_ready: true,
        };
        assert_eq!(
            only_display.install_verdict(),
            InstallVerdict::PartlyDone("虚拟鼠标驱动".into())
        );
    }

    /// 正例：显示驱动齐但缺鼠标 ✓ 也不得报成功 ✓（用户要求两驱动分开看 ✓）。
    #[test]
    fn success_requires_both_drivers() {
        assert_ne!(ALL_ON.install_verdict(), InstallVerdict::Failed);
        let missing_mouse = StartupCheck {
            mouse_installed: false,
            ..ALL_ON
        };
        assert_ne!(missing_mouse.install_verdict(), InstallVerdict::Succeeded);
    }

    /// 反例（2026-12-11 独立复核高危 A ✓）：**控制接口不在时不得判显示器侧就绪** ✓
    /// —— 否则界面说「还差虚拟鼠标驱动」✓ 而 banner body 说「已注册但未激活
    /// 需先重装」✗ → 自相矛盾 ✓ → 用户被误导点错按钮 ✗。
    #[test]
    fn verdict_requires_control_ready_not_just_registered() {
        let c = StartupCheck {
            display_installed: true,
            display_can_install: true,
            display_channel_online: false,
            mouse_installed: true,
            display_control_ready: false,
        };
        assert_eq!(
            c.install_verdict(),
            InstallVerdict::PartlyDone("虚拟显示器驱动".into()),
            "接口不在 = 显示器侧未就绪 ✓ 不得因为鼠标装好就报成功 ✗"
        );
        // 同一状态的提示必须指向重装/激活 ✓ 而不是建屏 ✗。
        let body = c.prompt_body();
        assert!(
            body.contains("重装") || body.contains("激活"),
            "prompt_body 必须指向重装/激活 ✓：{body}"
        );
    }

    #[test]
    fn all_ready_needs_no_prompt() {
        assert!(!ALL_ON.needs_prompt());
        assert!(ALL_ON.ops().is_empty());
        assert!(ALL_ON.prompt_body().is_empty());
    }

    #[test]
    fn fresh_machine_prompts_install_plus_config() {
        // 全新机器：显示驱动没装、鼠标没装 → 装包 + 建屏 + 鼠标三步。
        let c = StartupCheck {
            display_installed: false,
            display_can_install: true,
            display_channel_online: false,
            mouse_installed: false,
            display_control_ready: true,
        };
        assert!(c.needs_prompt());
        assert_eq!(c.ops(), vec!["vdd:install", "vdd:config", "vmouse:install"]);
        assert_eq!(c.cta_label(), "一键安装并配置");
        assert!(c.prompt_body().contains("UAC"));
    }

    #[test]
    fn installed_but_channel_offline_prompts_config() {
        // 真机当前状态（2026-12-07 实测）：驱动已注册、帧通道离线、鼠标未装。
        let c = StartupCheck {
            display_installed: true,
            display_can_install: true,
            display_channel_online: false,
            mouse_installed: false,
            display_control_ready: true,
        };
        assert!(c.needs_prompt());
        assert!(c.display_monitor_missing());
        assert_eq!(c.ops(), vec!["vdd:config", "vmouse:install"]);
        assert!(c.prompt_body().contains("锁屏"));
    }

    #[test]
    fn monitor_only_cta_is_open_virtual_screen() {
        let c = StartupCheck {
            display_installed: true,
            display_can_install: true,
            display_channel_online: false,
            mouse_installed: true,
            display_control_ready: true,
        };
        assert_eq!(c.ops(), vec!["vdd:config"]);
        assert_eq!(c.cta_label(), "开启虚拟屏");
    }

    #[test]
    fn mouse_only_cta_is_install_mouse() {
        let c = StartupCheck {
            display_installed: true,
            display_can_install: true,
            display_channel_online: true,
            mouse_installed: false,
            display_control_ready: true,
        };
        assert_eq!(c.ops(), vec!["vmouse:install"]);
        assert_eq!(c.cta_label(), "安装鼠标驱动");
        assert!(c.prompt_body().contains("HID"));
    }

    /// 2026-12-07 真机状态：包已注册、控制接口不在（驱动没跑）→ 必须先 install 再 config。
    #[test]
    fn registered_but_control_down_needs_install_then_config() {
        let c = StartupCheck {
            display_installed: true,
            display_can_install: true,
            display_channel_online: false,
            mouse_installed: true,
            display_control_ready: false,
        };
        assert!(c.display_needs_activate());
        assert!(c.needs_prompt());
        assert_eq!(c.ops(), vec!["vdd:install", "vdd:config"]);
        assert!(c.prompt_body().contains("未激活"));
    }

    /// 控制接口在、只是没建屏 → 只 config，不 install。
    #[test]
    fn control_up_but_no_monitor_needs_config_only() {
        let c = StartupCheck {
            display_installed: true,
            display_can_install: true,
            display_channel_online: false,
            mouse_installed: true,
            display_control_ready: true,
        };
        assert!(!c.display_needs_activate());
        assert_eq!(c.ops(), vec!["vdd:config"]);
    }
    #[test]
    fn no_bundled_inf_gives_no_install_prompt() {
        // 随包 INF 不在（装不了）时不该弹安装提示——给了也没行动可点。
        let c = StartupCheck {
            display_installed: false,
            display_can_install: false,
            display_channel_online: false,
            mouse_installed: true,
            display_control_ready: true,
        };
        assert!(!c.needs_prompt());
        assert!(c.ops().is_empty());
    }

    #[test]
    fn installed_with_online_channel_is_not_monitor_missing() {
        assert!(!ALL_ON.display_monitor_missing());
        assert!(!ALL_ON.display_missing());
        assert!(!ALL_ON.mouse_missing());
    }
}
