//! Windows 会话环境探测：给 GPU/输入失败补一句「为什么被拒」的可读证据。
//!
//! 现场定位（0x80070005 拒绝访问同时击中 DXGI DuplicateOutput、截屏与输入注入）
//! 反复指向同一结论：根因不在应用代码，而在**会话环境**——RDP 远程会话、
//! 锁屏、安全桌面（UAC/登录界面）下，桌面复制与跨进程输入注入都会被系统拒绝。
//! 本模块把环境差异固化成一句人话，供 runtime 失败分类与状态栏直接引用：
//! 用户据此即可自行恢复（回到本地控制台会话），而不是反复重启应用。
//!
//! M4-A（v0.3.6）：`host_session_state` 把同一套探测映射为协议语义的
//! [`HostSessionState`]，随握手 ACK 回传客户端，驱动 M4-B 登录引导卡片。
//!
//! M4-C（v0.3.6）：`attempt_host_login` 把客户端经加密通道发来的主机账号口令
//! 落到本机校验（`LogonUserW`）并尽力恢复桌面可见性（`tscon` 回控制台），
//! 与 Moonlight/Sunshine「凭证送主机、主机负责解锁」的语义对齐；
//! 凭证只在内存与一次系统调用内存活，不写盘、不进配置。

use hermitix_core::{HostCredential, LoginOutcome, LoginReport};
use hermitix_session::HostSessionState;

/// 当前会话环境的一句话描述（供失败日志 / 状态栏引用）。
pub fn session_kind() -> String {
    if is_remote_session() {
        format!("RDP 远程会话（会话 {}）", session_id())
    } else if on_secure_desktop() {
        "锁屏/安全桌面（UAC 或登录界面）".to_string()
    } else {
        format!("本地控制台会话（会话 {}）", session_id())
    }
}

/// 快速判定：当前环境是否可做 DXGI 桌面复制与输入注入（本地控制台桌面 = true）。
/// RDP/锁屏/安全桌面 = false——此时 GPU 路径必然被拒，调用方应据此给出
/// 引导而不是静默降级（CPU 兜底 + 后台重试的策略见 runtime::run_host_capture）。
/// Windows 下仅测试引用（host_session_state 的 non-Windows 分支与单测）；
/// 加 allow 避免 bin 目标死代码警告（探测语义本身保留，勿删）。
#[allow(dead_code)]
pub fn desktop_automation_available() -> bool {
    !is_remote_session() && !on_secure_desktop()
}

/// 本机会话状态 → 协议语义（M4-A，v0.3.6）：主机侧 `HandshakeResponder`
/// 的状态探针（`fn` 指针，每次 accept 调一次）。远程会话优先判定——
/// RDP 内开锁屏时 `on_secure_desktop` 也可能为真，但 RDP 语义更贴近
/// 「桌面被远控占用/最小化即冻屏」的用户可操作步骤（回控制台会话）。
///
/// 非 Windows 平台无从探测桌面与远程会话：按 Unknown 保守回报
/// （客户端弹引导卡片但不误导「可用」），与协议「探测失败不当可用」一致。
pub fn host_session_state() -> HostSessionState {
    #[cfg(windows)]
    {
        if is_remote_session() {
            HostSessionState::RdpRemote
        } else if on_secure_desktop() {
            HostSessionState::SecureDesktop
        } else {
            HostSessionState::Available
        }
    }
    #[cfg(not(windows))]
    {
        let _ = desktop_automation_available();
        HostSessionState::Unknown
    }
}

// ---- Windows 实现 -------------------------------------------------------------

/// M4-C 凭证登录（v0.3.6）：校验客户端发来的主机账号口令，并尽力恢复桌面可见性。
///
/// 两步（均在主机本地执行；凭证只进内存，一次调用后即可丢弃）：
/// 1. `LogonUserW`（交互式登录）校验账号口令——远程会话/锁屏环境同样可执行；
/// 2. 校验通过且本进程不在控制台会话时，用 `tscon <本会话> /dest:console`
///    把会话交还物理控制台（RDP 占用时恢复桌面输出的免重启路径）。
///
/// 权限边界（《远程连接与桌面会话设计》§12 M4-C）：
/// - 锁屏/安全桌面场景口令校验可通过，但 Windows 禁止向安全桌面注入输入，
///   `AutoAdminLogon` 仅重启后生效——回执如实告知需本机解锁，不谎称成功；
/// - 非 Windows / 无交互登录权限 / 其他系统错误 → [`LoginOutcome::Unsupported`]。
pub fn attempt_host_login(cred: &HostCredential) -> LoginReport {
    #[cfg(windows)]
    {
        match validate_credential(&cred.user, &cred.password) {
            Err(why) => match why.code {
                // 1326 ERROR_LOGON_FAILURE：用户名不存在或口令错误。
                1326 => LoginReport::new(
                    LoginOutcome::WrongCredential,
                    format!("账号或口令错误（{why}）"),
                ),
                _ => LoginReport::new(
                    LoginOutcome::Unsupported,
                    format!("主机无法校验凭证：{why}"),
                ),
            },
            Ok(()) => {
                if on_secure_desktop() {
                    // 口令正确，但锁屏/安全桌面不能代为注入输入（设计文档 §12 权限边界）。
                    return LoginReport::new(
                        LoginOutcome::Accepted,
                        "口令已通过主机校验；主机当前处于锁屏/安全桌面——请在本机输入口令解除锁屏\
                         （Windows 不允许向安全桌面注入输入；解除后画面自动恢复）",
                    );
                }
                match try_console_reattach() {
                    Ok(how) => LoginReport::new(
                        LoginOutcome::Accepted,
                        format!("口令已通过主机校验；{how}——桌面正在恢复，画面随后自动继续"),
                    ),
                    Err(why) => LoginReport::new(
                        LoginOutcome::Accepted,
                        format!(
                            "口令已通过主机校验；{why}——可手动断开远程会话/在本机登录后重试"
                        ),
                    ),
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = cred;
        LoginReport::new(
            LoginOutcome::Unsupported,
            "凭证登录目前仅支持 Windows 主机（主机校验主机侧口令）",
        )
    }
}

/// `LogonUserW` 校验失败的可读原因（携带原始 Win32 错误码，供 1326 判别）。
#[cfg(windows)]
pub struct LogonFailure {
    pub code: u32,
    pub text: String,
}

#[cfg(windows)]
impl std::fmt::Display for LogonFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Win32 错误 0x{:04X}: {}", self.code, self.text)
    }
}

/// `LogonUserW`（LOGON32_LOGON_INTERACTIVE）校验账号口令。
/// Ok = 口令正确（令牌随即关闭，仅作校验）；Err = 失败原因（含错误码）。
#[cfg(windows)]
pub fn validate_credential(user: &str, password: &str) -> Result<(), LogonFailure> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        LOGON32_LOGON_INTERACTIVE, LOGON32_PROVIDER_DEFAULT, LogonUserW,
    };
    let mut user_w: Vec<u16> = user.encode_utf16().chain(std::iter::once(0)).collect();
    let mut pass_w: Vec<u16> = password.encode_utf16().chain(std::iter::once(0)).collect();
    let mut token = HANDLE::default();
    // 域传 null：由系统按 `主机\用户` / `用户@域` / `.\用户` 自行解析。
    let Ok(()) = (unsafe {
        LogonUserW(
            windows::core::PCWSTR(user_w.as_mut_ptr()),
            windows::core::PCWSTR::null(),
            windows::core::PCWSTR(pass_w.as_mut_ptr()),
            LOGON32_LOGON_INTERACTIVE,
            LOGON32_PROVIDER_DEFAULT,
            &mut token,
        )
    }) else {
        let err = windows::core::Error::from_win32();
        // windows-rs 的 HRESULT 来自 HRESULT_FROM_WIN32：低位即 Win32 错误码。
        let code = (err.code().0 as u32) & 0xFFFF;
        return Err(LogonFailure {
            code,
            text: err.message().to_string(),
        });
    };
    // 仅校验：拿到令牌即关闭，不派生进程、不缓存任何凭据。
    unsafe {
        let _ = CloseHandle(token);
    }
    Ok(())
}

/// 子进程输出按系统 ANSI 代码页（CP_ACP，中文 Windows = GBK/cp936）解码。
/// tscon 等系统工具的 stderr 输出是 ANSI 而非 UTF-8——v0.5.1 用
/// from_utf8_lossy 按 UTF-8 解码 GBK 字节，中文整段变成 U+FFFD 替换符
/// （用户实机截图「自动交还控制台失败（tscon …❖❖❖…）」）。CP_ACP 在
/// 系统开启 UTF-8 代码页时即 UTF-8，两种环境都正确；转换失败回退 UTF-8。
#[cfg(windows)]
fn ansi_lossy(bytes: &[u8]) -> String {
    use windows::Win32::Globalization::{CP_ACP, MultiByteToWideChar};
    if bytes.is_empty() {
        return String::new();
    }
    // 先量后转：None 传参得所需 UTF-16 长度，再实转。
    use windows::Win32::Globalization::MULTI_BYTE_TO_WIDE_CHAR_FLAGS;
    let len =
        unsafe { MultiByteToWideChar(CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, None) };
    if len <= 0 {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    let mut wide = vec![0u16; len as usize];
    let written = unsafe {
        MultiByteToWideChar(CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, Some(&mut wide))
    };
    if written <= 0 {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    String::from_utf16_lossy(&wide[..written as usize])
}

/// 把本会话交还物理控制台（`tscon <session> /dest:console`）。
/// Ok = 已在控制台或成功执行；Err = 执行失败原因（人话）。
#[cfg(windows)]
pub fn try_console_reattach() -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let current = session_id();
    let active = active_console_session_id();
    if active != u32::MAX && current == active {
        return Ok("本进程已在控制台会话".to_string());
    }
    // tscon 只会话归属者可用；非同用户/权限受限时如实回报，不改写注册表（需管理员）。
    let output = Command::new("tscon.exe")
        .arg(current.to_string())
        .arg("/dest:console")
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    match output {
        Ok(out) if out.status.success() => Ok(format!(
            "已执行 tscon {current} /dest:console（会话交还控制台）"
        )),
        Ok(out) => {
            let mut detail = ansi_lossy(&out.stderr).trim().to_string();
            if detail.is_empty() {
                detail = ansi_lossy(&out.stdout).trim().to_string();
            }
            Err(format!(
                "自动交还控制台失败（tscon {current} /dest:console{detail}）"
            ))
        }
        Err(e) => Err(format!("自动交还控制台失败：无法执行 tscon（{e}）")),
    }
}

/// 当前物理控制台会话 ID（WTSGetActiveConsoleSessionId；无控制台时 u32::MAX）。
#[cfg(windows)]
pub fn active_console_session_id() -> u32 {
    use windows::Win32::System::RemoteDesktop::WTSGetActiveConsoleSessionId;
    unsafe { WTSGetActiveConsoleSessionId() }
}

#[cfg(windows)]
pub fn is_remote_session() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};
    unsafe { GetSystemMetrics(SM_REMOTESESSION) != 0 }
}

#[cfg(windows)]
pub fn on_secure_desktop() -> bool {
    use windows::Win32::System::StationsAndDesktops::{
        DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, OpenInputDesktop,
    };
    // 锁屏/安全桌面（UAC、登录界面）下，输入桌面是 Winlogon / Secure Desktop，
    // 普通进程 OpenInputDesktop 必得 ERROR_ACCESS_DENIED——与现场「拒绝访问」同源。
    let h = unsafe {
        OpenInputDesktop(
            DESKTOP_CONTROL_FLAGS(0),
            false,
            DESKTOP_READOBJECTS,
        )
    };
    h.is_err()
}

#[cfg(windows)]
fn session_id() -> u32 {
    use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    let mut id = 0u32;
    if unsafe { ProcessIdToSessionId(std::process::id(), &mut id) }.is_ok() {
        id
    } else {
        0
    }
}

// ---- 非 Windows 平台：统一报「本地控制台」（其他平台的会话语义另论）----

#[cfg(not(windows))]
pub fn is_remote_session() -> bool {
    false
}

#[cfg(not(windows))]
pub fn on_secure_desktop() -> bool {
    false
}

#[cfg(not(windows))]
fn session_id() -> u32 {
    0
}

#[cfg(test)]
mod tests {
    use hermitix_session::HostSessionState;

    /// M4-A 探针（v0.3.6）：任何环境下都必须回报四态之一，且 reason 非空
    /// （客户端引导卡片直接消费它）；不断言具体落到哪一态——取决于测试机
    /// 当时是否处于 RDP/锁屏（CI 与开发机都各异）。
    #[test]
    fn host_session_state_is_one_of_four_with_readable_reason() {
        let state = super::host_session_state();
        assert!(
            matches!(
                state,
                HostSessionState::Available
                    | HostSessionState::RdpRemote
                    | HostSessionState::SecureDesktop
                    | HostSessionState::Unknown
            ),
            "探针回报了约定外状态: {state:?}"
        );
        assert!(!state.reason().is_empty());
        // Windows：控制台桌面（本地、未锁屏）时探测结论应与桌面自动化可用性
        // 一致；非 Windows 无从探测，恒 Unknown（保守引导），不做该断言。
        #[cfg(windows)]
        if super::desktop_automation_available() {
            assert_eq!(state, HostSessionState::Available);
        } else {
            assert!(state.needs_guidance());
        }
    }

    /// M4-C：明显不存在的账号 + 错口令必须判「账号或口令错误」（1326），
    /// 而不是「不支持」——客户端据此提示用户改口令而非放弃。
    #[test]
    #[cfg(windows)]
    fn unknown_credentials_map_to_wrong_credential() {
        let report = super::attempt_host_login(&hermitix_core::HostCredential {
            user: "__hermitix_probe_no_such_user__".into(),
            password: "definitely-not-it".into(),
        });
        assert_eq!(
            report.outcome,
            hermitix_core::LoginOutcome::WrongCredential,
            "探测回报了约定外结论: {report:?}"
        );
        assert!(!report.detail.trim().is_empty());
    }

    /// M4-C：任何环境下回执都必须带「下一步人话」（客户端状态行直出 detail）。
    #[test]
    fn login_report_detail_is_always_actionable() {
        let report = super::attempt_host_login(&hermitix_core::HostCredential {
            user: " whoever ".trim().into(),
            password: "x".into(),
        });
        assert!(!report.outcome.label().is_empty());
        assert!(!report.detail.trim().is_empty(), "detail 不得为空");
    }
}