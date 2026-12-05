//! Hermitix Twin 桌面应用（GTK4）。
//! 单体双角色：作为主机 / 作为客户端。局域网内 Client 通过 mDNS 自动发现 Host。
//!
//! 启动序：读配置 → 单实例检查（可被设置页关闭；调试构建另可用 HT_ALLOW_MULTI=1
//! 旁路便于测试多开，正式构建不含此开关）→ GApplication activate（已有窗口只聚焦，
//! 不重复建窗）→ UI 构建（ui.rs）。
//!
//! Windows 双窗口修复：GUI 应用必须声明 `windows_subsystem = "windows"`。
//! 缺省 PE 子系统是 CONSOLE(3)，进程启动时除主窗口外还会额外弹出一个控制台
//! 窗口（用户实测「启动时显示两个窗口」即为此）。声明后由 tracing → logsink
//! 内存环形缓冲 → UI 底部「日志面板」承担原控制台的输出职责。

#![cfg_attr(windows, windows_subsystem = "windows")]

mod autostart;
mod logsink;
mod display;
mod i18n;
mod hostcmd;
mod runtime;
mod secure_desktop;
mod session_helper;
mod single_instance;
mod theme;
mod tray;
mod ui;
mod updater;
mod winsession;

use gtk4::prelude::*;
use gtk4::{glib, Application};
use hermitix_core::Config;
use std::cell::RefCell;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::Layer;

fn main() -> glib::ExitCode {
    // R3 开机自启提权子命令：必须在 GTK/单实例/日志初始化之前分流——提权的是
    // 本 exe 的 `--autostart-apply <mode> <pw-path> [account] [domain]`，
    // 干完活即退出（绝不建窗，避免出现第二个 UI 实例）。
    let argv: Vec<String> = std::env::args().collect();
    // 提权子命令协议（autostart::build_apply_param 生成）：
    // `--autostart-apply <mode> "<pw-path>" "<result-path>" [account] [domain]`。
    // 结果文件路径由父进程生成并经此传入——父/子不得各自用 pid 推路径
    // （v0.9.0 静默失效根因，回归锁见 autostart 单测）。
    if let Some(a) = autostart::parse_apply_args(argv.get(1..).unwrap_or(&[])) {
        std::process::exit(autostart::run_apply_command(
            &a.mode,
            &a.pw_path,
            &a.result_path,
            &a.account,
            &a.domain,
        ));
    }

    // 会话助手两个子命令（v0.12.0 向日葵/Sunshine 模型）：
    // `--install-session-helper`：注册 SYSTEM 计划任务（**全程唯一一次 UAC**
    // 就在拉起本子命令这一步），写完即退；`--session-helper`：常驻循环
    // （计划任务开机触发），零窗口、零单实例，直到进程被杀。
    match argv.get(1).map(String::as_str) {
        Some(session_helper::ARG_INSTALL) => {
            let detail = if cfg!(windows) {
                session_helper::register_helper()
            } else {
                Err("会话助手仅支持 Windows".into())
            };
            match detail {
                Ok(how) => {
                    println!("{how}");
                    std::process::exit(0);
                }
                Err(why) => {
                    eprintln!("会话助手注册失败：{why}");
                    std::process::exit(1);
                }
            }
        }
        Some(session_helper::ARG_RUN) => {
            #[cfg(windows)]
            session_helper::run_helper();
            #[cfg(not(windows))]
            std::process::exit(61);
        }
        _ => {}
    }

    // 初始化日志：stdout fmt（开发期可见）+ logsink 图层（UI 日志面板数据源）。
    // 两层共用同一 EnvFilter；面板消费与 RUST_LOG 过滤一致的行。
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "info".into());
    let _ = tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_filter(filter.clone()))
        .with(logsink::SinkLayer.with_filter(filter))
        .try_init();

    // 路径治理（v0.3.2）：一切落盘只允许出现在应用自身目录。
    // 启动时把 v0.3.2 前散落在 C 盘的旧文件（~/.config/hermitix-twin、
    // %LOCALAPPDATA%/HermitixTwin）**复制**进应用目录——旧文件保留，
    // 是否清理由用户决定，不做任何删除。
    let migrated = hermitix_core::paths::migrate_legacy_files();
    for (from, to) in &migrated {
        tracing::info!("旧版文件迁移（复制保留原件）：{} → {}", from.display(), to.display());
    }
    if !migrated.is_empty() {
        tracing::info!("v0.3.2 起所有配置/日志/暂存只写应用目录，不再使用 C 盘用户目录与 %TEMP%");
    }

    // 零 C 盘输出治理（用户裁决 2026-12-03）：数据根 = exe 目录（MSI 默认装到
    // D:\Hermitix Twin）。若程序被手动装到/复制到系统盘，启动告警播报——
    // 不改写行为，仅让用户知道当前落盘位置违背治理红线。
    let data_root = hermitix_core::paths::app_data_dir();
    if hermitix_core::paths::on_system_drive(&data_root) {
        tracing::warn!(
            "数据根 {} 位于系统盘——违背「部署后零 C 盘输出」红线；建议将程序目录整体迁移到其他磁盘",
            data_root.display()
        );
    }

    // 配置先行：单实例开关是用户设置，第二个进程也必须先读它才能决定是否退出。
    let config = Config::load();
    // v0.12.1 会话助手首次运行自注册（用户裁决「授权在第一次运行就做」）：
    // 未注册过助手 → 立即以 runas 拉起一次安装子命令（**全程唯一一次 UAC**），
    // 装好即退；已注册/已提权（计划任务形态）→ 直接走人，运行期零弹窗。
    // 失败（UAC 取消/非 Windows）不阻断启动——引导卡与设置页会说明未安装。
    #[cfg(windows)]
    if !session_helper::helper_registered() && !winsession::is_elevated() {
        let _ = crate::autostart::elevate_apply(session_helper::ARG_INSTALL);
    }
    // 界面语言（R2 P1）：按配置设当前语言并加载应用目录覆盖表（社区翻译入口）。
    // 必须先于 UI 构建——构建期 tr! 即按当前语言设初值。
    i18n::init(&config.language);
    // 双开契约：自研互斥体（single_instance）与 GApplication 单实例语义是两层
    // 独立防护，共用 multi_instance_wanted 同一裁决（见函数文档）。GApplication
    // 默认非 NON_UNIQUE：同 application_id 的第二实例经 D-Bus 把 activate 转交
    // 首实例后即退出（实测第二实例窗口都建不出来）。NON_UNIQUE 下每个实例都是
    // 独立 GApplication，各自 activate → 各自建窗，多开才真正成立。多开来源两个：
    // 设置页「同时只运行一个实例」开关（持久化；v0.9.3 起两层全旁路——修复前
    // 只旁路互斥层，开关形同虚设）+ HT_ALLOW_MULTI=1（仅 debug 构建）。
    #[cfg(debug_assertions)]
    let allow_multi = std::env::var("HT_ALLOW_MULTI").is_ok_and(|v| v == "1");
    #[cfg(not(debug_assertions))]
    let allow_multi = false;
    if !multi_instance_wanted(config.single_instance, allow_multi)
        && single_instance::another_instance_running()
    {
        tracing::info!("单实例：检测到已在运行的实例，本进程退出（可在设置页关闭单实例限制）");
        return glib::ExitCode::SUCCESS;
    }
    let mut app_builder = Application::builder().application_id("dev.hermitix.twin");
    if multi_instance_wanted(config.single_instance, allow_multi) {
        app_builder = app_builder.flags(gtk4::gio::ApplicationFlags::NON_UNIQUE);
    }
    let app = app_builder.build();
    let config_slot: RefCell<Option<Config>> = RefCell::new(Some(config));
    app.connect_activate(move |app| {
        // 单窗口守卫：GApplication 二次 activate（远程启动/快速双击）时，
        // 聚焦已有窗口而非重新 build（与 single_instance 叠成双防护）。
        if let Some(existing) = app
            .active_window()
            .or_else(|| app.windows().first().cloned())
        {
            tracing::info!("activate：窗口已存在，聚焦而非新建");
            existing.present();
            return;
        }
        let config = config_slot.borrow_mut().take().unwrap_or_default();
        ui::build(app, config);
    });
    app.run()
}

/// 多开裁决（纯函数，单测覆盖——设置页「单实例」开关生效性的唯一锁）。
/// 两层独立防护共用同一裁决：Win32 命名互斥体（[`single_instance`]）与
/// GApplication 唯一语义（application_id 默认唯一，第二实例经 D-Bus 把
/// activate 转交首实例后静默退出）。
///
/// 曾经的不变量破坏（用户报障「单实例的配置项失效了」）：旧实现让设置页
/// 开关只旁路互斥层、NON_UNIQUE 标志只认调试变量 HT_ALLOW_MULTI（且该
/// 变量在 release 构建被编译期剔除）——关掉开关后第二实例仍被
/// GApplication 吞掉，设置页文案「关闭后下次启动可多开」名存实亡。
///
/// 返回 true = 两层全旁路（真正多开）：开关关闭（持久化）或调试变量置位。
fn multi_instance_wanted(config_single_instance: bool, allow_multi: bool) -> bool {
    !config_single_instance || allow_multi
}

#[cfg(test)]
mod tests {
    use super::multi_instance_wanted;

    /// 设置页关掉单实例：两层防护都必须旁路（报障复现路径的锁）。
    #[test]
    fn settings_switch_off_disables_both_layers() {
        assert!(multi_instance_wanted(false, false));
        assert!(multi_instance_wanted(false, true));
    }

    /// 开关开着且无调试变量：两层防护全生效（默认行为不回归）。
    #[test]
    fn single_instance_enforced_by_default() {
        assert!(!multi_instance_wanted(true, false));
    }

    /// 调试环境变量（仅 debug 构建存在）按既有契约旁路两层。
    #[test]
    fn debug_env_var_still_bypasses() {
        assert!(multi_instance_wanted(true, true));
    }
}

