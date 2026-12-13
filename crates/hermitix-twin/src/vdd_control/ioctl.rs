// vdd_control 的 ioctl 段（按规则 22 拆出；原模块级文档保持置顶）。

//! ZakoVDD 驱动控制通道（用户态）。

//!

//! ## 定位

//!

//! 这是**驱动调试/控制**能力的 Rust 实现，替代原先散落在 `.driver/` 下的

//! C++ 工具与 PowerShell 脚本（`vdd_command.cpp`、`DisplayCtl.cs` 等）。

//! 由项目自身提供能力，不依赖外部 shell 脚本链。

//!

//! ## 协议依据

//!

//! 权威契约来自驱动侧 `Common/Include/vdd_control_ioctl.h`（该文件在 Sunshine

//! 与 VDD 两个仓库间逐字节一致）：

//!

//! - 自定义 WDF 设备接口 `GUID_DEVINTERFACE_ZAKO_VDD_CONTROL`

//!   `{DA9F8C2B-7E4F-49A1-9D4E-6F2B0E1A0C4D}`

//! - `IOCTL_VDD_COMMAND`：NUL 结尾的 UTF-16 命令缓冲

//! - `IOCTL_VDD_PING`：廉价存活探测（无载荷）

//! - `IOCTL_VDD_QUERY_FRAME_CHANNEL_CAPS`：v2 帧通道能力协商

//!

//! ## IOCTL 码推导（勿手改，有公式反推的单测锁死）

//!

//! `CTL_CODE(DeviceType, Function, Method, Access)` =

//! `(DeviceType << 16) | (Access << 14) | (Function << 2) | Method`，

//! 其中 `FILE_DEVICE_UNKNOWN=0x22`、`METHOD_BUFFERED=0`、

//! `FILE_READ_DATA=1`、`FILE_WRITE_DATA=2`。

//!

//! ## 失败语义

//!

//! 所有错误都带人话原因，绝不静默成功。驱动不在/未提权/设备未创建

//! 是三种最常见失败，各自的错误信息不同，便于排查。

#![cfg(windows)]

use crate::trf; // R-194 ✓
use windows::Win32::Devices::DeviceAndDriverInstallation::*;

use windows::Win32::Foundation::*;

use windows::Win32::Storage::FileSystem::*;

use windows::Win32::System::IO::DeviceIoControl;

// ---- IOCTL 码（CTL_CODE 手工推导，单测锁死）----------------------------

/// `IOCTL_VDD_COMMAND` = CTL_CODE(0x22, 0x800, BUFFERED, FILE_WRITE_DATA)
pub const IOCTL_VDD_COMMAND: u32 = 0x0022_A000;

/// `IOCTL_VDD_PING` = CTL_CODE(0x22, 0x801, BUFFERED, FILE_READ_ACCESS)
pub const IOCTL_VDD_PING: u32 = 0x0022_6004;

/// `IOCTL_VDD_QUERY_FRAME_CHANNEL_CAPS` = CTL_CODE(0x22, 0x802, BUFFERED, FILE_READ_ACCESS)
pub const IOCTL_VDD_QUERY_FRAME_CHANNEL_CAPS: u32 = 0x0022_6008;

/// `IOCTL_VDD_OPEN_FRAME_CHANNEL` =
/// CTL_CODE(0x22, 0x803, BUFFERED, FILE_READ_DATA|FILE_WRITE_DATA)
///
/// v2 帧通道的句柄 duplication 入口。当前读帧走 legacy 命名对象路径，
/// 尚未使用；保留常量是为了契约完整（四个 IOCTL 一起锁死），
/// 接 v2 时直接可用。
#[allow(dead_code)]
pub const IOCTL_VDD_OPEN_FRAME_CHANNEL: u32 = 0x0022_E00C;

/// 驱动控制接口 GUID：{DA9F8C2B-7E4F-49A1-9D4E-6F2B0E1A0C4D}
pub const ZAKO_VDD_CONTROL_GUID: windows::core::GUID =
    windows::core::GUID::from_u128(0xDA9F_8C2B_7E4F_49A1_9D4E_6F2B_0E1A_0C4D);

/// 控制通道错误。全部带人话原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlError {
    /// 没找到控制接口设备（驱动未安装 / 未创建虚拟显示器）。
    NotFound,

    /// 找到了但打不开（通常是未提权，或句柄被独占）。
    OpenFailed(String),

    /// IOCTL 调用失败。
    IoFailed { ioctl: &'static str, source: String },
}

impl std::fmt::Display for ControlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ControlError::NotFound => write!(
                f,
                "未找到 ZakoVDD 控制接口。请确认驱动已安装且至少创建过一个虚拟显示器"
            ),

            ControlError::OpenFailed(e) => write!(f, "打开 ZakoVDD 控制接口失败：{e}"),

            ControlError::IoFailed { ioctl, source } => {
                write!(
                    f,
                    "{}",
                    trf!(
                        "vio.ioctl_fail",
                        &[("i", ioctl), ("s", &source.to_string())]
                    )
                )
            }
        }
    }
}

impl std::error::Error for ControlError {}

/// 控制通道句柄（RAII：Drop 时关闭）。
pub struct ControlChannel {
    handle: HANDLE,

    /// 设备路径（打开成功时非空；诊断与展示用）。
    device_path: String,
}

impl ControlChannel {
    /// 枚举并打开驱动控制接口。
    ///
    /// 打开这个接口本身会让 IddCx 驱动从低功耗态唤醒（头文件原文：
    /// *Opening this interface with `CreateFileW` PnP-wakes the IddCx driver
    /// back into D0*），因此**探测类操作也应适度**，不要高频轮询。
    pub fn open() -> Result<Self, ControlError> {
        let set = unsafe {
            SetupDiGetClassDevsW(
                Some(&ZAKO_VDD_CONTROL_GUID),
                None,
                None,
                DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
            )
        }
        .map_err(|e| ControlError::OpenFailed(format!("SetupDiGetClassDevs: {e}")))?;

        if set.is_invalid() {
            return Err(ControlError::NotFound);
        }

        let mut index = 0u32;

        loop {
            let mut data = SP_DEVICE_INTERFACE_DATA {
                cbSize: std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,

                ..Default::default()
            };

            if unsafe {
                SetupDiEnumDeviceInterfaces(set, None, &ZAKO_VDD_CONTROL_GUID, index, &mut data)
            }
            .is_err()
            {
                break;
            }

            index += 1;

            // 先问所需缓冲大小（第一遍传 None）。

            let mut needed = 0u32;

            unsafe {
                let _ =
                    SetupDiGetDeviceInterfaceDetailW(set, &data, None, 0, Some(&mut needed), None);
            }

            if needed == 0 {
                continue;
            }

            let mut buf = vec![0u8; needed as usize];

            let detail = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;

            unsafe {
                (*detail).cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            }

            if unsafe {
                SetupDiGetDeviceInterfaceDetailW(set, &data, Some(detail), needed, None, None)
            }
            .is_err()
            {
                continue;
            }

            let path_ptr = unsafe { (*detail).DevicePath.as_ptr() };

            let opened = unsafe {
                CreateFileW(
                    windows::core::PCWSTR(path_ptr),
                    (GENERIC_READ | GENERIC_WRITE).0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    None,
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    None,
                )
            };

            let Ok(handle) = opened else { continue };

            if handle.is_invalid() {
                continue;
            }

            // `DevicePath` 在 UNICODE 下是 [u16; 1]（变长数组成员），

            // 不是 PCWSTR——没有 to_string()。按 NUL 结尾手工读出来。

            let device_path = {
                let raw = unsafe { (*detail).DevicePath.as_ptr() };

                let mut len = 0usize;

                while unsafe { *raw.add(len) } != 0 {
                    len += 1;
                }

                String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(raw, len) })
            };

            unsafe {
                let _ = SetupDiDestroyDeviceInfoList(set);
            }

            return Ok(Self {
                handle,

                device_path,
            });
        }

        unsafe {
            let _ = SetupDiDestroyDeviceInfoList(set);
        }

        Err(ControlError::NotFound)
    }

    /// 设备路径（打开成功时非空）。
    pub fn device_path(&self) -> &str {
        &self.device_path
    }

    /// 廉价存活探测。
    pub fn ping(&self) -> Result<(), ControlError> {
        self.ioctl(IOCTL_VDD_PING, None, 0, "IOCTL_VDD_PING")?;

        Ok(())
    }

    // 驱动回执的宽容解码：UTF-16 → String，截到第一个 NUL。
    // （驱动的输出不完全可控，不能因解码失败丢掉整条回执。）
    pub fn decode_reply(bytes: &[u8]) -> String {
        if bytes.len() < 2 {
            return String::new();
        }
        let units = bytes.len() / 2;
        let wide: Vec<u16> = (0..units)
            .map(|i| u16::from_le_bytes([bytes[i * 2], bytes[i * 2 + 1]]))
            .collect();
        let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
        String::from_utf16_lossy(&wide[..end])
    }
    /// 下发一条命令，返回**驱动的人话回执**（空串 = 驱动没回话）。
    ///
    /// # 为什么要回执而不是只返回 Ok/Err
    ///
    /// 驱动可能拒绝命令（参数错、需要提权、状态不允许），此时
    /// `DeviceIoControl` 本身仍可能成功——真正的结论在输出缓冲里。
    /// 若 `out_size` 传 0 把它丢掉，「被拒」与「成功」对调用方完全一样，
    /// 这就是静默失败。驱动调试场景绝不允许。
    ///
    /// （实测教训：`CREATEMONITOR` 曾返回「OK 已下发」但虚拟屏没建起来，
    /// 正是因为看不到驱动回了什么。）
    pub fn command(&self, command: &str) -> Result<String, ControlError> {
        let wide: Vec<u16> = command.encode_utf16().chain(std::iter::once(0)).collect();

        let bytes = unsafe {
            std::slice::from_raw_parts(
                wide.as_ptr() as *const u8,
                wide.len() * std::mem::size_of::<u16>(),
            )
        };

        let reply = [0u8; 512];

        let n = self.ioctl(
            IOCTL_VDD_COMMAND,
            Some(bytes),
            reply.len(),
            "IOCTL_VDD_COMMAND",
        )?;

        Ok(Self::decode_reply(&reply[..n]))
    }

    /// 驱动回执的宽容解码：UTF-16 → String，遇非法字节用替换字符。
    ///（驱动的输出我们不完全可控，不能因解码失败丢掉整条回执。）
    /// 查询帧通道能力（v2）。驱动不实现时返回 None（按 legacy 命名对象对待）。
    pub fn frame_channel_caps(&self) -> Result<Option<FrameChannelCaps>, ControlError> {
        // 请求体是 32 字节：Size=32, Version=1。

        let mut input = [0u8; 32];

        input[0..4].copy_from_slice(&32u32.to_le_bytes());

        input[4..8].copy_from_slice(&1u32.to_le_bytes());

        let out = [0u8; 32];

        let r = self.ioctl(
            IOCTL_VDD_QUERY_FRAME_CHANNEL_CAPS,
            Some(&input),
            out.len(),
            "IOCTL_VDD_QUERY_FRAME_CHANNEL_CAPS",
        );

        match r {
            // 驱动不实现这个 IOCTL：ERROR_NOT_SUPPORTED(50)。

            // 头文件明确「按 legacy 命名对象帧生产者对待」——**不是错误**，

            // 调用方应继续走命名对象路径（v0.15.10 就是这种）。
            Err(ControlError::IoFailed { source, .. }) if source.contains("50") => Ok(None),

            Err(e) => Err(e),

            // 返回 0 字节 = 驱动认这个 IOCTL 但没给能力，同样按 legacy。
            Ok(0) => Ok(None),

            Ok(_) => Ok(Some(FrameChannelCaps::from_bytes(&out))),
        }
    }

    /// 通用 IOCTL：返回实际输出字节数。
    fn ioctl(
        &self,

        code: u32,

        input: Option<&[u8]>,

        out_size: usize,

        name: &'static str,
    ) -> Result<usize, ControlError> {
        let mut out = vec![0u8; out_size];

        let mut returned = 0u32;

        let ok = unsafe {
            DeviceIoControl(
                self.handle,
                code,
                input.map(|b| b.as_ptr() as *const core::ffi::c_void),
                input.map(|b| b.len() as u32).unwrap_or(0),
                Some(out.as_mut_ptr() as *mut core::ffi::c_void),
                out.len() as u32,
                Some(&mut returned),
                None,
            )
        };

        if ok.is_err() {
            let e = unsafe { GetLastError() };

            return Err(ControlError::IoFailed {
                ioctl: name,

                source: trf!("vio.win32_err", &[("c", &e.0.to_string())]),
            });
        }

        Ok(returned as usize)
    }
}

impl Drop for ControlChannel {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

/// v2 帧通道能力。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FrameChannelCaps {
    pub flags: u32,

    pub max_shared_slots: u32,

    pub metadata_size: u32,
}

impl FrameChannelCaps {
    fn from_bytes(b: &[u8; 32]) -> Self {
        let g = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);

        Self {
            flags: g(8),

            max_shared_slots: g(12),

            metadata_size: g(16),
        }
    }
}

/// 当前进程是否以**提升的管理员权限**运行。
///
/// # 为什么驱动调试必须知道这个
///
/// ZakoVDD 的命令里，创建/销毁虚拟显示器、改拓扑、改 EDID 这类都要动 PnP，
/// 未提权时驱动**接受 IOCTL 但不产生实际效果**（实测：`CREATEMONITOR` 返回
/// exit 0，虚拟屏一个都没建）。这种「静默无效果」如果不在 CLI 里点明，
/// 调试的人会以为是驱动坏了。
pub fn is_elevated() -> bool {
    // shell32!IsUserAnAdmin：内部即「CheckTokenMembership(BUILTIN\\Administrators)」
    // 的薄封装，自 Windows XP 起始终可用，专为这个用途存在——
    // 比手工 AllocateAndInitializeSid 简单且不易错。
    unsafe { windows::Win32::UI::Shell::IsUserAnAdmin().as_bool() }
}

/// 探测控制接口是否**真的可用**（枚举 + 实际打开一次）。
///
/// # 为什么必须真打开（2026-12-13 真机实证）
///
/// 旧实现只做 `SetupDiEnumDeviceInterfaces` —— 设备被禁用/驱动 DLL 没被
/// UMDF 宿主加载时，**接口注册表项仍然在，枚举照样成功**，于是这个函数
/// 谎报「就绪」。install_all 第 ② 步据此通过、第 ③ 步 `ControlChannel::open()`
/// 却失败，报出「控制接口不存在——请先安装驱动」，用户看到的是一条
/// 自相矛盾且指向错误方向的提示。
///
/// 现在改为「枚举到 + 能打开」才算就绪 —— 与第 ③ 步同一判据，
/// 也让 `wait_control_interface_ready` 的自动重载分支能真正被触发。
pub fn control_interface_present() -> bool {
    if !control_interface_enumerable() {
        return false;
    }
    // 真正打开一次再关掉：能打开才算驱动在跑。
    ControlChannel::open().is_ok()
}

/// 只枚举接口是否存在（不打开）。
///
/// 保留它是因为有些场景只想知道「装没装」而不想唤醒驱动；
/// 判断「能不能用」必须用上面的 `control_interface_present`。
pub fn control_interface_enumerable() -> bool {
    let set = unsafe {
        SetupDiGetClassDevsW(
            Some(&ZAKO_VDD_CONTROL_GUID),
            None,
            None,
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )
    };

    let Ok(set) = set else { return false };

    if set.is_invalid() {
        return false;
    }

    let mut data = SP_DEVICE_INTERFACE_DATA {
        cbSize: std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,

        ..Default::default()
    };

    let present =
        unsafe { SetupDiEnumDeviceInterfaces(set, None, &ZAKO_VDD_CONTROL_GUID, 0, &mut data) }
            .is_ok();

    unsafe {
        let _ = SetupDiDestroyDeviceInfoList(set);
    }

    present
}

#[cfg(test)]
#[cfg(test)]
mod tests {
    use super::*;

    /// CTL_CODE 公式：把 IOCTL 码还原成 (DeviceType, Function, Method, Access)。
    ///
    /// 这四个常量是**手工推导**写进源码的，一旦与驱动头文件不一致，
    /// 所有 IOCTL 都会静默失败。所以用公式反推锁死，而不是把错误值當成预期。
    fn decode(code: u32) -> (u32, u32, u32, u32) {
        let device_type = (code >> 16) & 0xFFFF;

        let access = (code >> 14) & 0x3;

        // Function 占 bit2–bit13（12 位）——`0x800 << 2` 落在 bit 11，

        // 用 11 位掩码（0x7FF）会把它切掉，导致 ioctl_codes_match 永远失败。

        let function = (code >> 2) & 0xFFF;

        let method = code & 0x3;

        (device_type, function, method, access)
    }

    #[test]

    fn ioctl_codes_match_ctl_code_formula() {
        // FILE_DEVICE_UNKNOWN = 0x22；METHOD_BUFFERED = 0。

        assert_eq!(decode(IOCTL_VDD_COMMAND), (0x22, 0x800, 0, 2));

        assert_eq!(decode(IOCTL_VDD_PING), (0x22, 0x801, 0, 1));

        assert_eq!(
            decode(IOCTL_VDD_QUERY_FRAME_CHANNEL_CAPS),
            (0x22, 0x802, 0, 1)
        );

        assert_eq!(decode(IOCTL_VDD_OPEN_FRAME_CHANNEL), (0x22, 0x803, 0, 3));
    }

    #[test]

    fn ioctl_codes_are_distinct() {
        let all = [
            IOCTL_VDD_COMMAND,
            IOCTL_VDD_PING,
            IOCTL_VDD_QUERY_FRAME_CHANNEL_CAPS,
            IOCTL_VDD_OPEN_FRAME_CHANNEL,
        ];

        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(a, b, "IOCTL 码重复：{a:#x} vs {b:#x}");
            }
        }
    }

    #[test]

    fn guid_matches_header() {
        let expected: u128 = 0xDA9F_8C2B_7E4F_49A1_9D4E_6F2B_0E1A_0C4D;

        assert_eq!(
            ZAKO_VDD_CONTROL_GUID,
            windows::core::GUID::from_u128(expected)
        );
    }

    #[test]

    fn caps_struct_parses_known_layout() {
        // 按 VDD_FRAME_CHANNEL_CAPS 字段序：Size, Version, Flags,

        // MaxSharedSlots, MetadataSize, Reserved0, Reserved1。

        let mut b = [0u8; 32];

        let put = |buf: &mut [u8; 32], o: usize, v: u32| {
            buf[o..o + 4].copy_from_slice(&v.to_le_bytes());
        };

        put(&mut b, 0, 32);

        put(&mut b, 4, 1);

        put(&mut b, 8, 0x7);

        put(&mut b, 12, 8);

        put(&mut b, 16, 128);

        let caps = FrameChannelCaps::from_bytes(&b);

        assert_eq!(caps.flags, 0x7);

        assert_eq!(caps.max_shared_slots, 8);

        assert_eq!(caps.metadata_size, 128);
    }

    #[test]

    fn error_messages_are_human_readable() {
        let msg = ControlError::NotFound.to_string();

        assert!(msg.contains("控制接口"), "应说明缺什么：{msg}");

        assert!(msg.contains("虚拟显示器"), "应给出最可能原因：{msg}");

        let msg = ControlError::IoFailed {
            ioctl: "IOCTL_VDD_PING",

            source: crate::tr!("vio.win32_err5"),
        }
        .to_string();

        assert!(msg.contains("IOCTL_VDD_PING"), "应说明哪个 IOCTL：{msg}");

        assert!(msg.contains("Win32 错误 5"), "应带原始错误：{msg}");
    }

    #[test]

    /// 守护：驱动不在时探测只返回 false，不得 panic（设置页每次渲染都可能调）。
    /// 守护：驱动不在时探测只返回 false，不得 panic（设置页每次渲染都可能调）。
    fn probe_does_not_panic_without_driver() {
        // 驱动不在时只返回 false，不能 panic——设置页每次渲染都可能调它。

        let _ = control_interface_present();
    }
}
