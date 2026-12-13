//! 驱动操作的提权执行与结果回传（规则 22 从 install.rs 拆出）。
//!
//! 与具体安装/卸载步骤无关，是执行通道：未提权时自动弹 UAC 并等 --result 文件。
//! 公开路径经 vdd_control 的 re-export 不变。

use super::*;
use crate::trf; // R-194 ✓

/// 解析提权子进程的结果文件内容（纯函数，可单测）。
///
/// 格式：第一行 `0`/`1`（是否成功），其余为给人看的说明。
/// ShellExecuteExW 捕获不了子进程 stdout，所以结果走文件回传。
pub fn parse_result_file(text: &str) -> (bool, String) {
    let t = text.trim_start_matches('\u{feff}');
    let mut lines = t.lines();
    let ok = matches!(lines.next(), Some("1"));
    let detail: String = lines.collect::<Vec<_>>().join("\n");
    (
        ok,
        if detail.is_empty() {
            tr!("ve.no_detail")
        } else {
            detail
        },
    )
}

/// 带提权的驱动管理操作（UI 子线程 / 横幅 / CLI 共用）。
///
/// # 为什么需要它（2026-12-07 实测缺口）
///
/// `run_driver_op` 本身**不提权**：未提权时只返回 NEED_ADMIN。于是
/// CLI 的 `vdd install` 什么都不做就退出、设置页按钮也只显示一句提示——
/// 「一键安装」弹不出 UAC，功能实际不可用（vmouse 侧早就有等价链路）。
/// 本函数补上：未提权时用 runas 重启自己去干活，等它写完结果文件再回传。
pub fn run_driver_op_elevated(op: &str) -> (String, bool) {
    #[cfg(windows)]
    {
        if is_elevated() {
            return run_driver_op(op);
        }
        let exe = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => return (trf!("ve.self_path_fail", &[("e", &e.to_string())]), false),
        };
        let result_path =
            std::env::temp_dir().join(format!("hermitix-vdd-op-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&result_path);
        let param = format!("vdd {op} --result {}", result_path.display());
        use windows::Win32::Foundation::WAIT_OBJECT_0;
        use windows::Win32::System::Threading::WaitForSingleObject;
        use windows::Win32::UI::Shell::{
            ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
        };
        use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

        let file = windows::core::HSTRING::from(exe.as_os_str().to_string_lossy().to_string());
        let params = windows::core::HSTRING::from(param);
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            lpFile: windows::core::PCWSTR(file.as_ptr()),
            lpParameters: windows::core::PCWSTR(params.as_ptr()),
            lpVerb: windows::core::w!("runas"),
            fMask: SEE_MASK_NOASYNC | SEE_MASK_NOCLOSEPROCESS,
            nShow: SW_HIDE.0,
            ..Default::default()
        };
        if unsafe { ShellExecuteExW(&mut info) }.is_err() {
            let code = unsafe { windows::Win32::Foundation::GetLastError().0 };
            let why = if code == 1223 {
                tr!("ve.uac_cancel")
            } else {
                tr!("ve.elev_fail")
            };
            return (
                trf!(
                    "ve.elev_fail_code",
                    &[("w", &why.to_string()), ("c", &code.to_string())]
                ),
                false,
            );
        }
        // 等提权子进程干完活（装驱动要数秒，含等拓扑切换）。
        let wait = unsafe { WaitForSingleObject(info.hProcess, 180_000) };
        if wait != WAIT_OBJECT_0 {
            let _ = unsafe { windows::Win32::Foundation::CloseHandle(info.hProcess) };
            return (tr!("ve.elev_timeout"), false);
        }
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(info.hProcess) };
        match std::fs::read_to_string(&result_path) {
            Ok(text) => {
                let _ = std::fs::remove_file(&result_path);
                let (ok, detail) = parse_result_file(&text);
                (detail, ok)
            }
            Err(_) => (tr!("ve.no_result"), false),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = op;
        (tr!("ve.non_win"), false)
    }
}
