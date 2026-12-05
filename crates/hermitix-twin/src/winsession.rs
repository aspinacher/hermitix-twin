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
/// 2. 校验通过即尝试把桌面交还控制台（`tscon <目标会话> /dest:console`）——
///    **含锁屏/安全桌面态**：远程会话占用主机时，本机用户的会话只是被挤到
///    断开态（桌面仍在），接回即恢复画面；目标会话由
///    [`pick_reattach_target`] 按「同账号断开会话优先」裁决（见其文档）。
///
/// 权限边界（《远程连接与桌面会话设计》§12 M4-C）：
/// - 口令校验通过后一律尝试交还控制台；只有真锁屏（本进程会话就是控制台且
///   无同账号断开会话可接回）时才止步——Windows 禁止向安全桌面注入输入，
///   `AutoAdminLogon` 仅重启后生效，回执如实告知需本机解锁，不谎称成功；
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
                // 口令正确即尝试把桌面交还控制台——含锁屏/安全桌面态。
                // 用户实机报障根因（「对方设备在 RDP 登录中，凭证登录无效」）：
                // 远程会话占用主机时本机用户会话被挤到**断开态**、物理屏停在
                // 登录界面，on_secure_desktop() 为真；旧实现在这里直接放弃交还
                // 控制台、只提示「请本机解锁」——但断开会话的桌面还在，tscon
                // 接回即恢复，用户不必走到主机前输口令。仅当无断开会话可接回
                // （真锁屏/停在登录界面无已登录会话）时才如实引导本机输入口令。
                match try_console_reattach_for(&cred.user) {
                    Ok(out) => {
                        // 回执只承诺执行器确认过的事：应用自身会话随接管恢复桌面
                        // 才说「画面随后自动继续」；否则（服务会话/应用在被接管的
                        // 远程会话里）说实话——空头恢复承诺正是「登录不成功」观感
                        // 的来源之一（v0.9.x 报障）。
                        if on_secure_desktop() {
                            // 无可接回的断开会话（真锁屏）：Windows 禁止向安全
                            // 桌面注入输入，如实告知；主机若刚被远程会话占用过，
                            // 断开该远程会话通常也能恢复。
                            LoginReport::new(
                                LoginOutcome::Accepted,
                                format!(
                                    "口令已通过主机校验；{detail}。主机当前处于锁屏/安全桌面——Windows 不允许向安全桌面注入输入，请在本机输入口令解除锁屏（若主机正被远程会话占用，断开该远程会话后画面也会自动恢复）",
                                    detail = out.detail
                                ),
                            )
                        } else if out.own_on_console {
                            LoginReport::new(
                                LoginOutcome::Accepted,
                                format!(
                                    "口令已通过主机校验；{detail}——桌面正在恢复，画面随后自动继续",
                                    detail = out.detail
                                ),
                            )
                        } else {
                            LoginReport::new(
                                LoginOutcome::Accepted,
                                format!("口令已通过主机校验；{detail}", detail = out.detail),
                            )
                        }
                    }
                    Err(why) => {
                        if on_secure_desktop() {
                            LoginReport::new(
                                LoginOutcome::Accepted,
                                format!(
                                    "口令已通过主机校验；{why}；主机当前处于锁屏/安全桌面——请在本机输入口令解除锁屏，或结束占用控制台的远程会话后重试"
                                ),
                            )
                        } else {
                            LoginReport::new(
                                LoginOutcome::Accepted,
                                format!(
                                    "口令已通过主机校验；{why}——可手动断开远程会话/在本机登录后重试"
                                ),
                            )
                        }
                    }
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

/// 已登录会话快照（WTS 枚举，纯数据）：会话 id + 账号名 + 断开态 + 远程态。
/// 断开态 = 会话仍在内存、桌面完好，`tscon` 接回控制台即恢复画面——
/// RDP 占用主机时本机用户的会话正是这一态（用户报障「RDP 登录中主机的
/// 凭证登录无效」的事实源）。远程态 = 该会话由 RDP/mstsc 建立
/// （`WTSIsRemoteSession`）——用户要「把 RDP 登录踢出登录状态」时，
/// 它就是被 `WTSLogoffSession` 注销（而非仅断开）的对象。
///
/// 非 Windows 构建不会被运行时路径引用（接还控制台仅 Windows 实现），
/// allow(dead_code) 只为跨平台编译零告警，勿因「用不到」删除——纯函数与
/// 其单测是裁决逻辑的唯一锁。
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoggedOnSession {
    /// WTS 会话 id（`tscon <id>` 的目标）。
    pub id: u32,
    /// 该会话的登录账号（WTSUserName 回报；空账号 = 未登录会话，枚举时已剔除）。
    pub user: String,
    /// 是否断开态（WTSDisconnected）。
    pub disconnected: bool,
    /// 是否远程会话（RDP/mstsc；WTSIsRemoteSession）。
    pub remote: bool,
}

/// 账号名归一：取账号部分并小写——`域\用户` / `用户@域` / `.\用户` 三种
/// 输入形式统一到裸账号，供 WTS 回报账号与登录框任意输入形式对拍；形式
/// 差异不该让用户错过自己账号的断开会话（报障复现路径的一环）。
#[cfg_attr(not(windows), allow(dead_code))]
pub fn bare_user_name(user: &str) -> String {
    let raw = user.trim();
    let without_domain = raw.rsplit_once('\\').map_or(raw, |(_, u)| u);
    let account = without_domain
        .split_once('@')
        .map_or(without_domain, |(u, _)| u);
    account.trim().to_ascii_lowercase()
}

/// 选择「交还控制台」的目标会话（纯函数，单测覆盖——用户实机报障的复现
/// 路径锁死在这里）：
/// - **同账号的「本地 + 断开」会话优先**（其中本进程会话优先于其他同账号
///   断开会话）：桌面还在内存里，接回控制台即恢复，是凭证登录在这类主机上
///   唯一免走路的恢复路径；优先自己还避免「接回别的同账号会话 → 本进程会话
///   反被踢到断开 → 下次再踢回来」的会话乒乓。**远程**（RDP/mstsc）断开会话
///   一律不作目标——用户要的是把远程登录踢出登录状态，把断开的远程会话接上
///   控制台与目标相反；
/// - 枚举不可用（`sessions=None`：旧主机/权限受限）或无同账号断开会话：
///   本进程会话不在控制台就交还它自己（v0.3.6 起的行为，app 跑在远程会话
///   里时的恢复路径）；
/// - `None` = 已在控制台且无断开会话可接回（真锁屏 / 停在登录界面无已登录
///   会话）：调用方如实引导「本机输入口令」，不谎称已恢复。
#[cfg_attr(not(windows), allow(dead_code))]
pub fn pick_reattach_target(
    own: u32,
    console_active: u32,
    user: &str,
    sessions: Option<&[LoggedOnSession]>,
) -> Option<u32> {
    let bare = bare_user_name(user);
    if let Some(list) = sessions {
        // 本进程会话自己就是同账号断开会话：优先接回它自己（app 在其中，
        // 桌面/推流/输入全部就地恢复；接回别的同账号会话会把本进程会话踢到
        // 断开态，下次再触发又反过来踢——乒乓）。
        if let Some(hit) = list
            .iter()
            .find(|s| s.id == own && s.disconnected && bare_user_name(&s.user) == bare)
        {
            return Some(hit.id);
        }
        if let Some(hit) = list
            .iter()
            .find(|s| {
                s.disconnected && !s.remote && bare_user_name(&s.user) == bare
            })
        {
            return Some(hit.id);
        }
        // 同账号只剩断开的**远程**会话：不是接管目标——用户要的是「把 RDP
        // 登录踢出登录状态」，把断开的远程会话接上控制台与这个目标相反
        // （它的桌面应由控制台本地会话提供；真要它上控制台，用户本地操作
        // 即可）。故不设远程断开会话次选，直接走「本进程会话」回落。
    }
    if own != console_active {
        return Some(own);
    }
    None
}

/// 控制台接管计划（纯函数，单测覆盖——「把 RDP 登录踢出登录状态 + 当前
/// 登录成功」的裁决锁）：口令校验通过后主机要做的两件事。
///
/// - `reattach`：接回控制台的会话（[`pick_reattach_target`] 的裁决）——
///   被占用的本机会话/同账号断开会话接回后，桌面恢复、画面续推；
/// - `kick`：要**注销**（踢出登录状态）的会话——当前挂在控制台上的
///   **远程**会话（mstsc/RDP）。`tscon` 只会把它挤到断开态（仍登录着、
///   随时可重连），用户要的是「踢出登录状态」，故补 `WTSLogoffSession`。
///
/// 安全边界：kick 只打「占着控制台的远程会话」，且**绝不**是接管目标、也
/// **绝不**是本进程自己的会话（app 若就跑在被接管的远程会话里，注销它等于
/// 注销自己——那种形态如实告知，不硬踢）。
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TakeoverPlan {
    /// 接回控制台的目标会话（None = 无可接回目标）。
    pub reattach: Option<u32>,
    /// 要注销的占用会话（None = 无需/不可注销）。
    pub kick: Option<u32>,
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn plan_console_takeover(
    own: u32,
    console_active: u32,
    user: &str,
    sessions: Option<&[LoggedOnSession]>,
) -> TakeoverPlan {
    let reattach = pick_reattach_target(own, console_active, user, sessions);
    let kick = sessions.and_then(|list| {
        list.iter()
            .find(|s| {
                s.id == console_active
                    && s.remote
                    && Some(s.id) != reattach
                    && s.id != own
            })
            .map(|s| s.id)
    });
    TakeoverPlan { reattach, kick }
}

/// 枚举当前已登录会话（WTSEnumerateSessionsW + WTSUserName 回报账号）。
/// `None` = 枚举失败（旧主机/权限受限）——调用方按「只有本进程会话」处理；
/// `Some(空)` = 枚举成功但无任何已登录会话（主机停在登录界面）。
#[cfg(windows)]
fn enumerate_logged_on_sessions() -> Option<Vec<LoggedOnSession>> {
    use windows::Win32::System::RemoteDesktop::{
        WTS_CURRENT_SERVER_HANDLE, WTSDisconnected, WTSEnumerateSessionsW, WTSFreeMemory,
        WTS_SESSION_INFOW,
    };
    let mut ptr: *mut WTS_SESSION_INFOW = std::ptr::null_mut();
    let mut count: u32 = 0;
    // version 必须为 1（wtsapi32 约定）。
    let ok = unsafe { WTSEnumerateSessionsW(WTS_CURRENT_SERVER_HANDLE, 0, 1, &mut ptr, &mut count) };
    if ok.is_err() || ptr.is_null() || count == 0 {
        return None;
    }
    let mut out = Vec::new();
    for i in 0..count as usize {
        // SAFETY：WTSEnumerateSessionsW 成功且 count>0 时，ptr 指向 count 个
        // WTS_SESSION_INFOW 的连续数组（Win32 契约），i<count 解引用在界内；
        // info 为 Copy POD，出作用域无悬垂。
        let info = unsafe { *ptr.add(i) };
        let user = query_session_user(info.SessionId);
        if user.is_empty() {
            continue; // 未登录会话（登录界面/监听态）：无账号可对拍，不可接回
        }
        out.push(LoggedOnSession {
            id: info.SessionId,
            disconnected: info.State == WTSDisconnected,
            remote: query_session_remote(info.SessionId),
            user,
        });
    }
    unsafe { WTSFreeMemory(ptr as *mut _) };
    Some(out)
}

/// WTSUserName 查询（失败/空账号/无权限 = 空串；缓冲由 WTSFreeMemory 释放）。
#[cfg(windows)]
fn query_session_user(session_id: u32) -> String {
    use windows::Win32::System::RemoteDesktop::{
        WTS_CURRENT_SERVER_HANDLE, WTSFreeMemory, WTSQuerySessionInformationW, WTSUserName,
    };
    let mut buffer: windows::core::PWSTR = windows::core::PWSTR::null();
    let mut len: u32 = 0;
    let ok = unsafe {
        WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            session_id,
            WTSUserName,
            &mut buffer,
            &mut len,
        )
    };
    if ok.is_err() || buffer.is_null() {
        return String::new();
    }
    // len = 字节数；剥掉尾部 NUL 后按 UTF-16 还原。
    let mut chars = (len as usize) / 2;
    while chars > 0 && unsafe { *buffer.0.add(chars - 1) } == 0 {
        chars -= 1;
    }
    // SAFETY：调用成功且 buffer 非空时，Win32 契约保证 buffer.0 指向
    // len 字节的可读缓冲；chars = len/2 ≤ 实际元素数，切片在界内；
    // 缓冲所有权归 WTS（下方 WTSFreeMemory 释放），此处只读不释放。
    let name = if chars > 0 {
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(buffer.0, chars) })
    } else {
        String::new()
    };
    unsafe { WTSFreeMemory(buffer.0 as *mut _) };
    name
}

/// WTSIsRemoteSession 查询：true = 该会话由 RDP/mstsc 建立（「踢出登录
/// 状态」的判定依据）；查询失败保守按 false（本地会话，不动它）。
#[cfg(windows)]
fn query_session_remote(session_id: u32) -> bool {
    use windows::Win32::System::RemoteDesktop::{
        WTS_CURRENT_SERVER_HANDLE, WTSIsRemoteSession, WTSQuerySessionInformationW,
    };
    let mut buffer: windows::core::PWSTR = windows::core::PWSTR::null();
    let mut len: u32 = 0;
    let ok = unsafe {
        WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            session_id,
            WTSIsRemoteSession,
            &mut buffer,
            &mut len,
        )
    };
    if ok.is_err() || buffer.is_null() {
        return false;
    }
    // BOOL 信息类：缓冲首字节非 0 即真；len 至少 4 字节。
    // SAFETY：BOOL 信息类的 Win32 契约 = 缓冲承载至少 4 字节；len≥4
    // 已先行校验，读取前 4 字节在界内（不越过 WTS 分配的缓冲）。
    let remote = len >= std::mem::size_of::<i32>() as u32
        && unsafe { *(buffer.0 as *const i32) } != 0;
    unsafe { windows::Win32::System::RemoteDesktop::WTSFreeMemory(buffer.0 as *mut _) };
    remote
}

/// 注销指定会话（`WTSLogoffSession`）——把远程会话**踢出登录状态**：
/// 不只是断开（断开态仍登录着、可随时重连），而是连会话带进程一起结束，
/// mstsc/RDP 那一端必须重新登录才能再来。Ok = 已发起注销；Err = 失败原因。
#[cfg(windows)]
fn logoff_session(session: u32) -> Result<String, String> {
    use windows::Win32::Foundation::BOOL;
    use windows::Win32::System::RemoteDesktop::{WTS_CURRENT_SERVER_HANDLE, WTSLogoffSession};
    // bWait=false：立即返回、注销在系统侧完成（强制结束该会话进程，无保存提示）。
    let ok = unsafe { WTSLogoffSession(WTS_CURRENT_SERVER_HANDLE, session, BOOL(0)) };
    if ok.is_ok() {
        Ok(format!("已注销占用控制台的远程会话 {session}（踢出登录状态）"))
    } else {
        Err(format!("注销占用控制台的远程会话 {session} 失败"))
    }
}

/// 应用自身能否随接管继续出画面（纯函数，单测覆盖——诚实回执的锁）：
/// 接管目标就是**本进程会话**（接回自己）或本进程原本就在控制台 → true；
/// 否则（应用在服务会话 / 在被接管的远程会话里、即将被挤到断开态）→ false。
/// false 时回执**不得**承诺「画面随后自动继续」——v0.9.x 报障「登录
/// 不成功」的观感来源之一就是说谎的恢复承诺。
#[cfg_attr(not(windows), allow(dead_code))]
fn own_session_survives_takeover(
    own: Option<&LoggedOnSession>,
    current: u32,
    console_active: u32,
    reattach: Option<u32>,
) -> bool {
    match reattach {
        Some(target) => target == current,
        None => current == console_active && !own.is_some_and(|s| s.remote),
    }
}

/// 接管执行结论：人话描述 + 应用自身会话是否随接管恢复桌面。
#[cfg(windows)]
pub struct TakeoverOutcome {
    /// 已执行动作的人话描述（逐条可读；含诚实的注意事项）。
    pub detail: String,
    /// true = 桌面恢复后应用可继续出画面（回执可承诺自动续推）。
    pub own_on_console: bool,
}

/// 按凭证账号接管控制台：接回目标会话 + 注销占用控制台的远程会话。
/// Ok = 已执行的动作与自身处境（诚实描述）；Err = 接回失败原因。
/// 账号只用于「同账号断开会话优先 / 占用方注销」裁决；tscon/logoff 不接触凭证。
#[cfg(windows)]
pub fn try_console_reattach_for(user: &str) -> Result<TakeoverOutcome, String> {
    let current = session_id();
    let active = active_console_session_id();
    let sessions = enumerate_logged_on_sessions();
    let own = sessions
        .as_deref()
        .and_then(|list| list.iter().find(|s| s.id == current));
    let plan = plan_console_takeover(current, active, user, sessions.as_deref());
    let mut done: Vec<String> = Vec::new();
    // 先接回（保证控制台上始终有会话），再把被挤走的远程占用方注销。
    match plan.reattach {
        None => {
            // 应用自己就是占着控制台的远程会话、且没有同账号本地会话可接回：
            // 不能踢自己（注销它=注销应用自身）——如实告知，不假意成功。
            if own.is_some_and(|s| s.remote) && current == active {
                return Ok(TakeoverOutcome {
                    detail: "主机应用正运行在占用控制台的远程会话内——无法代为踢出（会同时结束应用自身）；请让主机方在本机操作，或将应用改为在控制台会话运行".into(),
                    own_on_console: false,
                });
            }
            done.push("本进程已在控制台会话".to_string());
        }
        Some(target) => match tscon_to_console(target) {
            Ok(how) => done.push(how),
            Err(why) => {
                // v0.11.0 报障修复（「登录还是失败」截图根因）：非管理员进程
                // 执行 tscon 恒 ERROR_ACCESS_DENIED——直连失败即按需提权重试
                // （UAC 一次、用完即弃）。非权限类失败（会话不存在等）不重试，
                // 如实回报让用户改手动路径。
                if tscon_needs_elevation(&why) {
                    // 原始错误（常含 Windows 英文原文）只留主机日志，不进客户端回执。
                    tracing::warn!("交还控制台直连失败（需管理员权限；原始错误仅日志可见）: {why}");
                    match elevated_takeover(target) {
                        Ok(how) => done.push(format!("{how}，经管理员授权")),
                        Err(ewhy) => return Err(takeover_failure_receipt(&ewhy)),
                    }
                } else {
                    // 接回失败：桌面没恢复，实话实说（注销占用方也无意义）。
                    return Err(why);
                }
            }
        },
    }
    if let Some(kick) = plan.kick {
        match logoff_session(kick) {
            Ok(how) => done.push(how),
            Err(why) => done.push(format!(
                "{why}（仍为断开态可随时重连；如需彻底踢出请以管理员身份运行主机）"
            )),
        }
    }
    let own_on_console = own_session_survives_takeover(own, current, active, plan.reattach);
    if !own_on_console {
        if own.is_some_and(|s| s.remote) {
            // 应用在被接管的远程会话里：接管后本会话被挤到断开态，推流中断。
            done.push(
                "注意：主机应用原会话将被挤到断开态、推流随之中断——请在主机本地重新启动应用（或改用开机自启无人值守形态）"
                    .to_string(),
            );
        } else if current == 0 {
            done.push(
                "注意：主机应用运行在服务会话（无人值守计划任务形态）——桌面已交还控制台，但画面恢复需要应用在控制台会话内运行"
                    .to_string(),
            );
        } else {
            done.push(
                "注意：主机应用不在接回的会话内——画面恢复需要应用在控制台会话内运行".to_string(),
            );
        }
    }
    Ok(TakeoverOutcome {
        detail: done.join("；"),
        own_on_console,
    })
}

/// 外部命令超时（秒）：tscon 等系统工具在异常环境（会话正在切换/挂起）
/// 可能不返回——挂着不放会让主机校验线程永不回执，客户端只能等 30s 超时，
/// 用户观感即「没有回执」（v0.9.2 报障现象之一）。
#[cfg(windows)]
const TSCON_TIMEOUT_SECS: u64 = 10;

/// 带超时的子进程执行：超时即 kill，按失败处理并如实回报（不挂死链路）。
#[cfg(windows)]
fn run_command_with_timeout(
    program: &str,
    args: &[&str],
    timeout: std::time::Duration,
) -> Result<std::process::Output, String> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("无法执行 {program}（{e}）"))?;
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                return child
                    .wait_with_output()
                    .map_err(|e| format!("读取 {program} 输出失败（{e}）"));
            }
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "{program} 执行超时（{} 秒）已终止",
                        timeout.as_secs()
                    ));
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(e) => return Err(format!("等待 {program} 退出失败（{e}）")),
        }
    }
}

/// `tscon <session> /dest:console`：把指定会话交还物理控制台。
/// 只会话归属者/管理员可用；权限受限时如实回报，不改写注册表（需管理员）。
#[cfg(windows)]
fn tscon_to_console(session: u32) -> Result<String, String> {
    let output = match run_command_with_timeout(
        "tscon.exe",
        &[&session.to_string(), "/dest:console"],
        std::time::Duration::from_secs(TSCON_TIMEOUT_SECS),
    ) {
        Ok(o) => o,
        Err(why) => return Err(format!("自动交还控制台失败：{why}")),
    };
    if output.status.success() {
        Ok(format!(
            "已执行 tscon {session} /dest:console（会话交还控制台）"
        ))
    } else {
        let mut detail = ansi_lossy(&output.stderr).trim().to_string();
        if detail.is_empty() {
            detail = ansi_lossy(&output.stdout).trim().to_string();
        }
        Err(format!(
            "自动交还控制台失败（tscon {session} /dest:console：{detail}）"
        ))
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
        CloseDesktop, OpenInputDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS,
    };
    // 锁屏/安全桌面（UAC、登录界面）下，输入桌面是 Winlogon / Secure Desktop，
    // 普通进程 OpenInputDesktop 必得 ERROR_ACCESS_DENIED——与现场「拒绝访问」同源。
    // 成功路径必须 CloseDesktop：本函数是每次握手探针 + 每次凭证登录的
    // 高频调用，句柄每调用泄漏一只（USER 句柄进程配额约 1 万），长期运行
    // 的主机会把手柄耗尽（走查第四轮修复：闭包即还，行为不变）。
    //  scrutinee 先落变量再 match：`match unsafe { … } {` 在 Rust 语法里
    // 不可解析（块 scrutinee 与臂花括号歧义），必须断开写（走查第四轮踩记）。
    let opened = unsafe { OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS) };
    match opened {
        Ok(h) => {
            unsafe { let _ = CloseDesktop(h); };
            false
        }
        Err(_) => true,
    }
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

// —— R3 交还控制台的提权执行（v0.11.0 报障修复）——
//
// 根因（2026-12-05 本机实测）：**非管理员进程执行 tscon 恒失败**——既便目标
// 是本用户自己的会话、既便目标就是当前控制台会话，一律 ERROR_ACCESS_DENIED
// （错误代码 5）。tscon 的设计就是要求提权（等价 SE_TCB 语义）。因此主机应用
// （默认普通用户身份运行）的「口令校验通过 → 交还控制台」链在非提权下永远走
// 不通——用户现场即截图里的「自动交还控制台失败 … 错误代码 5 拒绝访问」
// （报障「登录还是失败」）。
//
// 修复：直连 tscon 失败且错误是「拒绝访问」时，按需提权重试——用与开机自启
// 同一套 ShellExecuteW(runas) 范式拉起**本 exe 的一个专用子命令**
// （`--takeover-console <会话> "<结果文件>"`），提权子进程执行 tscon 并把
// 结论写进结果文件，父进程轮询回收。UAC 弹窗一次、用完即弃；不常驻提权。

/// tscon 失败文案是否「拒绝访问」（纯函数，单测覆盖——是否提权重试的判据）：
/// 命中中英文措辞与错误码 5 任一即真。非权限类失败（会话不存在等）不重试。
pub fn tscon_needs_elevation(err: &str) -> bool {
    let e = err.to_ascii_lowercase();
    e.contains("错误代码 5")
        || e.contains("error code 5")
        || e.contains("error [5]")
        || e.contains("拒绝访问")
        || e.contains("access is denied")
}

/// 提权子命令参数行（纯函数，单测锁定父子协议一致）：
/// `--takeover-console <会话号> "<结果文件路径>"`。
pub fn build_takeover_param(session: u32, result_path: &str) -> String {
    format!("--takeover-console {session} \"{result_path}\"")
}

/// 解析 `--takeover-console` 之后的两个参数（会话号 + 结果文件路径）。
/// 纯函数、全平台可测——main() 分流与父/子文件协议的回归锁。
pub fn parse_takeover_args(args: &[String]) -> Option<(u32, String)> {
    if args.first().map(String::as_str) != Some("--takeover-console") {
        return None;
    }
    let session: u32 = args.get(1)?.parse().ok()?;
    let result_path = args.get(2)?.clone();
    if result_path.is_empty() {
        return None;
    }
    Some((session, result_path))
}

/// 接管提权重试的**客户端可见回执**（纯函数，单测覆盖——用户可见文本一律
/// 人话 + 可执行下一步；原始 Windows 错误只进 tracing 日志，不进 UI）：
/// 超时 → 引导到主机屏幕前点允许（远场 UAC 情形点不到，如实说明）；
/// 授权被取消 → 重试指引；其他 → 中性兜底（详情指向主机日志）。
pub fn takeover_failure_receipt(elevated_err: &str) -> String {
    if elevated_err.contains("超时") {
        return "交还控制台需要管理员权限：授权等待超时——请到主机屏幕前（或主机本机上）点「允许」后重试；若主机账户不是管理员，此恢复方式不可用，请改在主机本机登录".to_string();
    }
    if elevated_err.contains("UAC 被取消") || elevated_err.contains("系统拒绝") {
        return "交还控制台需要管理员权限：授权被取消——请到主机屏幕前点「允许」后重试".to_string();
    }
    format!("交还控制台需要管理员权限，但提权重试未完成（{elevated_err}）；可重试或按引导卡手动处理（详情见主机日志）")
}

/// 提权子命令执行体（main() 分流调用；绝不建窗）：跑 tscon（10s 超时护栏）
/// 并把结论写入父进程指定的结果文件（"OK" / "ERR:<原因>"），返回退出码。
/// 父/子用同一路径文件协议（v0.9.6 开机自启的教训：路径必须父定子写）；
/// **先写 .part 再 rename 原子替换**——父进程轮询 read_to_string 不能读到
/// 半截内容（半截 OK:/ERR: 前缀会被误判成空结论或乱码）。
#[cfg(windows)]
pub fn run_takeover_command(session: u32, result_path: &str) -> i32 {
    let outcome = match tscon_to_console(session) {
        Ok(how) => format!("OK:{how}"),
        Err(why) => format!("ERR:{why}"),
    };
    let part = format!("{result_path}.part");
    if std::fs::write(&part, &outcome).is_err() {
        let _ = std::fs::remove_file(&part);
        return 4;
    }
    if std::fs::rename(&part, result_path).is_err() {
        let _ = std::fs::remove_file(&part);
        return 4;
    }
    0
}

/// 提权重试交还控制台（父进程 = 主机校验线程调用；阻塞等待 UAC 与子进程，
/// 上限 [`TAKEOVER_ELEVATE_TIMEOUT`]）。Ok = 提权执行成功的人话；
/// Err = UAC 取消/超时/子进程失败的可读原因。
#[cfg(windows)]
fn elevated_takeover(session: u32) -> Result<String, String> {
    // 路径治理：结果文件只能落应用自身 tmp 目录（std::env::temp_dir 是
    // v0.3.2 明令禁止的 %TEMP%；父/子用同一 paths::tmp_dir 裁决）。
    let result_path = match hermitix_core::paths::tmp_dir() {
        Some(dir) => dir
            .join(format!("hermitix-takeover-{}.txt", std::process::id()))
            .to_string_lossy()
            .to_string(),
        None => return Err("无法定位应用临时目录，提权重试未执行".into()),
    };
    let _ = std::fs::remove_file(&result_path);
    let param = build_takeover_param(session, &result_path);
    // 复用开机自启同一提权入口（ShellExecuteW runas 拉起本 exe）；
    // UAC 被取消时它返回 Err——如实转化为本函数的错误。
    crate::autostart::elevate_apply(&param).map_err(|e| e.user_message.clone())?;
    let deadline = std::time::Instant::now() + TAKEOVER_ELEVATE_TIMEOUT;
    loop {
        if let Ok(text) = std::fs::read_to_string(&result_path) {
            let _ = std::fs::remove_file(&result_path);
            if let Some(msg) = text.strip_prefix("OK:") {
                return Ok(msg.to_string());
            }
            if let Some(msg) = text.strip_prefix("ERR:") {
                return Err(msg.to_string());
            }
            return Err(format!("提权子进程返回了无法识别的结论: {text}"));
        }
        if std::time::Instant::now() >= deadline {
            let _ = std::fs::remove_file(&result_path);
            let _ = std::fs::remove_file(format!("{result_path}.part"));
            return Err(format!(
                "等待管理员授权超时（{} 秒）——控制台未交还",
                TAKEOVER_ELEVATE_TIMEOUT.as_secs()
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

/// 提权等待上限：覆盖「用户看到 UAC → 点击允许 → 子进程跑完 tscon」的
/// 全程；与客户端看门狗预算（auth 宽限 45s + 首帧宽限 120s）相容。
#[cfg(windows)]
const TAKEOVER_ELEVATE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(90);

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

    /// WTS 枚举真实 FFI 验证（仅 Windows 实机）：指针遍历 / UTF-16 还原 /
    /// WTSFreeMemory 一旦写错，逻辑单测抓不到——这里拿真 API 对拍。当前
    /// 进程若是已登录交互会话，必须出现在枚举结果里且账号名与 WTSUserName
    /// 直查一致（会话 0 等服务场景无账号，跳过该断言、不断言具体形态）。
    #[test]
    #[cfg(windows)]
    fn enumerate_logged_on_sessions_roundtrips_real_wts_api() {
        let list = super::enumerate_logged_on_sessions().expect("WTS 枚举应成功");
        let own = super::session_id();
        let own_user = super::query_session_user(own);
        if !own_user.trim().is_empty() {
            let entry = list
                .iter()
                .find(|s| s.id == own)
                .expect("当前已登录会话应在枚举结果中");
            assert_eq!(entry.user, own_user, "账号名应与 WTSUserName 直查一致");
        }
        // 枚举出的每个条目都必须是已登录会话（账号名非空——未登录会话被剔除）。
        for s in &list {
            assert!(!s.user.trim().is_empty(), "枚举结果混入未登录会话: {s:?}");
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

    /// 用户实机报障复现路径（「对方设备在 RDP 登录中，凭证登录无效」）：
    /// 远程会话占用主机 → 本机用户会话被挤到**断开态**、物理屏停在登录界面
    /// （on_secure_desktop 为真）。凭证校验通过后必须仍能把断开会话接回
    /// 控制台——目标就是本进程会话自己（app 就跑在那个断开的会话里）。
    /// 账号的三种输入形式（.\\用户 / 主机\\用户 / 用户@域）都必须命中。
    #[test]
    fn pick_reattach_target_reads_back_own_disconnected_session() {
        let sessions = vec![
            super::LoggedOnSession {
                id: 2,
                user: "intruder".into(),
                disconnected: false,
                    remote: false,
            },
            super::LoggedOnSession {
                id: 1,
                user: "hs".into(),
                disconnected: true,
                    remote: false,
            },
        ];
        for form in ["hs", ".\\hs", "HOST\\hs", "hs@corp.com", " hs "] {
            assert_eq!(
                super::pick_reattach_target(1, 2, form, Some(&sessions)),
                Some(1),
                "账号形式 {form:?} 应接回本进程的断开会话"
            );
        }
    }

    /// app 跑在占用控制台的远程会话里、同账号本机会话已断开：应接回那个
    /// 断开会话（物理屏才拿得到桌面），而不是无视它停在登录界面。
    #[test]
    fn pick_reattach_target_prefers_same_user_disconnected_over_own_console() {
        let sessions = vec![
            super::LoggedOnSession {
                id: 2,
                user: "hs".into(),
                disconnected: false, // 本进程（RDP 会话，占用控制台）
            remote: true, // 本进程跑在被占用的远程会话里
            },
            super::LoggedOnSession {
                id: 1,
                user: "hs".into(),
                disconnected: true, // 本机用户被挤到断开态
            remote: false, // 本机会话（非远程）
            },
        ];
        assert_eq!(super::pick_reattach_target(2, 2, "hs", Some(&sessions)), Some(1));
    }

    /// 本进程会话自己就是同账号断开会话时优先它自己——app 在其中，桌面/
    /// 推流/输入全部就地恢复；否则接回别的同账号会话会把本进程会话踢到
    /// 断开态，下次再触发又反过来踢，形成会话乒乓。
    #[test]
    fn pick_reattach_target_prefers_own_disconnected_first() {
        let sessions = vec![
            super::LoggedOnSession {
                id: 5,
                user: "hs".into(),
                disconnected: true,
                    remote: false,
            },
            super::LoggedOnSession {
                id: 1,
                user: "hs".into(),
                disconnected: true,
                    remote: false,
            },
        ];
        assert_eq!(super::pick_reattach_target(1, 2, "hs", Some(&sessions)), Some(1));
    }

    /// 真锁屏（本进程会话就是控制台、无断开会话可接回）：None——调用方
    /// 如实引导「本机解锁」，不谎称已恢复。
    #[test]
    fn pick_reattach_target_none_when_own_session_is_locked_console() {
        let sessions = vec![super::LoggedOnSession {
            id: 1,
            user: "hs".into(),
            disconnected: false,
                remote: false,
        }];
        assert_eq!(super::pick_reattach_target(1, 1, "hs", Some(&sessions)), None);
        // 枚举成功但无任何已登录会话（主机停在登录界面、app 可能在会话 0）：
        // 没有可接回的目标，回落本进程会话——tscon 它必然失败，由调用方如实
        // 回报，不会谎称「已在控制台」。
        assert_eq!(super::pick_reattach_target(0, 1, "hs", Some(&[])), Some(0));
    }

    /// 枚举不可用（旧主机/权限受限）：保持 v0.3.6 起的行为——本进程会话
    /// 不在控制台就交还它自己；已在控制台则不动作。
    #[test]
    fn pick_reattach_target_falls_back_to_own_session_without_enumeration() {
        assert_eq!(super::pick_reattach_target(3, 1, "hs", None), Some(3));
        assert_eq!(super::pick_reattach_target(1, 1, "hs", None), None);
    }

    /// 别人的断开会话绝不接回：凭证只授权了输入的那个账号；无同账号候选
    /// 时回落本进程会话，绝不劫持他人会话。
    #[test]
    fn pick_reattach_target_never_picks_other_users_session() {
        let sessions = vec![super::LoggedOnSession {
            id: 3,
            user: "intruder".into(),
            disconnected: true,
                remote: false,
        }];
        // 只有 intruder 的断开会话：不得选它，回落本进程会话（1≠控制台 2）。
        assert_eq!(super::pick_reattach_target(1, 2, "hs", Some(&sessions)), Some(1));
        // 大小写不敏感：`HS` 的断开会话就是凭证账号 `hs` 自己的会话，可以接回。
        let mine = vec![super::LoggedOnSession {
            id: 4,
            user: "HS".into(),
            disconnected: true,
                remote: false,
        }];
        assert_eq!(super::pick_reattach_target(1, 2, "hs", Some(&mine)), Some(4));
    }

    /// 同账号的「活动中」会话不接回（它正在被用，接回等于把对端踢下线），
    /// 只有断开态才是恢复桌面安全的候选。
    #[test]
    fn pick_reattach_target_ignores_active_sessions() {
        let sessions = vec![
            super::LoggedOnSession {
                id: 1,
                user: "hs".into(),
                disconnected: false, // 控制台上的活动会话
            remote: true, // 占用控制台的远程会话
            },
            super::LoggedOnSession {
                id: 2,
                user: "hs".into(),
                disconnected: false, // 同为活动（不可能两个都连，防御性）
            remote: false,
            },
        ];
        // 无断开候选：本进程会话（2）不在控制台 → 交还它自己（旧路径）。
        assert_eq!(super::pick_reattach_target(2, 1, "hs", Some(&sessions)), Some(2));
    }

    /// 用户要的完整行为（「把 RDP 登录踢出登录状态 + 当前登录成功」）：
    /// app 跑在被 RDP 挤到断开态的本机会话里 → 接回本进程会话 + 注销占用
    /// 控制台的远程会话。tscon 只把占用方挤到断开态（仍登录着、可重连），
    /// 注销（WTSLogoffSession）才叫「踢出登录状态」。
    #[test]
    fn takeover_reattaches_own_and_logs_off_remote_occupier() {
        let sessions = vec![
            super::LoggedOnSession {
                id: 2,
                user: "hs".into(),
                disconnected: false,
                remote: true, // mstsc：占着控制台
            },
            super::LoggedOnSession {
                id: 1,
                user: "hs".into(),
                disconnected: true, // 本机用户被挤到断开态（app 在这里）
                remote: false,
            },
        ];
        let plan = super::plan_console_takeover(1, 2, "hs", Some(&sessions));
        assert_eq!(plan.reattach, Some(1));
        assert_eq!(plan.kick, Some(2));
    }

    /// app 自己就跑在被接管的远程会话里（own == 控制台持有者）：照样接回
    /// 同账号的断开会话，但**绝不注销自己**（kick=None）——那种形态由回执
    /// 如实告知「应用在被接管的远程会话内」，不硬踢。
    #[test]
    fn takeover_never_logs_off_own_session() {
        let sessions = vec![
            super::LoggedOnSession {
                id: 2,
                user: "hs".into(),
                disconnected: false,
                remote: true, // 本进程（mstsc 会话，占用控制台）
            },
            super::LoggedOnSession {
                id: 1,
                user: "hs".into(),
                disconnected: true,
                remote: false,
            },
        ];
        let plan = super::plan_console_takeover(2, 2, "hs", Some(&sessions));
        assert_eq!(plan.reattach, Some(1));
        assert_eq!(plan.kick, None);
    }

    /// v0.11.1 打磨：客户端可见回执人话化——三种提权失败各有可执行的
    /// 下一步，且原始 Windows 英文错误不进 UI（该锁只校验生成侧；
    /// 「不进 UI」由调用点只传 elevated_err 保证）。
    #[test]
    fn takeover_failure_receipt_is_actionable_and_clean() {
        // 超时（远场 UAC 情形：主机无人值守或看不到授权窗）。
        let timeout = super::takeover_failure_receipt(
            "等待管理员授权超时（90 秒）——控制台未交还",
        );
        assert!(timeout.contains("需要管理员权限") && timeout.contains("不是管理员"));
        assert!(!timeout.contains("sessionname"), "不得出现 Windows 原始错误: {timeout}");
        // UAC 被取消。
        let cancelled = super::takeover_failure_receipt(
            "管理员授权未完成（UAC 被取消或系统拒绝）",
        );
        assert!(cancelled.contains("授权被取消"));
        // 兜底（提权子进程 ERR 等）：中性 + 指向日志。
        let other = super::takeover_failure_receipt("提权子进程返回了无法识别的结论: x");
        assert!(other.contains("未完成") && other.contains("主机日志"));
    }

    /// 提权子命令参数行构建/解析往返（父/子文件协议的回归锁）：
    /// 路径带空格也必须整段往返不变；非本协议启动返回 None。
    #[test]
    fn takeover_param_roundtrip_locks_parent_child_contract() {
        let param = super::build_takeover_param(2, "D:\\app\\tmp\\hermitix-takeover-12.txt");
        let argv: Vec<String> = param
            .split('"')
            .flat_map(|s| s.split_whitespace())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        let (session, path) = super::parse_takeover_args(&argv).expect("协议行必须解析");
        assert_eq!(session, 2);
        assert_eq!(path, "D:\\app\\tmp\\hermitix-takeover-12.txt");
        // 原生 GUI 启动（无本协议首参）→ None，不影响正常启动路径。
        let gui: Vec<String> = vec!["hermitix-twin.exe".to_string()];
        assert!(super::parse_takeover_args(&gui).is_none());
        // 结果路径缺失/会话号非数字 → None（宁可回落 GUI 也不静默干活）。
        let bad: Vec<String> = vec!["--takeover-console".to_string(), "abc".to_string(), "p".to_string()];
        assert!(super::parse_takeover_args(&bad).is_none());
        let empty: Vec<String> = vec!["--takeover-console".to_string(), "2".to_string(), String::new()];
        assert!(super::parse_takeover_args(&empty).is_none());
    }

    /// v0.11.0 报障修复的回归锁：tscon 失败文案命中「错误代码 5 / 拒绝
    /// 访问 / Access is denied」任一即判需提权重试；会话不存在等非权限
    /// 失败不重试（免去无谓 UAC）。
    #[test]
    fn tscon_needs_elevation_matches_access_denied_only() {
        // 本机实测文案（用户截图同款）：中文措辞 + 错误码 5。
        assert!(super::tscon_needs_elevation(
            "自动交还控制台失败（tscon 2 /dest:console：无法将 session ID 2 连接到 sessionname console, 错误代码 5）"
        ));
        assert!(super::tscon_needs_elevation(
            "Could not connect sessionID 4 to sessionname console, Error code 5"
        ));
        assert!(super::tscon_needs_elevation("Error [5]:Access is denied."));
        // 非权限失败：不触发提权（避免拿 UAC 骚扰用户）。
        assert!(!super::tscon_needs_elevation("SessionID 99 not found"));
        assert!(!super::tscon_needs_elevation("执行超时（10 秒）已终止"));
    }

    /// 本地控制台真锁屏（无远程占用方）：只引导本机解锁，不注销任何会话。
    #[test]
    fn takeover_does_nothing_on_local_locked_console() {
        let sessions = vec![super::LoggedOnSession {
            id: 1,
            user: "hs".into(),
            disconnected: false,
            remote: false,
        }];
        let plan = super::plan_console_takeover(1, 1, "hs", Some(&sessions));
        assert_eq!(plan.reattach, None);
        assert_eq!(plan.kick, None);
    }

    /// kick 只打「占控制台的远程会话」：别人的断开远程会话不在控制台上，
    /// 不注销（避免误伤）；同账号断开会话也不是占用方。
    #[test]
    fn takeover_kicks_only_the_console_holding_remote_session() {
        let sessions = vec![
            super::LoggedOnSession {
                id: 5,
                user: "hs".into(),
                disconnected: true,
                remote: true, // 别的远程会话，已断开、不占控制台
            },
            super::LoggedOnSession {
                id: 2,
                user: "hs".into(),
                disconnected: false,
                remote: true, // 占控制台的 mstsc
            },
        ];
        let plan = super::plan_console_takeover(1, 2, "hs", Some(&sessions));
        assert_eq!(plan.reattach, Some(1));
        assert_eq!(plan.kick, Some(2));
    }

    /// 诚实回执的锁（v0.9.x 报障「登录不成功」观感来源之一 = 空头恢复承诺）：
    /// 接管目标就是本进程会话（接回自己）→ 可承诺画面续推。
    #[test]
    fn own_session_survives_when_reattaching_itself() {
        use super::own_session_survives_takeover;
        let own = super::LoggedOnSession {
            id: 1,
            user: "hs".into(),
            disconnected: true,
            remote: false,
        };
        assert!(own_session_survives_takeover(Some(&own), 1, 2, Some(1)));
    }

    /// 接管目标是别的会话（应用在服务会话/被接管的远程会话里）→ 不得承诺。
    #[test]
    fn own_session_does_not_survive_when_reattaching_another() {
        use super::own_session_survives_takeover;
        let own = super::LoggedOnSession {
            id: 0,
            user: String::new(),
            disconnected: false,
            remote: false,
        };
        assert!(!own_session_survives_takeover(Some(&own), 0, 2, Some(3)));
        // 应用在被接管的远程会话里（会话 2，占控制台），接回本地会话 1。
        let rdp = super::LoggedOnSession {
            id: 2,
            user: "hs".into(),
            disconnected: false,
            remote: true,
        };
        assert!(!own_session_survives_takeover(Some(&rdp), 2, 2, Some(1)));
    }

    /// 无可接回目标且本进程就在控制台：应用在本地控制台 → 可承诺；
    /// 应用自己就是占控制台的远程会话 → 不可承诺（将被自身拖死）。
    #[test]
    fn own_session_survival_without_reattach_target() {
        use super::own_session_survives_takeover;
        let local = super::LoggedOnSession {
            id: 1,
            user: "hs".into(),
            disconnected: false,
            remote: false,
        };
        assert!(own_session_survives_takeover(Some(&local), 1, 1, None));
        let rdp = super::LoggedOnSession {
            id: 2,
            user: "hs".into(),
            disconnected: false,
            remote: true,
        };
        assert!(!own_session_survives_takeover(Some(&rdp), 2, 2, None));
    }

    /// 账号名归一：`域\用户` / `用户@域` / `.\用户` 取账号部分并小写，
    /// WTS 回报的裸账号才能与用户任意输入形式对拍。
    #[test]
    fn bare_user_name_normalizes_account_forms() {
        assert_eq!(super::bare_user_name(" hs "), "hs");
        assert_eq!(super::bare_user_name(".\\hs"), "hs");
        assert_eq!(super::bare_user_name("HOST\\HS"), "hs");
        assert_eq!(super::bare_user_name("hs@corp.com"), "hs");
        assert_eq!(super::bare_user_name("corp.com\\hs@corp.com"), "hs");
        assert_eq!(super::bare_user_name(""), "");
    }
}
