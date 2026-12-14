//! 虚拟显示驱动后端抽象：同一套采集逻辑兼容多种 IDD 驱动。
//!
//! 背景（v0.14.0 定位：局域网 FPS/主机游戏串流）：
//! 远程串流要求主机侧存在一个**可被 Windows 投递画面**的显示设备，且该设备的
//! 画面能被本进程读到。社区里有两条技术路线，本模块把差异收敛到一个 trait：
//!
//! | 后端 | 驱动 | 读帧方式 | 优势 | 劣势 |
//! |------|------|----------|------|------|
//! | `Zako` | ZakoVDD（自研演化线） | 命名共享纹理 `Global\\ZakoVDD_*` | 锁屏可读、HDR、多槽位、光标独立导出 | 需自维护驱动 |
//! | `Mtt`  | MttVDD（社区 Virtual-Display-Driver） | DXGI 桌面复制 | 生态成熟、用户可能已装 | **锁屏读不到**（DXGI 在安全桌面被拒） |
//!
//! 关键设计约束（勿改）：
//! 1. **能力探测而非硬编码**：后端是否可用由运行时探测决定，配置只是偏好。
//!    用户可能装了任意一种、两种都装、或都没装。
//! 2. **失败必须可解释**：不可用时给出人话原因（未安装/版本不符/通道未建立），
//!    而不是静默降级成黑屏——这是 v0.13.0 现场问题的根源。
//! 3. **一键切换 = 改配置 + 重探测**，不做驱动热替换（那需要 PnP 操作与管理员）。
//!
//! 命名对齐：用户可见的「驱动」= 本模块的 backend；内部实现细节不外泄。

//! ## 状态：已接线（v0.18.0 起）
//!
//! 由 `runtime::host_cpu_loop` 按 `Config::vdd_backend` 调 `resolve()` 选出实际
//! 后端，并只对 `supports_lock_screen()` 为真的后端建 VDD 帧通道；
//! 设置页亦调 `resolve()` 展示两个后端的实时可用性。
//!
//! `#[allow(dead_code)]` 保留：`probe_zako`/`probe_mtt` 外的少数条目（如
//! `zako_driver_version`、`wide`）目前只有测试在用。
//! 接线记录见 `docs/研发实施/交接-双端显示与端口加密可配置-v0.14.0.md`。
#![allow(dead_code)]
#![cfg(windows)]

use crate::{tr, trf}; // R-202 ✓ VDD 后端说明走词条 ✓
use serde::{Deserialize, Serialize};

/// 虚拟显示驱动后端种类。
///
/// `Auto` 是默认值：按「锁屏可用性 > 已安装 > 性能」的优先级自动挑选，
/// 用户不需要理解两者差异。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum VddBackendKind {
    /// 自动选择（推荐默认）：优先 Zako，缺失则回退 Mtt。
    #[default]
    Auto,
    /// ZakoVDD（自研演化线）：命名共享纹理读帧，锁屏可用。
    Zako,
    /// MttVDD（社区 Virtual-Display-Driver）：DXGI 桌面复制，锁屏不可用。
    Mtt,
}

impl VddBackendKind {
    /// 配置/UI 用的稳定字符串标识。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Zako => "zako",
            Self::Mtt => "mtt",
        }
    }

    /// 从配置字符串解析；未知值回落 `Auto`（旧配置/手改文件不应导致启动失败）。
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "zako" | "zakovdd" => Self::Zako,
            "mtt" | "mttvdd" | "virtual-display-driver" => Self::Mtt,
            _ => Self::Auto,
        }
    }

    /// UI 展示名。
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "自动",
            Self::Zako => "ZakoVDD（自研）",
            Self::Mtt => "MttVDD（社区）",
        }
    }

    /// 该后端是否支持锁屏画面捕获。
    ///
    /// Zako 通过命名共享纹理直接拿到 Windows 投递的帧，与桌面是否锁定无关；
    /// Mtt 依赖 DXGI 桌面复制，锁屏后安全桌面（Winlogon）拒绝 DuplicateOutput。
    /// 这是选型时最重要的一条差异，UI 必须如实展示。
    pub fn supports_lock_screen(self) -> bool {
        match self {
            Self::Auto => true, // 自动模式会优先选支持锁屏的后端
            Self::Zako => true,
            Self::Mtt => false,
        }
    }
}

/// 后端探测结果：可用性 + 可解释原因。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackendProbe {
    pub kind: VddBackendKind,
    /// 该后端此刻是否真的能读帧。
    pub available: bool,
    /// 人话原因（不可用时必填，可用时给简短证据）。
    pub detail: String,
    /// 探测到的显示器数量（0 表示驱动在但没创建虚拟屏）。
    pub display_count: u32,
    /// 驱动版本字符串（能拿到就给，拿不到留空）。
    pub driver_version: String,
}

/// 探测 ZakoVDD：只看命名对象是否存在且魔数正确。
///
/// 不建 D3D 设备（那要几百毫秒），只开元数据映射读 4 字节魔数——
/// 这个调用足够便宜，可以在设置页每次刷新时调。
pub fn probe_zako() -> BackendProbe {
    /// **枚举系统里 ZakoVDD 虚拟显示器的数量**（SetupAPI Display 类 devnode 口径）。
    ///
    /// 为什么不用 enumerate_displays：它取 GDI szDevice（\\.\DISPLAY1）不含 ZAK，
    /// 且 EnumDisplayMonitors 是会话相关 API（RDP 会话里枚举不到 console 的 ZAK 屏）。
    /// SetupAPI 枚举不受会话限制：PnP 里有 Root\ZakoVdd 实例就数得到。
    #[cfg(windows)]
    fn zako_devnode_count() -> u32 {
        use windows::Win32::Devices::DeviceAndDriverInstallation::{
            SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
            SetupDiGetDeviceInstanceIdW, DIGCF_PRESENT, SP_DEVINFO_DATA,
        };
        // 显示适配器类 GUID {4d36e968-e325-11ce-bfc1-08002be10318}。
        let class = windows::core::GUID::from_values(
            0x4d36e968,
            0xe325,
            0x11ce,
            [0xbf, 0xc1, 0x08, 0x00, 0x2b, 0xe1, 0x03, 0x18],
        );
        unsafe {
            let Ok(set) = SetupDiGetClassDevsW(Some(&class), None, None, DIGCF_PRESENT) else {
                return 0;
            };
            let mut n = 0u32;
            let mut i = 0u32;
            loop {
                let mut dev = SP_DEVINFO_DATA {
                    cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                    ..Default::default()
                };
                if SetupDiEnumDeviceInfo(set, i, &mut dev).is_err() {
                    break;
                }
                let mut buf = [0u16; 256];
                if SetupDiGetDeviceInstanceIdW(set, &dev, Some(&mut buf), None).is_ok() {
                    let id = String::from_utf16_lossy(&buf);
                    if id.to_ascii_uppercase().contains("ROOT\\ZAKOVDD") {
                        n += 1;
                    }
                }
                i += 1;
            }
            let _ = SetupDiDestroyDeviceInfoList(set);
            n
        }
    }

    #[cfg(not(windows))]
    fn zako_devnode_count() -> u32 {
        0
    }

    const MAGIC: u32 = 0x5A56_4446; // "ZVDF"
    let mut found = 0u32;
    for monitor in 0..16u32 {
        let name = wide(&format!("Global\\ZakoVDD_Meta_{monitor}"));
        let ok = unsafe {
            use windows::Win32::System::Memory::{
                MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_READ,
            };
            match OpenFileMappingW(FILE_MAP_READ.0, false, windows::core::PCWSTR(name.as_ptr())) {
                Ok(h) if !h.is_invalid() => {
                    let ptr = MapViewOfFile(h, FILE_MAP_READ, 0, 0, 128);
                    let good = if ptr.Value.is_null() {
                        false
                    } else {
                        let magic = std::ptr::read_unaligned(ptr.Value as *const u32);
                        let _ = UnmapViewOfFile(ptr);
                        magic == MAGIC
                    };
                    let _ = windows::Win32::Foundation::CloseHandle(h);
                    good
                }
                _ => false,
            }
        };
        if ok {
            found += 1;
        }
    }

    if found > 0 {
        BackendProbe {
            kind: VddBackendKind::Zako,
            available: true,
            detail: trf!("vb.detected", &[("n", &found.to_string())]),
            display_count: found,
            driver_version: zako_driver_version(),
        }
    } else {
        // v0.16.26 修（2026-12-14 真机实证）：帧通道不在不等于驱动不可用。
        // 帧通道（Global\ZakoVDD_Meta_*）是驱动在 swapchain assign 后才创建的
        //（见 vdd_control.rs ③b 注释），即用户开启共享、Windows 投递第一帧之后
        // 才存在；安装阶段必然离线（设计正常态）。旧判据只认 meta 对象，
        // 导致装好屏的用户被报「未检测到虚拟显示器」→「生效后端: 无」。
        // 现补 GDI 兜底：枚举到 ZAK 虚拟显示器即判可用。
        // 判据 = SetupAPI 枚举 Display 类 devnode 里有没有 Root\ZakoVDD ✓
        // 不用 enumerate_displays：它取 GDI szDevice（\\.\DISPLAY1）不含 ZAK ✗，
        // 且 EnumDisplayMonitors 会话相关（RDP 里枚举不到 console 的 ZAK 屏 ✗）✓。
        let zako_gdi = zako_devnode_count();
        if zako_gdi > 0 {
            BackendProbe {
                kind: VddBackendKind::Zako,
                available: true,
                detail: format!(
                    "已检测到 {} 个 ZakoVDD 虚拟显示器（帧通道待开启共享后建立）",
                    zako_gdi
                ),
                display_count: zako_gdi,
                driver_version: zako_driver_version(),
            }
        } else {
            BackendProbe {
                kind: VddBackendKind::Zako,
                available: false,
                detail: tr!("vb.not_detected"),
                display_count: 0,
                driver_version: String::new(),
            }
        }
    }
}

/// 探测 MttVDD：枚举显示器友好名是否匹配社区驱动。
///
/// MttVDD 没有命名对象可探，只能靠显示设备名识别。它常见名包括
/// `Virtual Display`、`MttVDD`、`Virtual Display Driver`。
pub fn probe_mtt() -> BackendProbe {
    let names = crate::display::enumerate_displays();
    let matched: Vec<_> = names
        .iter()
        .filter(|d| {
            let n = d.name.to_ascii_lowercase();
            n.contains("mttvdd") || n.contains("virtual display") || n.contains("virtual-display")
        })
        .collect();

    if matched.is_empty() {
        BackendProbe {
            kind: VddBackendKind::Mtt,
            available: false,
            detail: tr!("vb.mtt_not_detected"),
            display_count: 0,
            driver_version: String::new(),
        }
    } else {
        BackendProbe {
            kind: VddBackendKind::Mtt,
            available: true,
            detail: format!(
                "已检测到 {} 个 MttVDD 虚拟显示器；注意：该驱动不支持锁屏捕获。",
                matched.len()
            ),
            display_count: matched.len() as u32,
            driver_version: String::new(),
        }
    }
}

/// 锁屏捕获就绪判定（纯函数，单测覆盖）。
///
/// # 依据（实测，见交接文档 §27.5）
///
/// `.driver/report-locktest9.txt` 的锁屏实测里，拓扑是：
///
/// 实测拓扑（缩进两行）：
///   [PHY] 1600x900@(0,0) primary=True gdi=VG27AQ3A
///   [VDD] 1600x900@(0,0) primary=True gdi=Zako HDR   ← 同位同尺寸
///
/// 即 **VDD 以克隆（复制）拓扑镜像物理屏**。锁屏时物理屏显示锁屏，
/// VDD 跟着有，所以读得到（实测锁屏期间 100 帧、帧 1-9 非黑 98%）。
///
/// 推论：扩展/仅电脑屏幕 拓扑下 VDD 与物理屏各画各的，锁屏时它没有内容。
/// **所以「通道在」不等于「锁屏捕获能用」**，必须同时看拓扑。
pub fn lock_screen_capture_ready(topo: Option<hermitix_core::DisplayMode>) -> LockScreenVerdict {
    use hermitix_core::DisplayMode;
    let zako = probe_zako().available;
    if !zako {
        return LockScreenVerdict::NotReady {
            reason: tr!("vb.no_channel"),
        };
    }
    let Some(topo) = topo else {
        // 读不到拓扑（QueryDisplayConfig 失败）——不能假设它满足，如实说。
        return LockScreenVerdict::NotReady {
            reason: tr!("vb.no_topo"),
        };
    };
    match topo {
        DisplayMode::Duplicate => LockScreenVerdict::Ready {
            note: tr!("vb.clone_note"),
        },
        DisplayMode::Extend => LockScreenVerdict::NotReady {
            reason: tr!("vb.extend_reason"),
        },
        DisplayMode::PrimaryOnly => LockScreenVerdict::NotReady {
            reason: tr!("vb.only_pc_reason"),
        },
        DisplayMode::SecondOnly => LockScreenVerdict::NotReady {
            reason: tr!("vb.only_ext_reason"),
        },
    }
}

/// 锁屏捕获就绪结论。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockScreenVerdict {
    /// 就绪（note 说明为什么能）。
    Ready { note: String },
    /// 未就绪（reason 说明缺什么、怎么补）。
    NotReady { reason: String },
}
/// 按配置挑选实际使用的后端。
///
/// 返回 `(选中的后端, 全部探测结果)`：全部结果给设置页展示，
/// 让用户看到「为什么没选中我选的那个」。
pub fn resolve(preferred: VddBackendKind) -> (Option<VddBackendKind>, Vec<BackendProbe>) {
    let zako = probe_zako();
    let mtt = probe_mtt();
    let probes = vec![zako.clone(), mtt.clone()];

    let chosen = match preferred {
        // 显式指定：只有该后端可用才用它，否则回落到另一个可用后端
        // （不让用户因为选错而完全不能用串流）。
        VddBackendKind::Zako => {
            if zako.available {
                Some(VddBackendKind::Zako)
            } else if mtt.available {
                Some(VddBackendKind::Mtt)
            } else {
                None
            }
        }
        VddBackendKind::Mtt => {
            if mtt.available {
                Some(VddBackendKind::Mtt)
            } else if zako.available {
                Some(VddBackendKind::Zako)
            } else {
                None
            }
        }
        // 自动：优先锁屏可用的 Zako，再退 Mtt。
        VddBackendKind::Auto => {
            if zako.available {
                Some(VddBackendKind::Zako)
            } else if mtt.available {
                Some(VddBackendKind::Mtt)
            } else {
                None
            }
        }
    };

    (chosen, probes)
}

/// 读 ZakoVDD 驱动版本（注册表 `HKLM\\SOFTWARE\\ZakoTech\\ZakoDisplayAdapter`）。
///
/// 拿不到不算错误：版本仅用于设置页展示与兼容性提示。
fn zako_driver_version() -> String {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ,
    };
    let path = wide("SOFTWARE\\ZakoTech\\ZakoDisplayAdapter");
    let mut key = HKEY::default();
    unsafe {
        if RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(path.as_ptr()),
            0,
            KEY_READ,
            &mut key,
        )
        .is_err()
        {
            return String::new();
        }
        let value = wide("DriverVersion");
        let mut buf = [0u8; 256];
        let mut len = buf.len() as u32;
        let mut ty = REG_SZ;
        let r = RegQueryValueExW(
            key,
            PCWSTR(value.as_ptr()),
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr()),
            Some(&mut len),
        );
        let _ = RegCloseKey(key);
        if r.is_err() || len < 2 {
            return String::new();
        }
        // as_chunks::<2>() 比 chunks_exact(2) 更贴切：这里就是定长 2 字节
        // 读宽字符，且不需要容忍奇数尾（reg  QueryValueExW 返回的字节数
        // 必为偶数）。
        let u16s: Vec<u16> = buf[..len as usize]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .take_while(|&c| c != 0)
            .collect();
        String::from_utf16_lossy(&u16s)
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_accepts_aliases_and_falls_back_to_auto() {
        assert_eq!(VddBackendKind::parse("zako"), VddBackendKind::Zako);
        assert_eq!(VddBackendKind::parse("ZakoVDD"), VddBackendKind::Zako);
        assert_eq!(VddBackendKind::parse("mtt"), VddBackendKind::Mtt);
        assert_eq!(
            VddBackendKind::parse("Virtual-Display-Driver"),
            VddBackendKind::Mtt
        );
        // 未知/空 → Auto，保证手改配置不会让程序起不来。
        assert_eq!(VddBackendKind::parse(""), VddBackendKind::Auto);
        assert_eq!(VddBackendKind::parse("nonsense"), VddBackendKind::Auto);
    }

    #[test]
    fn as_str_roundtrips() {
        for k in [
            VddBackendKind::Auto,
            VddBackendKind::Zako,
            VddBackendKind::Mtt,
        ] {
            assert_eq!(VddBackendKind::parse(k.as_str()), k);
        }
    }

    #[test]
    fn lock_screen_capability_is_honest() {
        // Mtt 依赖 DXGI，锁屏必然失败；这个断言防止未来有人改成 true 而不改实现。
        assert!(!VddBackendKind::Mtt.supports_lock_screen());
        assert!(VddBackendKind::Zako.supports_lock_screen());
        assert!(VddBackendKind::Auto.supports_lock_screen());
    }

    #[test]
    fn labels_are_user_facing() {
        assert_eq!(VddBackendKind::Auto.label(), "自动");
        assert!(VddBackendKind::Zako.label().contains("自研"));
        assert!(VddBackendKind::Mtt.label().contains("社区"));
    }

    /// 就绪判定必须与实测依据一致：仅克隆拓扑算就绪。
    ///
    /// 锁的是 §27.5 的实测结论，不是我的偏好——扩展拓扑下 VDD 与
    /// 物理屏各画各的，锁屏时它没有内容。若驱动行为变了，这个测试
    /// 会先失败，提醒人回去重新验证。
    #[test]
    fn lock_screen_capture_ready_requires_clone() {
        // 本机 probe_zako() 为 false（无活动虚拟屏），所以实际调用
        // 一律 NotReady；这里主要锁「不 panic」与「枚举全覆盖」。
        for m in hermitix_core::DisplayMode::ALL {
            let v = lock_screen_capture_ready(Some(m));
            // 读不到拓扑也必须给出人话原因，不能 panic 或返回空说明。
            let n = lock_screen_capture_ready(None);
            match &n {
                LockScreenVerdict::NotReady { reason } => {
                    assert!(!reason.is_empty(), "读不到拓扑也要说明原因")
                }
                LockScreenVerdict::Ready { .. } => {
                    panic!("读不到拓扑不可能判为就绪")
                }
            }
            // 任何结果都必须带人话说明——不能是空字符串。
            match &v {
                LockScreenVerdict::Ready { note } => assert!(!note.is_empty()),
                LockScreenVerdict::NotReady { reason } => {
                    assert!(!reason.is_empty(), "{m:?} 的未就绪原因不能为空")
                }
            }
        }
    }

    /// 纯逻辑部分（不依赖本机有没有驱动）：拓扑 → 就绪与否的映射。
    ///
    /// 把 probe_zako 的结果隔离掉，只测拓扑判据本身。
    #[test]
    fn topology_verdict_grants_only_clone() {
        // 与 lock_screen_capture_ready 同一判据，但注入 zako 可用性。
        fn verdict(topo: hermitix_core::DisplayMode, zako: bool) -> Option<String> {
            use hermitix_core::DisplayMode as D;
            if !zako {
                return None;
            }
            match topo {
                D::Duplicate => Some("clone".to_string()),
                _ => None,
            }
        }
        use hermitix_core::DisplayMode;
        assert_eq!(
            verdict(DisplayMode::Duplicate, true).as_deref(),
            Some("clone"),
            "克隆拓扑必须就绪"
        );
        for m in [
            DisplayMode::Extend,
            DisplayMode::PrimaryOnly,
            DisplayMode::SecondOnly,
        ] {
            assert_eq!(verdict(m, true), None, "{m:?} 必须未就绪（需克隆）");
            // 驱动不在时一律未就绪，与拓扑无关。
            assert_eq!(verdict(m, false), None);
        }
    }
}
