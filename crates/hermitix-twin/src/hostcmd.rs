//! 主机指令执行（R3 一键重启，F-LOGIN-UNLOCK）：把经 AEAD 通道收到的
//! [`HostCommand`] 落成本机系统动作。
//!
//! 边界（诚实口径）：本模块只做**重启**一个动作，且只在指令来源合法
//! （已建立加密会话的客户端）时被 runtime 调用——协议层语义见
//! `hermitix_transport::secure::SecureCommandReceiver`（密钥域 + seq
//! 防重放 + 会话 epoch 绑定，伪造包进不来）。
//!
//! 「开机自启动」（R3 第二项：Winlogon 自动登录 + 计划任务）不在这里——
//! 那是设置页配置驱动的应用层行为，口令明文进 LSA Secret 需独立开关
//! 与强告知，见设计文档 §9.5。

use hermitix_core::{HostCommand, HostCommandOutcome, HostCommandReport};

/// 执行主机指令并产出回执。当前集合只有 [`HostCommand::Reboot`]。
///
/// 回执**先于**系统调用返回给调用方（调用方负责先发送、后执行）——
/// 重启一旦发出，进程随之退出，再不会有发送机会。
pub fn execute(cmd: HostCommand) -> HostCommandReport {
    match cmd {
        // v0.14.0（R1）：切采集屏不是系统动作，而是改会话采集配置——
        // 由 runtime 的指令循环直接处理（会话内重配）。走到这里说明
        // 调用方把非系统类指令误投入本模块，返回 Unsupported 而非崩掉。
        HostCommand::SetCaptureMonitor { .. } => HostCommandReport::new(
            HostCommandOutcome::Unsupported,
            "切换采集显示器由会话层处理，不经过系统指令通道",
        ),
        // 协议 §10：REKEY 由控制通道处理（不在系统动作集合里 ✓）。
        HostCommand::Rekey { .. } => HostCommandReport::new(
            HostCommandOutcome::Unsupported,
            "密钥轮换请求需由会话控制流程处理，尚未在本动作通道执行",
        ),
        // 协议 §10：轮换**确认**（客户端 → 主机 ✓）同样由控制通道处理 ✓，
        // 不属于系统动作 ✓ → 走到这里说明调用方误投 ✓（如实回报 ✓）。
        HostCommand::RekeyAck { .. } => HostCommandReport::new(
            HostCommandOutcome::Unsupported,
            "密钥轮换确认需由会话控制流程处理，尚未在本动作通道执行",
        ),
        // 会话关闭通知 ✓（客户端 → 主机 ✓）由会话控制流程处理 ✓，
        // 不属于系统动作 ✓ → 走到这里说明调用方误投 ✓（如实回报 ✓）。
        HostCommand::SessionClose { .. } => HostCommandReport::new(
            HostCommandOutcome::Unsupported,
            "会话关闭通知需由会话控制流程处理，尚未在本动作通道执行",
        ),
        HostCommand::Reboot => {
            if reboot_machine() {
                HostCommandReport::new(HostCommandOutcome::Accepted, "被控端正在重启")
            } else {
                HostCommandReport::new(
                    HostCommandOutcome::Unsupported,
                    "重启指令执行失败，请在被控端手动重启",
                )
            }
        }
    }
}

/// 立即重启本机。Windows：`ExitWindowsEx(EWX_REBOOT|EWX_FORCE)`，
/// 失败回落 `shutdown /r /t 0`；非 Windows：恒 false（客户端会看到
/// Unsupported 回执），产品不假装支持。
#[cfg(windows)]
fn reboot_machine() -> bool {
    use windows::Win32::System::Shutdown::{
        ExitWindowsEx, EWX_FORCE, EWX_REBOOT, SHTDN_REASON_MAJOR_OTHER,
    };
    // EWX_FORCE 通常足够；无权限/被策略限制时返回 Err，走 shutdown.exe 回落。
    let ok = unsafe { ExitWindowsEx(EWX_REBOOT | EWX_FORCE, SHTDN_REASON_MAJOR_OTHER) };
    if ok.is_ok() {
        tracing::info!("R3：ExitWindowsEx 重启指令已受理");
        return true;
    }
    tracing::warn!("R3：ExitWindowsEx 失败，回落 shutdown /r /t 0");
    match std::process::Command::new("shutdown")
        .args(["/r", "/t", "0"])
        .spawn()
    {
        Ok(_) => {
            tracing::info!("R3：shutdown /r /t 0 已发起");
            true
        }
        Err(e) => {
            tracing::warn!("R3：shutdown 回落失败：{e}");
            false
        }
    }
}

#[cfg(not(windows))]
fn reboot_machine() -> bool {
    tracing::warn!("R3：非 Windows 平台不支持一键重启");
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 载荷形状锁定：Reboot 指令的协议 JSON 与字段名不得漂移
    /// （跨端 serde 兼容，旧端看到未知变体按丢包处理）。
    #[test]
    fn reboot_command_json_shape_is_stable() {
        let json = serde_json::to_string(&HostCommand::Reboot).unwrap();
        assert_eq!(json, "\"reboot\"");
    }

    /// 回执构造契约：detail 空串回落 outcome.label()。
    #[test]
    fn report_new_falls_back_to_label_on_empty_detail() {
        let r = HostCommandReport::new(HostCommandOutcome::Unsupported, "   ");
        assert_eq!(r.detail, HostCommandOutcome::Unsupported.label());
    }

    /// 平台分支可观测：非 Windows 恒 Unsupported，不假装修重启。
    #[test]
    #[cfg(not(windows))]
    fn reboot_is_unsupported_off_windows() {
        let report = execute(HostCommand::Reboot);
        assert_eq!(report.outcome, HostCommandOutcome::Unsupported);
    }
}
