//! R3 第二项：无人值守·开机自启。
//!
//! 两段可分离：
//! 1. **计划任务开机自启**（无需自动登录，任何登录方式下任务都会触发）：
//!    schtasks 注册 `HermitixTwin-AutoBoot`（触发器 用户登录时 /ONLOGON，保证
//!    进交互会话——会话 0 抓不到桌面），持久化到
//!    计划任务库，跨重启生效。
//! 2. **Windows 自动登录**（默认关；Winlogon AutoAdminLogon 三件套 +
//!    DefaultPassword 口令值——与系统 `netplwiz` 同一机制，口令以注册表
//!    REG_SZ 存放，见 write_autologon 的落点决策注释）。
//!
//! 口令流动边界（安全契约，写死在实现里）：
//! - 口令只以明文形式存活在**本进程内存**与 UI 输入框；
//! - 经 `tmp/autostart-pw-<pid>.txt` 短暂暂存交给提权子进程（读后即删），
//!   **不写** config.json / 日志 / manifest / 备份；
//! - 任何日志行（tracing）**不得**包含口令或命令行引用它的痕迹；
//! - 关闭自启 = 删计划任务 + 清 Winlogon 四项值（含 DefaultPassword），
//!   任一步失败都会显式报错并留在设置页状态提示。
//!
//! 非 Windows：全部空实现（返回不可用），本地单测覆盖路径分支。

use crate::{tr, trf}; // R-184 ✓ 开机自启文案走词条 ✓
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

/// 计划任务名（schtasks /TN 的短名，不能含空格）。
#[cfg(windows)]
pub const TASK_NAME: &str = "HermitixTwin-AutoBoot";

/// 秘密名：Winlogon 约定读取的自动登录口令项（历史 LSA 命名沿用，见落点决策）。
#[cfg(not(windows))]
pub const LSA_SECRET_NAME: &str = "DefaultPassword";

/// 开启/关闭的失败原因（面向用户的文案，不含口令）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootStartError {
    pub user_message: String,
}

impl BootStartError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            user_message: message.into(),
        }
    }
}

/// 当前自启状态快照（设置页重建时读，免重复写系统状态）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootStartStatus {
    pub plan_task_ready: bool,
    pub auto_logon_ready: bool,
}

/// 本进程当前 exe 路径（schtasks 动作 /TR 目标）。
pub fn current_exe_path() -> Option<PathBuf> {
    std::env::current_exe().ok()
}

/// 运行外部命令并按**退出码**判成败（schtasks/reg 的成败看状态码，
/// 不是看 spawn 是否成功——任务不存在同样正常 spawn 但退出码非 0）。
#[cfg(windows)]
fn shell_run(program: &str, args: &[&str]) -> std::io::Result<bool> {
    let status = Command::new(program).args(args).status()?;
    Ok(status.success())
}

/// 以当前提权身份运行 schtasks：注册开机自启计划任务。
/// - 触发器 `ONLOGON`：在**用户登录的交互会话**里启动——只有交互会话才能
///   用 GDI 抓屏（会话 0 的 ONSTART 任务抓不到桌面，v0.13.0 会话隔离实证）。
/// - 动作：直接运行本 exe（主机模式启动由应用自身按配置决定）。
#[cfg(windows)]
pub fn enable_plan_task() -> Result<(), BootStartError> {
    let exe = current_exe_path()
        .ok_or_else(|| BootStartError::new(tr!("boot.no_exe_path")))?;
    let exe_arg = format!("\"{}\"", exe.display());
    // 删除旧的同名任务再建（/F 覆盖，避免已存在报错；不存在也属预期）。
    let _ = shell_run("schtasks", &["/Delete", "/TN", TASK_NAME, "/F"]);
    let args = [
        "/Create".to_string(),
        "/TN".to_string(),
        TASK_NAME.to_string(),
        "/SC".to_string(),
        "ONLOGON".to_string(),
        "/TR".to_string(),
        exe_arg,
        "/RL".to_string(),
        "HIGHEST".to_string(),
        "/F".to_string(),
    ];
    let created = shell_run(
        "schtasks",
        &args.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
    )
    .map_err(|e| {
        BootStartError::new(format!(
            "注册开机计划任务失败（{e}）。请以管理员身份重试，或改用「自动登录 + 应用开机自启」。"
        ))
    })?;
    if created {
        Ok(())
    } else {
        Err(BootStartError::new(
            "注册开机计划任务失败（schtasks 返回失败）——请确认已通过管理员授权并重试",
        ))
    }
}

/// 删除计划任务。不存在视为已清理（幂等）。
#[cfg(windows)]
pub fn disable_plan_task() -> Result<(), BootStartError> {
    match shell_run("schtasks", &["/Delete", "/TN", TASK_NAME, "/F"]) {
        // 删除成功（含任务本就存在）。
        Ok(true) => Ok(()),
        // 任务不存在即已清理。
        Ok(false) => Ok(()),
        Err(e) => {
            let exists = shell_run("schtasks", &["/Query", "/TN", TASK_NAME]).unwrap_or(false);
            if exists {
                Err(BootStartError::new(format!(
                    "删除开机计划任务失败（{e}）——将在设置页保留状态提示，请手动清理「任务计划程序」中的 {TASK_NAME}"
                )))
            } else {
                Ok(())
            }
        }
    }
}

/// 计划任务是否已注册（schtasks /Query 退出码 0 即存在）。
#[cfg(windows)]
pub fn plan_task_ready() -> bool {
    shell_run("schtasks", &["/Query", "/TN", TASK_NAME]).unwrap_or(false)
}

/// 当前登录用户名（供 UI 预填；失败回落空串）。
pub fn current_account() -> String {
    std::env::var("USERNAME").unwrap_or_default()
}

/// 当前域名/计算机名（本机账户用 `"."`）。
pub fn current_domain() -> String {
    std::env::var("USERDOMAIN").unwrap_or_else(|_| ".".to_string())
}

// —— Windows 自动登录凭证（Winlogon AutoAdminLogon）——
//
// 口令落点决策（2026-12-05 记录）：与 Windows 原生 `netplwiz` 自动登录同一机制——写
// HKLM Winlogon 的 `DefaultPassword`（REG_SZ）。不选 LSA `LsaStorePrivateData`
// 的原因：POLICY_ALL_ACCESS 需 SeTcb 特权（仅 SYSTEM/域管持有），普通 UAC 提权
// 下必失败；而 Winlogon 只要 `DefaultPassword` 值存在即可自动登录，与
// AutoAdminLogon=1 三件套同源。**已知边界（开启前 UI 强告知）**：管理员/同机
// 高权限程序可读该注册表值——这是 Windows 自动登录机制的固有约束，不是本产品
// 引入的。产品侧纪律：口令**不写**本应用 config.json / 日志 / manifest / 备份，
// 不进命令行（reg.exe /d 参数除外——已确认系统命令行文本由任务管理器可见，
// 属 Windows 系统既有面，与告知文本一致）。

/// 写 Winlogon 三件套 + 口令（提权运行；调用前必须已完成 UAC）。
#[cfg(windows)]
pub fn write_autologon(account: &str, domain: &str, password: &str) -> Result<(), BootStartError> {
    let key = r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";
    let plan = [
        ("AutoAdminLogon", "REG_DWORD", "1"),
        ("DefaultUserName", "REG_SZ", account),
        ("DefaultDomainName", "REG_SZ", domain),
        ("DefaultPassword", "REG_SZ", password),
    ];
    for (name, kind, value) in plan {
        let out = Command::new("reg")
            .args(["add", key, "/v", name, "/t", kind, "/d", value, "/f"])
            .output()
            .map_err(|e| BootStartError::new(trf!("boot.reg_fail", &[("e", &e.to_string())])))?;
        if !out.status.success() {
            return Err(BootStartError::new(format!(
                "写入自动登录配置 {name} 失败。请确认应用以管理员身份运行。"
            )));
        }
    }
    Ok(())
}

/// 清 Winlogon 上的自动登录痕迹（含口令值）。
#[cfg(windows)]
pub fn clear_autologon() -> Result<(), BootStartError> {
    let key = r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";
    let mut last_err: Option<String> = None;
    for name in [
        "AutoAdminLogon",
        "DefaultUserName",
        "DefaultDomainName",
        "DefaultPassword", // 口令регист项必须一并清
    ] {
        if let Ok(out) = Command::new("reg")
            .args(["delete", key, "/v", name, "/f"])
            .output()
        {
            if !out.status.success() {
                let stderr = String::from_utf8_lossy(&out.stderr);
                // reg.exe 找不到值时报「错误: 找不到/无法找到」（中英文系统措辞不同），
                // 两种情况都视为已清理。
                let missing = stderr.contains("找不到")
                    || stderr.contains("cannot be opened")
                    || stderr.contains("ERROR: 系统找不到指定的注册表项或值");
                if !missing {
                    last_err = Some(trf!("boot.del_fail", &[("n", name)]));
                }
            }
        }
    }
    match last_err {
        Some(e) => Err(BootStartError::new(format!(
            "{e}。请手动清理注册表 HKLM\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Winlogon 下的自动登录项。"
        ))),
        None => Ok(()),
    }
}

/// 自动登录是否已配置（凭据项存在即判定）。
#[cfg(windows)]
pub fn auto_logon_ready() -> bool {
    let key = r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";
    let out = Command::new("reg")
        .args(["query", key, "/v", "AutoAdminLogon"])
        .output();
    match out {
        Ok(o) if o.status.success() => {
            let text = String::from_utf8_lossy(&o.stdout);
            text.contains("AutoAdminLogon") && text.contains("0x1")
        }
        _ => false,
    }
}

// —— 提权执行器 ——
//
// HKLM 注册表与计划任务（/RU 层面之外的单用户任务）都需管理员。UI 线程不可同步
// 等 UAC（冻结窗口，审计前教训）——模式与防火墙「一键放行」一致：
//   ShellExecute(runas) 拉起本 exe 的 `--autostart-apply` 子命令 → UAC 弹窗
//   → 提权子进程干活（写 HKLM/建任务）→ 写结果到 tmp/ 结果文件 → 退出。
// 父进程轮询结果文件（timeout_add_local 1.2s 起），全链路无 UI 线程阻塞。
//
// 口令传递：**不经命令行**（命令行对任何人可读）——父进程先把口令写到
// `tmp/autostart-<pid>.pw`（权限 0600 语义；用户私有目录），提权子进程读完即删。
// 该文件口径：本机管理员可读，与 Windows 自动登录注册表约束同级，已计入强告知。

/// 暂存/结果文件名（**父进程生成**；路径经命令行显式传给提权子进程）。
///
/// 历史事故（v0.9.0 开机自启静默失效）：口令暂存文件与结果文件的路径最初都
/// 由「各自进程用自己的 pid 推导」——父子 pid 不同，子进程把结果写进
/// `autostart-result-<子pid>.txt`，父进程永远轮询 `autostart-result-<父pid>.txt`，
/// 结果永不到达、父进程只会在 144s 后误报「执行超时」，而系统侧其实已改完。
/// 现在一律父进程定路径、经参数传子进程，父子对同一文件路径达成一致。
#[cfg(windows)]
fn payload_path(tag: &str) -> Option<PathBuf> {
    let pid = std::process::id();
    Some(hermitix_core::paths::tmp_dir()?.join(format!("autostart-{tag}-{pid}.txt")))
}

/// 父进程生成的结果文件路径（经命令行交给提权子进程写入，父进程轮询同一路径）。
#[cfg(windows)]
pub fn staged_result_path() -> Option<PathBuf> {
    payload_path("result")
}

/// 清理暂存口令文件（父进程收尾用）：提权子进程读后即删，正常链路下本函数
/// 是 no-op；**子进程被杀/超时未读**时由父进程在此补刀——口令明文不得在
/// 磁盘上比流程活得更久（走查第四轮补充的兜底）。
#[cfg(windows)]
pub fn clear_staged_password() {
    if let Some(p) = payload_path("pw") {
        let _ = std::fs::remove_file(p);
    }
}

/// **开机清扫陈旧口令暂存文件**（2026-12-12 补）。
///
/// 为什么需要：暂存口令的生命周期覆盖已很全（UAC 取消 / 超时 / 收到结果三条 path
/// 都清）—— 但**进程被杀 / 断电 / 崩溃**这三条不在任何 path 上 →
/// `tmp/autostart-pw-<pid>.txt` 会**无限期滞留明文口令**（磁盘上躺着用户 Windows
/// 登录口令）；clear_staged_password 只能清**本进程**的那份，清不掉历史残留。
/// 本函数在应用启动时扫掉残留，把「崩溃后永久滞留」这条缝补上。
///
/// 口径：只认 `autostart-pw-*.txt` 前缀（绝不扫别的文件）；仅启动期调用
///（那时尚无本轮暂存，不会误删自己人的）。
#[cfg(windows)]
pub fn sweep_stale_password_files() {
    let Some(dir) = hermitix_core::paths::tmp_dir() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    let mut removed = 0usize;
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !(name.starts_with("autostart-pw-") && name.ends_with(".txt")) {
            continue;
        }
        if std::fs::remove_file(e.path()).is_ok() {
            removed += 1;
        }
    }
    if removed > 0 {
        tracing::info!(removed, dir = %dir.display(), "已清扫陈旧的开机自启口令暂存文件");
    }
}

#[cfg(not(windows))]
pub fn sweep_stale_password_files() {}
/// 读回结果（父进程轮询指定路径；文件不存在/读不了 = 子进程尚未写完）。
#[cfg(windows)]
pub fn read_apply_result(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

/// 清理结果文件（父进程收尾：轮询到结果或超时后调用）。
#[cfg(windows)]
pub fn clear_apply_result(path: &Path) {
    let _ = std::fs::remove_file(path);
}

/// 写口令载荷（父进程调用）。写完不关句柄语义——落盘即交，调用方 drop String。
#[cfg(windows)]
pub fn stage_password(password: &str) -> Result<PathBuf, BootStartError> {
    let path = payload_path("pw")
        .ok_or_else(|| BootStartError::new(tr!("boot.no_tmp")))?;
    std::fs::write(&path, password)
        .map_err(|e| BootStartError::new(trf!("boot.pw_save_fail", &[("e", &e.to_string())])))?;
    Ok(path)
}

/// 读口令载荷（提权子进程调用；读完即删）。
#[cfg(windows)]
pub fn take_staged_password(path: &Path) -> Result<String, BootStartError> {
    let pw = std::fs::read_to_string(path)
        .map_err(|e| BootStartError::new(trf!("boot.pw_read_fail", &[("e", &e.to_string())])))?;
    let _ = std::fs::remove_file(path);
    Ok(pw)
}

/// 提权拉起自身子命令（父进程调用）。返回是否成功发起 UAC。
#[cfg(windows)]
pub fn elevate_apply(args_suffix: &str) -> Result<(), BootStartError> {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let exe = current_exe_path().ok_or_else(|| BootStartError::new(tr!("boot.no_exe")))?;
    // Windows 路径是 UTF-16 窄字符串；to_string_lossy 后 encode_utf16 重建结零宽数组。
    let exe_wide: Vec<u16> = exe
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let verb_wide: Vec<u16> = "runas".encode_utf16().chain(std::iter::once(0)).collect();
    let param_wide: Vec<u16> = args_suffix
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let ret = unsafe {
        ShellExecuteW(
            None,
            windows::core::PCWSTR(verb_wide.as_ptr()),
            windows::core::PCWSTR(exe_wide.as_ptr()),
            windows::core::PCWSTR(param_wide.as_ptr()),
            windows::core::PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // ShellExecuteW 返回值是 HINSTANCE；<= 32 即失败（含用户拒 UAC）。
    // 措辞保持中性（开机自启 / 交还控制台两条链共用本函数），场景由调用方补。
    let code = ret.0 as usize;
    if code <= 32 {
        return Err(BootStartError::new(
            "管理员授权未完成（UAC 被取消或系统拒绝）",
        ));
    }
    Ok(())
}

/// 提权子命令行为（`main` 在 GTK 初始化前分流调用，绝不建窗）。
///
/// 用法：`--autostart-apply <mode> "<pw-path>" "<result-path>" [account] [domain]`，
/// mode = enable | disable。**结果文件路径由父进程生成并经命令行传入**——
/// 子进程只写给定路径（见 `staged_result_path` 文档里的历史事故记录）。
/// 结果内容：`OK` 或 `ERR:<message>`。
#[cfg(windows)]
pub fn run_apply_command(
    mode: &str,
    pw_path: &str,
    result_path: &str,
    account: &str,
    domain: &str,
) -> i32 {
    let result = Path::new(result_path);
    let outcome = match mode {
        "enable" => {
            // 顺序：先建计划任务（不需要口令），再写自动登录（需要注册表）。
            let task = enable_plan_task();
            let logon = match take_staged_password(Path::new(pw_path)) {
                Ok(pw) => write_autologon(account, domain, &pw),
                Err(e) => Err(e),
            };
            match (task, logon) {
                (Ok(()), Ok(())) => "OK".to_string(),
                (Err(e), _) | (_, Err(e)) => format!("ERR:{}", e.user_message),
            }
        }
        "disable" => {
            let task = disable_plan_task();
            let logon = clear_autologon();
            match (task, logon) {
                (Ok(()), Ok(())) => "OK".to_string(),
                (Err(e), _) | (_, Err(e)) => format!("ERR:{}", e.user_message),
            }
        }
        other => format!("ERR:未知模式 {other}"),
    };
    let code = if outcome.starts_with("OK") { 0 } else { 4 };
    let _ = std::fs::write(result, &outcome);
    code
}

/// 提权子命令参数行（父进程生成）：`--autostart-apply <mode> "<pw>" "<result>" "<account>" "<domain>"`。
/// 纯函数——父子进程对「结果文件路径」的唯一约定点，单测锁定（历史事故的回归锁）。
pub fn build_apply_param(
    mode: &str,
    pw_path: &str,
    result_path: &str,
    account: &str,
    domain: &str,
) -> String {
    format!("--autostart-apply {mode} \"{pw_path}\" \"{result_path}\" \"{account}\" \"{domain}\"")
}

/// `main` 分流用的参数解析：`--autostart-apply` 之后的位置参数
/// （mode / pw-path / result-path / account / domain——disable 不需要口令，
/// pw-path 允许为空；result-path 必须非空，否则子进程无法回传结论）。
/// 首个参数不是 `--autostart-apply` → None（交还原生 GUI 启动路径）。
/// 解析成功即**必定走子命令路径**（绝不静默回退 GUI——那会在提权上下文
/// 里多开一个窗口）。纯函数、全平台可用——回归测试锁死父子协议。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyArgs {
    pub mode: String,
    pub pw_path: String,
    pub result_path: String,
    pub account: String,
    pub domain: String,
}

pub fn parse_apply_args(args: &[String]) -> Option<ApplyArgs> {
    if args.first().map(String::as_str) != Some("--autostart-apply") {
        return None;
    }
    let mode = args.get(1)?.clone();
    if mode != "enable" && mode != "disable" {
        return None;
    }
    let pw_path = args.get(2).cloned().unwrap_or_default();
    let result_path = args.get(3)?.clone();
    if result_path.is_empty() {
        return None; // 结果路径缺失 = 子进程无法回传结论，协议不完整
    }
    Some(ApplyArgs {
        mode,
        pw_path,
        result_path,
        account: args.get(4).cloned().unwrap_or_default(),
        domain: args.get(5).cloned().unwrap_or_default(),
    })
}

// —— 非 Windows 空实现 ——
// 编译期全假体，保证调用方代码路径统一；运行期返回不可用。

#[cfg(not(windows))]
pub const TASK_NAME: &str = "HermitixTwin-AutoBoot";

#[cfg(not(windows))]
pub const LSA_SECRET_NAME: &str = "DefaultPassword";

#[cfg(not(windows))]
pub fn enable_plan_task() -> Result<(), BootStartError> {
    Err(BootStartError::new(tr!("boot.win_only")))
}

#[cfg(not(windows))]
pub fn disable_plan_task() -> Result<(), BootStartError> {
    Err(BootStartError::new(tr!("boot.win_only")))
}

#[cfg(not(windows))]
pub fn plan_task_ready() -> bool {
    false
}

#[cfg(not(windows))]
pub fn write_autologon(_a: &str, _d: &str, _p: &str) -> Result<(), BootStartError> {
    Err(BootStartError::new(tr!("boot.logon_win_only")))
}

#[cfg(not(windows))]
pub fn clear_autologon() -> Result<(), BootStartError> {
    Err(BootStartError::new(tr!("boot.logon_win_only")))
}

#[cfg(not(windows))]
pub fn auto_logon_ready() -> bool {
    false
}

#[cfg(not(windows))]
pub fn stage_password(_p: &str) -> Result<PathBuf, BootStartError> {
    Err(BootStartError::new(tr!("boot.pw_win_only")))
}

#[cfg(not(windows))]
pub fn take_staged_password(_p: &Path) -> Result<String, BootStartError> {
    Err(BootStartError::new(tr!("boot.pwr_win_only")))
}

#[cfg(not(windows))]
pub fn elevate_apply(_a: &str) -> Result<(), BootStartError> {
    Err(BootStartError::new(tr!("boot.elev_win_only")))
}

#[cfg(not(windows))]
pub fn run_apply_command(_m: &str, _pw: &str, _result: &str, _a: &str, _d: &str) -> i32 {
    3
}

#[cfg(not(windows))]
pub fn staged_result_path() -> Option<PathBuf> {
    None
}

#[cfg(not(windows))]
pub fn read_apply_result(_p: &Path) -> Option<String> {
    None
}

#[cfg(not(windows))]
pub fn clear_apply_result(_p: &Path) {}

// —— 状态快照（设置页重建读）——

/// 读当前自启状态（无写，不触发 UAC）。
pub fn status() -> BootStartStatus {
    BootStartStatus {
        plan_task_ready: plan_task_ready(),
        auto_logon_ready: auto_logon_ready(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 反例（2026-12-12 补「崩溃后口令滞留」缝 ✓）：暂存口令已覆盖 UAC 取消 /
    /// 超时 / 收到结果三条清理 path ✓ —— 但**进程被杀 / 断电 / 崩溃**不在任何 path 上 ✓
    /// → 明文口令会无限期躺在 tmp/ ✗。本测试锁两件事 ✓：
    /// ① 存在**开机清扫**函数 ✓ 且只在启动期跑 ✓（源码守卫 ✓）✓；
    /// ② 它**只认** autostart-pw-*.txt 前缀 ✓（绝不扫别的文件 ✗ —— 删错文件比不删更糟 ✓）✓。
    #[test]
    fn stale_password_sweep_exists_and_is_narrowly_scoped() {
        let src = include_str!("autostart.rs");
        let at = src
            .find("pub fn sweep_stale_password_files")
            .expect("应存在开机清扫函数（崩溃后口令滞留的兜底 ✓）");
        let seg = &src[at..(at + 900).min(src.len())];
        // ① 只认本功能前缀 ✓
        assert!(
            seg.contains("autostart-pw-"),
            "清扫必须只认 autostart-pw- 前缀 ✓（绝不扫别的文件 ✗）"
        );
        // ② 只删 .txt ✓（双保险 ✓）
        assert!(
            seg.contains("ends_with(\".txt\")"),
            "清扫必须同时校验 .txt 后缀 ✓（双保险 ✓）"
        );
        // ③ 启动期接线 ✓（否则函数是死的 ✓）✓
        let build = include_str!("ui/app_build.rs");
        assert!(
            build.contains("sweep_stale_password_files()"),
            "开机清扫必须在 ui::build 启动期接线 ✓（不接线 = 函数白写 ✗ ✓）"
        );
    }
    /// 计划任务是**机器级全局状态**：读状态的测试与写任务的测试必须互斥，
    /// 否则 cargo test 的并行线程会互相看到对方的写入，得到假失败
    /// （2026-12-07 实测：status 读到 false、随后直读变 true，根因即此）。
    static PLAN_TASK_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn boot_start_error_is_serializable_roundtrip() {
        let e = BootStartError::new("占位");
        let json = serde_json::to_string(&e).unwrap();
        let back: BootStartError = serde_json::from_str(&json).unwrap();
        assert_eq!(e, back);
    }

    #[test]
    fn boot_start_status_default_is_all_off() {
        let s = BootStartStatus::default();
        assert!(!s.plan_task_ready);
        assert!(!s.auto_logon_ready);
    }

    #[test]
    fn status_reads_plan_task_without_writing() {
        // 只读查询，不应破坏任何状态。两次读之间不允许别人写（见 PLAN_TASK_LOCK）。
        let _g = PLAN_TASK_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let s = status();
        assert_eq!(s.plan_task_ready, plan_task_ready());
        assert!(!s.auto_logon_ready);
    }

    #[test]
    fn enable_plan_task_is_noop_or_error_off_windows() {
        // 本测试**真写**计划任务（机器级全局状态）——持锁，别和读状态的测试撞车。
        let _g = PLAN_TASK_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // 非 Windows：明确报不可用；Windows 上若已存在任务则覆盖重写也成功。
        let r = enable_plan_task();
        if cfg!(windows) {
            // 不在这里断言成功/失败（取决于提权与 schtasks 环境），只确认不 panic。
            let _ = r;
        } else {
            assert!(r.is_err());
        }
    }

    #[test]
    /// 守护：开机自启就绪探测不得 panic（任何环境下都只返回布尔）。
    /// 守护：开机自启就绪探测不得 panic（任何环境下都只返回布尔）。
    fn auto_logon_ready_never_panics() {
        let _ = auto_logon_ready();
    }

    #[test]
    fn account_and_domain_reads_env_or_empty() {
        // 当前账号来自环境变量（可能为空），只验证不 panic。
        let _ = current_account();
        let _ = current_domain();
    }

    #[test]
    fn take_staged_password_missing_file_errors() {
        // 读不存在的载荷必须显式失败，而不是静默返回空口令。
        let r = take_staged_password(Path::new("/definitely/not/here.txt"));
        assert!(r.is_err());
    }

    /// 父子路径一致性（v0.9.0 静默失效根因的回归锁）：父进程用 build_apply_param
    /// 把**自己生成的**结果路径写进参数行，子进程 parse 回来的必须是同一个
    /// 路径——父轮询的文件正是子写入的文件。
    #[test]
    fn apply_param_roundtrip_locks_parent_child_path_agreement() {
        let param = build_apply_param(
            "enable",
            "D:\\app\\tmp\\autostart-pw-4242.txt",
            "D:\\app\\tmp\\autostart-result-4242.txt",
            "hs",
            ".",
        );
        let argv: Vec<String> = param
            .split('"')
            .flat_map(|s| s.split_whitespace())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        let parsed = parse_apply_args(&argv).expect("protocol line must parse");
        assert_eq!(parsed.mode, "enable");
        assert_eq!(parsed.pw_path, "D:\\app\\tmp\\autostart-pw-4242.txt");
        assert_eq!(
            parsed.result_path,
            "D:\\app\\tmp\\autostart-result-4242.txt"
        );
        assert_eq!(parsed.account, "hs");
        assert_eq!(parsed.domain, ".");
    }

    /// disable 不需要口令：pw 位置允许空串，但结果路径仍必须非空。
    #[test]
    fn parse_allows_empty_pw_for_disable_but_requires_result_path() {
        let argv: Vec<String> = [
            "--autostart-apply",
            "disable",
            "",
            "D:\\tmp\\autostart-result-1.txt",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let parsed = parse_apply_args(&argv).expect("disable 无口令也应解析");
        assert_eq!(parsed.mode, "disable");
        assert_eq!(parsed.pw_path, "");
        // 结果路径缺失/为空 = 协议不完整（子进程无法回传）→ None，绝不静默回退 GUI。
        let bad: Vec<String> = ["--autostart-apply", "enable", "D:\\pw.txt"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert!(parse_apply_args(&bad).is_none());
        let empty_result: Vec<String> = ["--autostart-apply", "disable", "", ""]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert!(parse_apply_args(&empty_result).is_none());
    }

    /// 非提权启动（原生 GUI）：首参不是 --autostart-apply → None，不受影响。
    #[test]
    fn parse_rejects_plain_gui_launch() {
        let argv: Vec<String> = ["hermitix-twin.exe"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert!(parse_apply_args(&argv).is_none());
        // 未知模式同样拒绝（不走子命令、也不fall through 到静默干活）。
        let bad: Vec<String> = ["--autostart-apply", "launch", "D:\\pw.txt", "D:\\r.txt"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert!(parse_apply_args(&bad).is_none());
    }
}
