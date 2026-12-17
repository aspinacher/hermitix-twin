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

use crate::{tr, trf};
use hermitix_core::{HostCommand, HostCommandOutcome, HostCommandReport};

/// 执行主机指令并产出回执。当前集合只有 [`HostCommand::Reboot`]。
///
/// 回执**先于**系统调用返回给调用方（调用方负责先发送、后执行）——
/// 重启一旦发出，进程随之退出，再不会有发送机会。
pub fn execute(cmd: HostCommand) -> HostCommandReport {
    match cmd {
        // 由 runtime 的指令循环直接处理（会话内重配）。走到这里说明
        // 调用方把非系统类指令误投入本模块，返回 Unsupported 而非崩掉。
        HostCommand::SetCaptureMonitor { .. } => HostCommandReport::new(
            HostCommandOutcome::Unsupported,
            tr!("hostcmd.unsupported_capture_monitor"),
        ),
        HostCommand::Rekey { .. } => HostCommandReport::new(
            HostCommandOutcome::Unsupported,
            tr!("hostcmd.unsupported_rekey"),
        ),
        HostCommand::RekeyAck { .. } => HostCommandReport::new(
            HostCommandOutcome::Unsupported,
            tr!("hostcmd.unsupported_rekey_ack"),
        ),
        HostCommand::SessionClose { .. } => HostCommandReport::new(
            HostCommandOutcome::Unsupported,
            tr!("hostcmd.unsupported_session_close"),
        ),
        // 应用目录查询（AppTile 数据链路②b）：读 apps.json 序列化进回执 payload。
        // 目录损坏/缺失由 AppCatalog::list 容错为空目录（②a 口径），不另报错；
        // 仅序列化失败（不应发生）才 Unsupported。
        HostCommand::ListApps => match hermitix_core::AppCatalog::list() {
            Ok(apps) => match serde_json::to_string(&apps) {
                Ok(json) => {
                    let mut report = HostCommandReport::new(
                        HostCommandOutcome::Accepted,
                        tr!("hostcmd.list_apps_accepted"),
                    );
                    report.payload = Some(json);
                    report
                }
                Err(e) => HostCommandReport::new(
                    HostCommandOutcome::Unsupported,
                    trf!("hostcmd.list_apps_failed", &[("e", &e.to_string())]),
                ),
            },
            Err(e) => HostCommandReport::new(
                HostCommandOutcome::Unsupported,
                trf!("hostcmd.list_apps_failed", &[("e", &e.to_string())]),
            ),
        },
        HostCommand::Reboot => {
            if reboot_machine() {
                HostCommandReport::new(HostCommandOutcome::Accepted, tr!("hostcmd.reboot_accepted"))
            } else {
                HostCommandReport::new(
                    HostCommandOutcome::Unsupported,
                    tr!("hostcmd.reboot_failed"),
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

/// 应用目录查询回执（AppTile 数据链路②b，io.rs 只读预门专用）：
/// ListApps → 目录 → 序列化 → 既有指令回执通道回应。发送失败只记日志
/// （查询类指令不拆会话）。
pub(crate) fn respond_list_apps(
    cmd_result_tx: &std::sync::Mutex<hermitix_transport::secure::SecureCommandSender>,
    peer: &str,
) {
    let report = execute(HostCommand::ListApps);
    let mut sender = cmd_result_tx
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Err(e) = sender.send_report(&report, peer) {
        tracing::warn!("②b：应用目录回执发送失败: {e}");
    }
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

    /// ②b：execute(ListApps) 读隔离数据根目录（TestHome 独占 HERMITIX_DATA_DIR，
    /// 与全部 runtime 数据根测试串行）→ 先 add 再查，Accepted + payload 逐字段往返；
    /// 空目录 → payload 为空数组（②a 容错口径，不报错）。
    #[test]
    #[cfg(windows)]
    fn list_apps_report_payload_matches_catalog() {
        use crate::runtime::tests_iso::TestHome;
        let _home = TestHome::new();
        let exe = std::env::current_dir()
            .unwrap()
            .join("game.exe")
            .to_string_lossy()
            .into_owned();
        let a =
            hermitix_core::AppCatalog::add("我的游戏", &exe, Some("Game Window".to_string()), None)
                .unwrap();
        let b = hermitix_core::AppCatalog::add("编辑器", &exe, None, None).unwrap();
        let report = execute(HostCommand::ListApps);
        assert_eq!(report.outcome, HostCommandOutcome::Accepted);
        let payload = report.payload.expect("Accepted 回执必须带 payload");
        let got: Vec<hermitix_core::AppEntry> = serde_json::from_str(&payload).unwrap();
        assert_eq!(got, vec![a, b], "payload 必须与目录逐字段一致");
        // 空目录：clear 后 payload 为空数组（目录损坏同走空目录口径）。
        hermitix_core::AppCatalog::clear().unwrap();
        let report = execute(HostCommand::ListApps);
        assert_eq!(report.payload.as_deref(), Some("[]"));
    }
}
