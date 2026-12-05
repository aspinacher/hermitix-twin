//! 会话特权助手（v0.12.0，向日葵/Sunshine 模型的最小实现）。
//!
//! 架构背景（用户两次裁决的直接产物）：被控端主机软件必须在**安装/首次运行时
//! 一次性授权**，运行期零 UAC——这是向日葵 / ToDesk / Moonlight-Sunshine 的
//! 共同架构（特权常驻组件 + 普通权限 UI 壳）。旧实现「用时才提权重试」
//! （v0.11.0）方向错误：①远场无人值守点不到授权窗；②主机程序跑在 RDP 会话
//! 里时 DXGI 抓的是 RDP 虚拟屏而非本机锁屏/控制台画面（用户报障「抓错屏幕」）。
//!
//! 本模块提供一个 **SYSTEM 级常驻助手**（schtasks /RU SYSTEM /RL HIGHEST，
//! 开机触发、常驻循环）：
//! - 申请授权只发生在**首次运行注册任务**那一次（与安装时弹一次同构）；
//! - 之后任何普通权限实例把请求写成文件，助手（SYSTEM）代为执行：
//!   * tscon 把指定会话交还物理控制台；
//!   * CreateProcessAsUser 把主机程序拉进控制台会话（修复「抓错屏幕」：
//!     采集源变回物理屏；被挤掉的旧实例退出，客户端重连即看到画面）；
//!   * 安全桌面（Winlogon 登录/锁屏画面）截图——用户先看到 Windows 登录画面。
//! - 文件协议与开机自启（v0.9.6）同范式：路径父定、内容行式，纯函数解析。
//!
//! 诚实边界：助手进程为 SYSTEM，具备会话/桌面级特权；UI 壳仍为普通权限，
//! 所有特权动作必须经本助手（或用户显式授权的提权子命令）完成。

use std::path::{Path, PathBuf};

/// 助手计划任务名（与开机自启任务分开，独立生命周期）。
pub const HELPER_TASK: &str = "HermitixTwin-SessionHelper";

/// 助手子命令参数（main() 分流用）：注册 / 常驻循环。
pub const ARG_INSTALL: &str = "--install-session-helper";
pub const ARG_RUN: &str = "--session-helper";

/// 助手请求/回执目录（应用 tmp 目录下，路径治理同 v0.3.2）。
pub fn helper_dir() -> Option<PathBuf> {
    hermitix_core::paths::tmp_dir().map(|d| d.join("session-helper"))
}

/// 助手请求（行式协议）：只有一件事——抓一张安全桌面的 JPEG。
/// `SECURE=1` 恒为 1（保留字段位便于未来扩展其他助手动作）；
/// `ID=<请求号>` 供父/子配对回执与截图文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperRequest {
    /// 请求号（父进程生成，父/子据此配对回执与截图路径）。
    pub id: u64,
}

/// 生成请求文件内容（纯函数）。
pub fn format_request(r: &HelperRequest) -> String {
    format!("SECURE=1\nID={}", r.id)
}

/// 解析请求文件内容（纯函数；ID 缺失/非法返回 None）。
pub fn parse_request(text: &str) -> Option<HelperRequest> {
    let mut id = None;
    for line in text.lines() {
        let (k, v) = line.split_once('=')?;
        match k.trim() {
            "SECURE" => {}
            "ID" => id = Some(v.trim().parse().ok()?),
            _ => {}
        }
    }
    Some(HelperRequest { id: id? })
}

/// 请求文件路径（父/子同一裁决）。
pub fn request_path(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("req-{id}.txt"))
}

/// 回执文件路径。
pub fn result_path(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("res-{id}.txt"))
}

/// 安全桌面截图路径。
pub fn secure_shot_path(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("secure-{id}.jpg"))
}

/// 心跳文件（助手每轮 touch；父进程按 mtime 判断助手是否活着）。
pub fn heartbeat_path(dir: &Path) -> PathBuf {
    dir.join("heartbeat")
}

/// 回执人话（纯函数，单测覆盖——UI 直出；原始错误只进日志）。
pub fn helper_failure_receipt(err: &str) -> String {
    if err.contains("未注册") || err.is_empty() {
        return "会话助手未安装（首次运行需要一次管理员授权）——请重启本应用完成授权".to_string();
    }
    if err.contains("超时") {
        return "会话助手无响应（可能未随系统启动）——重启主机或重新打开本应用后重试".to_string();
    }
    format!("会话助手执行失败（{err}）；可重试或按引导卡手动处理")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 请求行式协议往返（父/子契约回归锁）。
    /// 请求行式协议往返（父/子契约回归锁；v0.12.0 起只余「安全桌面截图」）。
    #[test]
    fn request_protocol_roundtrip() {
        let r = HelperRequest { id: 42 };
        let text = format_request(&r);
        assert_eq!(parse_request(&text), Some(r));
        // 缺 ID → None（无法配对回执与截图路径）。
        assert_eq!(parse_request("SECURE=1"), None);
        // ID 非数字 → None。
        assert_eq!(parse_request("ID=abc"), None);
        // 协议恒带 SECURE=1（字段位保留，未来扩展其他助手动作）。
        assert!(text.contains("SECURE=1"));
    }

    /// 路径裁决稳定（父/子必须算出同一路径）。
    #[test]
    fn helper_paths_are_deterministic() {
        let dir = Path::new("D:\\tmp\\session-helper");
        assert_eq!(request_path(dir, 9), dir.join("req-9.txt"));
        assert_eq!(result_path(dir, 9), dir.join("res-9.txt"));
        assert_eq!(secure_shot_path(dir, 9), dir.join("secure-9.jpg"));
        assert_eq!(heartbeat_path(dir), dir.join("heartbeat"));
    }

    /// 回执人话 + 无 Windows 原文。
    #[test]
    fn helper_failure_receipt_is_clean() {
        let a = helper_failure_receipt("助手未注册");
        assert!(a.contains("首次运行") && !a.contains("sessionname"));
        let b = helper_failure_receipt("等待助手超时");
        assert!(b.contains("重启主机"));
    }
}

// —— Windows 实现：注册 / 常驻循环 / 特权动作 ——
#[cfg(windows)]
mod win {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fn schtasks(args: &[&str]) -> bool {
        Command::new("schtasks")
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    /// 助手计划任务是否已注册（schtasks /Query 退出码 0）。
    pub fn helper_registered() -> bool {
        schtasks(&["/Query", "/TN", HELPER_TASK])
    }

    /// 注册助手任务（**必须已在提权上下文调用**——本函数由 --install-session-helper
    /// 子命令执行，唯一的 UAC 点就在这里）：SYSTEM 身份 + 最高权限 + 开机触发，
    /// 注册完立即跑一次（不必等重启）。返回人话结论。
    pub fn register_helper() -> Result<String, String> {
        let exe = std::env::current_exe().map_err(|e| format!("无法定位当前程序路径（{e}）"))?;
        let tr = format!("\"{}\" {}", exe.display(), ARG_RUN);
        // /RU SYSTEM：开机即在 SYSTEM 上下文运行（向日葵/Sunshine 的服务等价物）。
        let args = [
            "/Create",
            "/TN",
            HELPER_TASK,
            "/SC",
            "ONSTART",
            "/TR",
            &tr,
            "/RU",
            "SYSTEM",
            "/RL",
            "HIGHEST",
            "/F",
        ];
        if !schtasks(&args) {
            return Err("注册会话助手计划任务失败（schtasks 返回失败）".into());
        }
        // 立即启动一次：注册当次即可用，不用重启。
        if !schtasks(&["/Run", "/TN", HELPER_TASK]) {
            return Err("助手任务已注册但立即启动失败（重启后可用）".into());
        }
        Ok("会话助手已注册并启动（SYSTEM 身份，开机自启）".into())
    }

    /// 心跳新鲜度（10s 内即视为活着）。
    pub fn helper_alive() -> bool {
        let Some(dir) = helper_dir() else {
            return false;
        };
        let Ok(meta) = std::fs::metadata(heartbeat_path(&dir)) else {
            return false;
        };
        let Ok(mtime) = meta.modified() else {
            return false;
        };
        mtime.elapsed().map(|d| d.as_secs() < 10).unwrap_or(false)
    }

    /// 常驻循环（--session-helper 子命令主体）：确保目录 → 建心跳 →
    /// 500ms 轮询请求文件，逐个处理后删除。永不返回。
    pub fn run_helper() -> ! {
        let Some(dir) = helper_dir() else {
            std::process::exit(60)
        };
        let _ = std::fs::create_dir_all(&dir);
        loop {
            let _ = std::fs::write(heartbeat_path(&dir), b"ok");
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if !name.starts_with("req-") || !name.ends_with(".txt") {
                        continue;
                    }
                    let path = entry.path();
                    let Ok(text) = std::fs::read_to_string(&path) else {
                        continue;
                    };
                    let Some(req) = parse_request(&text) else {
                        let _ = std::fs::remove_file(&path);
                        continue;
                    };
                    let detail = process_one(&dir, &req);
                    let _ = std::fs::write(result_path(&dir, req.id), detail);
                    let _ = std::fs::remove_file(&path);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }

    /// 处理单个请求：抓一张安全桌面 JPEG（tscon/拉起实例的旧链路已移除）。
    fn process_one(dir: &Path, req: &HelperRequest) -> String {
        let out = secure_shot_path(dir, req.id);
        match crate::secure_desktop::capture_to_jpeg(&out) {
            Ok(how) => format!("OK:{how}"),
            Err(why) => format!("ERR:{why}"),
        }
    }

    /// 应用侧：经助手执行交还控制台（**零 UAC**——助手已提权）。
    /// 应用侧：请求一张安全桌面截图（**零 UAC**——助手以 SYSTEM 常驻）。
    /// 返回截图文件路径；助手未注册/不在线 → Err（调用方据此给出引导）。
    pub fn request_secure_shot() -> Result<PathBuf, String> {
        if !helper_registered() {
            return Err("助手未注册".into());
        }
        if !helper_alive() {
            return Err("助手未运行".into());
        }
        let Some(dir) = helper_dir() else { return Err("无法定位应用临时目录".into()) };
        let _ = std::fs::create_dir_all(&dir);
        let id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let req = HelperRequest { id };
        let req_file = request_path(&dir, id);
        let res_file = result_path(&dir, id);
        let _ = std::fs::write(&req_file, format_request(&req));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            if let Ok(text) = std::fs::read_to_string(&res_file) {
                let _ = std::fs::remove_file(&req_file);
                let _ = std::fs::remove_file(&res_file);
                if text.starts_with("OK:") {
                    return Ok(secure_shot_path(&dir, id));
                }
                if let Some(msg) = text.strip_prefix("ERR:") {
                    return Err(msg.to_string());
                }
                return Err(format!("助手回执无法识别：{text}"));
            }
            if std::time::Instant::now() >= deadline {
                let _ = std::fs::remove_file(&req_file);
                return Err("等待助手超时".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
    }
}

#[cfg(windows)]
pub use win::{helper_alive, helper_registered, register_helper, request_secure_shot, run_helper};
