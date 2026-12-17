//! 主机指令执行：把经 AEAD 通道收到的 [`HostCommand`] 落成本机系统动作。
//! 当前集合：R3 一键重启、②b 应用目录查询（ListApps）、②c 应用窗口采集目标
//! （CaptureTarget，含 B 启动语义）。只在指令来源合法（已建立加密会话的客户端）
//! 时被 runtime 调用——协议层语义见 `hermitix_transport::secure::SecureCommandReceiver`
//!（密钥域 + seq 防重放 + 会话 epoch 绑定，伪造包进不来）。
//!
//! **B 启动语义（Moonlight 模型，用户裁决 2026-12-17「按照 moonlight 的方式
//! 实现」）**：CaptureTarget 点击 = 附加或启动。条目已有可见窗口 → 直接切采集源
//!（②c 既有行为）；无窗口 → 主机按条目 command 启动进程（Windows 感知分词 +
//! working_dir + CREATE_NO_WINDOW）→ 等窗 ≤10s → 切换；进程即退/超窗/程序不可
//! 解析 → Unsupported + SES 码 + payload echo（②c 路由契约：拒收必带 echo）。
//! **线格式零变更**（CaptureTarget 是 v2 既有变体——无新类型、无版本门、无
//! PROTOCOL_VERSION bump）。需 spawn+等窗的路径走专用线程（[`respond_capture_target`]）：
//! 指令循环阻塞 >8s 会触发 PEER_STALE_MS 会话终断（host_session），且输入/保活包停摆。
//!
//! 机制细节与已知风险（UAC/SecureDesktop/多窗口/带参/URI/CREATE_NO_WINDOW/并发
//! 竞态）见 [`launch`] 模块头注。
//!
//! 「开机自启动」（R3 第二项：Winlogon 自动登录 + 计划任务）不在这里——那是设置
//! 页配置驱动的应用层行为，口令明文进 LSA Secret 需独立开关与强告知，见设计
//! 文档 §9.5。

use crate::{tr, trf};
use hermitix_core::{HostCommand, HostCommandOutcome, HostCommandReport};

/// 执行主机指令并产出回执（Reboot / ListApps / CaptureTarget——含 B 启动语义）。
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
        // 应用窗口采集目标（AppTile 数据链路②c + B 启动语义）：desktop → 回桌面
        // 采集；其余 id → 目录条目附加或启动（launch_or_attach）。
        HostCommand::CaptureTarget { app_id } => execute_capture_target(&app_id),
    }
}
/// ②c：CaptureTarget 执行——采集源切换（线程安全原子状态，帧循环下一帧边界生效）。
///
/// 错误口径（回执 code 落 SES 域泛化槽——客户端 start_app 据此归 Protocol）：
/// - 目录无此 id → 「应用目录中不存在此 id 的条目」；
/// - 有条目但无可见窗口 → B 启动语义：先启动进程再等窗（≤10s）；启动失败/
///   进程即退/超窗不见 → 「启动失败/进程即退/未见可见窗口」（可操作文案）；
/// - 目录读取失败 → SYS 域（数据层故障，非协议拒收）。
#[cfg(windows)]
fn execute_capture_target(app_id: &str) -> HostCommandReport {
    if app_id == hermitix_core::CAPTURE_TARGET_DESKTOP {
        crate::window_capture::set_capture_desktop();
        tracing::info!("②c：采集源 → 桌面（默认态）");
        return accepted_capture_report(hermitix_core::CAPTURE_TARGET_DESKTOP, "桌面（desktop）");
    }
    let entries = match hermitix_core::AppCatalog::list() {
        Ok(entries) => entries,
        Err(e) => {
            return rejected_capture_report(
                app_id,
                format!("应用目录读取失败：{e}"),
                hermitix_core::error_codes::generic(hermitix_core::error_codes::DOMAIN_SYS),
            );
        }
    };
    let Some(entry) = entries.into_iter().find(|e| e.id == app_id) else {
        let detail = format!("应用目录中不存在此 id 的条目：{app_id}");
        tracing::warn!("②c：{detail}");
        return rejected_capture_report(
            app_id,
            detail,
            hermitix_core::error_codes::generic(hermitix_core::error_codes::DOMAIN_SES),
        );
    };
    // B 启动语义：附加优先（已有可见窗口），无窗口 → 启动 + 等窗。
    launch_or_attach(&entry)
}

#[cfg(not(windows))]
fn execute_capture_target(app_id: &str) -> HostCommandReport {
    tracing::warn!("②c：非 Windows 平台不支持应用窗口采集（app_id={app_id}）");
    HostCommandReport::new(
        HostCommandOutcome::Unsupported,
        "当前平台不支持应用窗口采集",
    )
}

/// 受理回执 + payload echo（`{"app_id":"<请求 id>"}`）：客户端分发线程按 payload
/// 形状（对象 ≠ list_apps 的数组）把它路由进 start_app 待取槽。
fn accepted_capture_report(app_id: &str, label: &str) -> HostCommandReport {
    let mut report = HostCommandReport::new(
        HostCommandOutcome::Accepted,
        format!("采集目标已切换：{label}"),
    );
    report.payload = Some(serde_json::json!({ "app_id": app_id }).to_string());
    report
}

/// 拒收回执 + 同款 payload echo（②c 路由契约）：**拒收也必须带 payload**——
/// 客户端分发线程只把带 payload 的回执路由进待取槽；无 payload 的拒收会被
/// 「消费即弃」丢弃，客户端只能空等到超时（Network）而看不到协议域拒收
///（Protocol）。echo 让拒收与受理走同一条分流，outcome 定性拒收。
fn rejected_capture_report(app_id: &str, detail: String, code: u16) -> HostCommandReport {
    let mut report = HostCommandReport::with_code(HostCommandOutcome::Unsupported, detail, code);
    report.payload = Some(serde_json::json!({ "app_id": app_id }).to_string());
    report
}

#[cfg(windows)]
mod launch;
#[cfg(windows)]
use launch::{launch_needed_entry, launch_or_attach};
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
///（查询类指令不拆会话）。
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

/// 应用窗口采集目标回执（AppTile 数据链路②c + B 启动语义，io.rs ADMIN 门后消费
/// 专用）：CaptureTarget → 附加或启动 → 采集源切换 → 既有指令回执通道回应
///（payload = `{"app_id":…}` echo）。返回回执供调用方上 UI 状态行；发送失败只记
/// 日志（切换类指令不拆会话，与②b 查询类同口径）。
///
/// B 启动语义异步路径：需要「spawn + 等窗」（≤10s）的条目走专用线程——指令循环
/// 阻塞 >8s 会触发 PEER_STALE_MS 会话终断（host_session），且输入/保活包停摆。
/// 线程完成后经 cmd_result_tx 发送**最终回执**；本函数即时返回「启动中」临时回执
///（只给调用方 UI 状态行，**不发客户端**——客户端 start_app 等待槽只收最终回执）。
pub(crate) fn respond_capture_target(
    cmd_result_tx: &std::sync::Arc<
        std::sync::Mutex<hermitix_transport::secure::SecureCommandSender>,
    >,
    peer: &str,
    app_id: &str,
) -> HostCommandReport {
    #[cfg(windows)]
    if let Some(entry) = launch_needed_entry(app_id) {
        let aid = entry.id.clone();
        let name = entry.name.clone();
        let tx = std::sync::Arc::clone(cmd_result_tx);
        let peer = peer.to_string();
        let spawned = std::thread::Builder::new()
            .name("host-launch".into())
            .spawn(move || {
                let report = execute(HostCommand::CaptureTarget { app_id: aid });
                let mut sender = tx.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                if let Err(e) = sender.send_report(&report, &peer) {
                    tracing::warn!("②c/B：启动回执发送失败: {e}");
                }
            });
        match spawned {
            Ok(_) => {
                let detail = format!("启动中：{name}（{app_id}）…");
                tracing::info!("②c/B：{detail}");
                return HostCommandReport::new(HostCommandOutcome::Accepted, detail);
            }
            Err(e) => {
                // 线程都起不来（极端资源耗尽）→ 回落同步执行，不让指令石沉大海。
                tracing::error!("②c/B：启动线程 spawn 失败（{e}），回落同步执行");
            }
        }
    }
    let report = execute(HostCommand::CaptureTarget {
        app_id: app_id.to_string(),
    });
    let mut sender = cmd_result_tx
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Err(e) = sender.send_report(&report, peer) {
        tracing::warn!("②c：采集目标回执发送失败: {e}");
    }
    report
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
        let a = hermitix_core::AppCatalog::add(
            "我的游戏",
            &exe,
            None,
            Some("Game Window".to_string()),
            None,
        )
        .unwrap();
        let b = hermitix_core::AppCatalog::add("编辑器", &exe, None, None, None).unwrap();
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

    /// ②c：execute(CaptureTarget) desktop 分支——受理 + payload echo 逐字段。
    #[test]
    #[cfg(windows)]
    fn capture_target_desktop_accepted_with_echo() {
        let report = execute(HostCommand::CaptureTarget {
            app_id: hermitix_core::CAPTURE_TARGET_DESKTOP.into(),
        });
        assert_eq!(report.outcome, HostCommandOutcome::Accepted);
        let payload = report.payload.expect("Accepted 回执必须带 payload echo");
        let v: serde_json::Value = serde_json::from_str(&payload).expect("echo 必须是合法 JSON");
        assert_eq!(
            v["app_id"],
            serde_json::json!(hermitix_core::CAPTURE_TARGET_DESKTOP)
        );
    }

    /// ②c/B：条目在但程序缺失（spawn 失败）→ Unsupported + SES 域码（客户端据此
    /// 归 Protocol）+ 文案含「启动失败」+ payload echo（路由契约）。B 前旧口径
    /// 「应用未运行或无可见窗口」——B 后无窗口 = 先启动，程序缺失在 spawn 处失败。
    #[test]
    #[cfg(windows)]
    fn capture_target_missing_program_rejected() {
        use crate::runtime::tests_iso::TestHome;
        let _home = TestHome::new();
        hermitix_core::AppCatalog::clear().unwrap();
        let exe = std::env::current_dir()
            .unwrap()
            .join("__never_running__.exe")
            .to_string_lossy()
            .into_owned();
        let entry = hermitix_core::AppCatalog::add("缺失程序", &exe, None, None, None).unwrap();
        let report = execute(HostCommand::CaptureTarget {
            app_id: entry.id.clone(),
        });
        assert_eq!(report.outcome, HostCommandOutcome::Unsupported);
        assert_eq!(
            report.code,
            hermitix_core::error_codes::generic(hermitix_core::error_codes::DOMAIN_SES),
            "拒绝码必须落协议域（客户端 start_app 据此归 Protocol）"
        );
        assert!(
            report.detail.contains("启动失败"),
            "文案口径锁定：{}",
            report.detail
        );
        // ②c 路由契约：拒收也必须带 payload echo。
        let payload = report.payload.expect("拒收回执必须带 payload echo");
        let v: serde_json::Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(v["app_id"], serde_json::json!(entry.id));
    }

    /// 真机全链路（②c ③ 尽力项）：起记事本 → 目录条目（exe_path 指向记事本）
    /// → execute(CaptureTarget) → Accepted + 采集源 = 窗口 + PrintWindow 出帧
    /// → 回桌面 → 清理。CI/无头环境会失败，故 ignore（本机
    /// `cargo test -- --ignored` 跑）；窗口时序波动属 flaky 可接受（有 10s 等待窗）。
    /// B 后本测试走**附加**路径（notepad 已运行 → 不重复启动）。
    #[test]
    #[ignore = "需要真实桌面与可启动记事本的本机"]
    fn live_capture_target_full_chain() {
        use crate::runtime::tests_iso::TestHome;
        let _home = TestHome::new();
        hermitix_core::AppCatalog::clear().unwrap();
        let notepad = r"C:\Windows\System32\notepad.exe";
        let _ = std::process::Command::new(notepad).spawn();
        // 等窗口出现（最多 10s）再种目录——窗口未就绪时 find 会空。
        let mut entry = None;
        for _ in 0..50 {
            std::thread::sleep(std::time::Duration::from_millis(200));
            if crate::window_capture::find_window_for_exe(notepad, None).is_some() {
                entry = Some(
                    hermitix_core::AppCatalog::add("记事本", notepad, None, None, None).unwrap(),
                );
                break;
            }
        }
        let Some(entry) = entry else {
            let _ = std::process::Command::new("taskkill")
                .args(["/F", "/IM", "notepad.exe"])
                .status();
            panic!("未等到记事本窗口");
        };
        let report = execute(HostCommand::CaptureTarget {
            app_id: entry.id.clone(),
        });
        assert_eq!(
            report.outcome,
            HostCommandOutcome::Accepted,
            "活窗口必须受理：{}",
            report.detail
        );
        assert!(
            crate::window_capture::capture_target_is_window(),
            "受理后采集源必须已切到窗口"
        );
        let (rgba, w, h) =
            crate::window_capture::capture_app_frame_scaled((640, 360)).expect("窗口抓帧失败");
        assert_eq!((w, h), (640, 360));
        assert_eq!(rgba.len(), (640 * 360 * 4) as usize);
        // 回桌面复位 + 清理。
        crate::window_capture::set_capture_desktop();
        assert!(!crate::window_capture::capture_target_is_window());
        hermitix_core::AppCatalog::clear().unwrap();
        let _ = std::process::Command::new("taskkill")
            .args(["/F", "/IM", "notepad.exe"])
            .status();
    }
}
