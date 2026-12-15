//! vdd_control 的report段（按规则 22 从 vdd_control.rs 拆出）。

use super::*;
use crate::{tr, trf};

// ---- CLI（驱动调试入口）------------------------------------------------

/// 驱动安装态的一页快照（纯查询，无需提权）。
///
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
    pub control_ready: bool,
}

impl DriverReport {
    /// 一句话结论：给 UI 状态行直接显示。
    /// 词条化（低-7 F 同族）：设置页驱动状态行直接消费，en 不再漏中文；
    /// 非 UI 线程（CLI/工作线程）thread_local 语言恒默认 zh，输出不变。
    pub fn summary(&self) -> String {
        if !self.bundled_inf_present {
            return tr!("driver.summary.no_inf");
        }
        if !self.package_registered {
            return tr!("driver.summary.not_registered");
        }
        let ver = if self.driver_version.is_empty() {
            tr!("driver.summary.version_unknown")
        } else {
            self.driver_version.clone()
        };
        if self.frame_channel_online {
            trf!("vr.online", &[("v", &ver.to_string())])
        } else if !self.control_ready {
            tr!("driver.summary.need_reinstall")
        } else {
            trf!("vr.no_screen", &[("v", &ver.to_string())])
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
///
#[allow(dead_code)]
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
///
/// 两条需求的汇合点：
/// - 「启动时检测驱动，没装就提示授权安装」→ 显示/鼠标驱动未装；
/// - 「默认配置客户端要能看到 RDP 锁屏界面」→ 显示驱动已注册但**帧通道离线**
///   （没有活动虚拟屏 = 没有克隆镜像 = 锁屏画面到不了客户端）。
///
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

    pub fn install_verdict(&self) -> InstallVerdict {
        let display_ok =
            self.display_installed && self.display_control_ready && self.display_channel_online;
        let mouse_ok = self.mouse_installed;
        match (display_ok, mouse_ok) {
            (true, true) => InstallVerdict::Succeeded,
            (false, false) => InstallVerdict::Failed,
            _ => InstallVerdict::PartlyDone(
                if !display_ok {
                    // 缺哪个驱动点名哪个（词条化：en 不再漏中文，低-7 F）。
                    tr!("driver.verdict.display")
                } else {
                    tr!("driver.verdict.mouse")
                }
                .to_string(),
            ),
        }
    }

    /// 显示驱动是否该提示「安装」。
    ///
    /// 用户口径（2026-12-15）：**已安装就不该提示安装，直接显示就绪**。
    /// 只认真缺：包未注册，或注册了但控制接口没跑（需要 install 激活）。
    /// 帧通道离线**不算缺**——它本来就要等开共享后才建立，
    /// 拿它当「虚拟屏未就绪」提示安装，就是用户遇到的「明明装好了还让我装」。
    pub fn needs_install_prompt(&self) -> bool {
        self.display_missing() || self.display_needs_activate()
    }

    /// 虚拟鼠标是否该提示「安装」（设备不在才算缺）。
    pub fn needs_mouse_prompt(&self) -> bool {
        self.mouse_missing()
    }

    /// 首屏是否需要提示（纯函数）。
    pub fn needs_prompt(&self) -> bool {
        (self.display_missing() && self.display_can_install)
            || self.display_monitor_missing()
            || self.mouse_missing()
            || self.display_needs_activate()
    }

    /// 包已注册但驱动没在跑（控制接口不在）——需要 install 把它激活。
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

    /// 主按钮文案（纯函数；词条化——分享本机页横幅直接消费，en 不再漏中文，
    /// zh 输出与旧字面量逐字一致，低-7 F）。
    pub fn cta_label(&self) -> String {
        let ops = self.ops();
        if ops.len() >= 2 {
            tr!("driver.prompt.cta_install_config")
        } else if ops.first() == Some(&"vdd:config") {
            tr!("driver.prompt.cta_enable_screen")
        } else if ops.first() == Some(&"vmouse:install") {
            tr!("driver.prompt.cta_install_mouse")
        } else {
            tr!("driver.prompt.cta_install")
        }
    }

    /// 横幅标题（纯函数；词条化，低-7 F）。
    pub fn prompt_title(&self) -> String {
        if self.display_missing() || self.display_monitor_missing() {
            tr!("driver.prompt.title_display")
        } else {
            tr!("driver.prompt.mouse_missing")
        }
    }

    /// 横幅正文（纯函数）：缺什么、为什么、点了会发生什么，一次说清。
    /// 词条化（低-7 F）：分项/连接词/授权后缀全部走词条，en 按英文习惯
    /// 连接（"; " + 前导空格后缀），zh 拼接结果与旧字面量逐字一致。
    pub fn prompt_body(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.display_needs_activate() {
            parts.push(tr!("driver.prompt.not_activated"));
        }
        if self.display_missing() && self.display_can_install {
            parts.push(tr!("driver.prompt.display_missing"));
        }
        if self.display_monitor_missing() {
            // 其中「包在+接口在+通道不在」反复点配置也没用，必须让人看到真相）。
            let hint = frame_channel_hint(
                self.display_installed,
                self.display_control_ready,
                self.display_channel_online,
            );
            if hint.is_empty() {
                parts.push(tr!("driver.prompt.screen_off"));
            } else {
                parts.push(hint);
            }
        }
        if self.mouse_missing() {
            parts.push(tr!("driver.prompt.mouse_missing"));
        }
        if parts.is_empty() {
            return String::new();
        }
        // 授权窗口，请点「是」；不装则继续用当前能力（看不到锁屏画面）。」整段
        format!(
            "{}{}",
            parts.join(&tr!("driver.prompt.body_join")),
            tr!("driver.prompt.body_suffix")
        )
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallVerdict {
    Succeeded,
    PartlyDone(String),
    Failed,
}

#[cfg(test)]
pub fn published_name_for(inf_basename: &str) -> String {
    published_name_for_in(std::path::Path::new(DRIVER_STORE), inf_basename)
}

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

pub fn probe_driver_summary() -> String {
    probe_driver().summary()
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
mod prompt_tests {
    use super::*;

    fn mk(
        display_installed: bool,
        control_ready: bool,
        channel_online: bool,
        mouse_installed: bool,
    ) -> StartupCheck {
        StartupCheck {
            display_installed,
            display_can_install: true,
            display_channel_online: channel_online,
            mouse_installed,
            display_control_ready: control_ready,
        }
    }

    /// 用户口径：驱动已装且控制接口在跑 → 绝不提示安装（哪怕帧通道离线）。
    #[test]
    fn installed_driver_must_not_prompt_install() {
        // 帧通道离线（还没开共享）但驱动已装：这不是「缺驱动」。
        let c = mk(true, true, false, true);
        assert!(
            !c.needs_install_prompt(),
            "驱动已装+控制接口就绪却仍提示安装 ✗ —— 帧通道离线是开共享后才建的正常态"
        );
        assert!(!c.needs_mouse_prompt(), "鼠标在线却提示安装 ✗");
    }

    /// 真缺才提示：包未注册 / 注册了没在跑。
    #[test]
    fn genuinely_missing_must_prompt() {
        assert!(
            mk(false, false, false, true).needs_install_prompt(),
            "包未注册应提示 ✗"
        );
        assert!(
            mk(true, false, false, true).needs_install_prompt(),
            "包在但控制接口没跑应提示（需 install 激活）✗"
        );
        assert!(
            mk(true, true, true, false).needs_mouse_prompt(),
            "鼠标设备不在应提示 ✗"
        );
    }

    /// 词条化后 en 不再漏中文（低-7 F）：en 环境下标题/正文/按钮全英文，
    /// 且切回 zh 后输出与旧字面量逐字一致。
    #[test]
    fn prompt_copy_follows_language() {
        let c = mk(false, false, false, false);
        crate::i18n::set_lang(crate::i18n::Lang::En);
        assert_eq!(c.cta_label(), "Install & configure");
        let title = c.prompt_title();
        let body = c.prompt_body();
        assert!(
            !title
                .chars()
                .any(|ch| ('\u{4e00}'..'\u{9fff}').contains(&ch)),
            "en 标题不得含中文：{title}"
        );
        assert!(
            !body
                .chars()
                .any(|ch| ('\u{4e00}'..'\u{9fff}').contains(&ch)),
            "en 正文不得含中文：{body}"
        );
        crate::i18n::set_lang(crate::i18n::Lang::ZhCn);
        assert_eq!(c.cta_label(), "一键安装并配置");
        assert_eq!(c.prompt_title(), "虚拟屏未就绪——锁屏画面暂不可用");
    }
}
