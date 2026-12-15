//! 驱动操作的提权执行与结果回传（规则 22 从 install.rs 拆出）。
//!
//! 与具体安装/卸载步骤无关，是执行通道：未提权时自动弹 UAC 并等 --result 文件。
//! 公开路径经 vdd_control 的 re-export 不变。

use super::*;
use crate::trf;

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
///
/// `run_driver_op` 本身**不提权**：未提权时只返回 need_admin() 提示。于是
/// CLI 的 `vdd install` 什么都不做就退出、设置页按钮也只显示一句提示——
/// 「一键安装」弹不出 UAC，功能实际不可用（vmouse 侧早就有等价链路）。
/// 本函数补上：未提权时用 runas 重启自己去干活，等它写完结果文件再回传。
pub fn run_driver_op_elevated(op: &str) -> (String, bool) {
    #[cfg(windows)]
    {
        if is_elevated() {
            // 已在提权上下文：顺手确保降级通道的任务存在（幂等，供日后非提权触发）。
            let _ = ensure_driver_ops_task();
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
            Err(_) => {
                //（ShellExecuteExW 返回 True 但目标程序从不运行）。但启动已存在的
                // 提权计划任务可用（Start-ScheduledTask 不需要提权；任务本体由首次
                // 管理员运行注册，RunLevel=Highest）。故 runas 拿不到 result 时改走
                // 「驱动运维计划任务」通道，用户无需再多点一次。
                if let Some(r) = run_via_scheduled_task(op) {
                    return r;
                }
                if let Some(r) = run_via_clean_tree_elevation(op) {
                    return r;
                }
                (tr!("ve.no_result"), false)
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = op;
        (tr!("ve.non_win"), false)
    }
}

const TASK_NAME: &str = "Hermitix-DriverOps";

pub(super) fn task_sidecar_path() -> std::path::PathBuf {
    std::env::temp_dir().join("hermitix-driver-op.op")
}

pub(super) fn task_result_path() -> std::path::PathBuf {
    std::env::temp_dir().join("hermitix-driver-op-result.txt")
}

pub(super) fn task_bat_path() -> std::path::PathBuf {
    std::env::temp_dir().join("hermitix-driver-op.bat")
}

///
/// 本机 ShellExecuteExW(runas) **失效**：返回 True、子进程句柄 signaled，但目标
/// 程序从不运行（clean 对照实验：open+cmd 能写文件 / runas+cmd 写不出）。
/// 于是所有需要提权的驱动 op（建屏/装驱动）都卡住，报错要等 180s 才出现。
///
/// # 可行性依据
///
/// `Start-ScheduledTask` 启动**已存在**的提权任务**不需要提权**（实测：START issued OK）。
/// 任务本体由 app 首次以管理员运行时注册（RunLevel=Highest；Register-ScheduledTask 需管理员，一次即可）。
///
fn ensure_driver_ops_task() -> bool {
    #[cfg(windows)]
    {
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        // 系统 PATH（不含 MSYS2/bundle 的 DLL 目录）→ 直接 /TR "<exe> …" 起 GUI exe
        let bat = task_bat_path();
        let dir = exe.parent().map(|p| p.to_path_buf()).unwrap_or_default();
        let body = format!(
            "@echo off\r\nset PATH={};%PATH%\r\n\"{}\" vdd run-task-op\r\n",
            dir.display(),
            exe.display()
        );
        if std::fs::write(&bat, body).is_err() {
            return false;
        }
        let action = format!("{}", bat.display());
        let out = std::process::Command::new("schtasks.exe")
            .args([
                "/Create", "/TN", TASK_NAME, "/TR", &action, "/SC", "ONCE", "/ST", "00:00", "/RL",
                "HIGHEST", "/F",
            ])
            .output();
        match out {
            Ok(o) => o.status.success(),
            Err(_) => false,
        }
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn run_via_scheduled_task(op: &str) -> Option<(String, bool)> {
    #[cfg(windows)]
    {
        let result_path = task_result_path();
        // 清旧文件（避免读到上次残留）。
        let _ = std::fs::remove_file(&result_path);

        std::fs::write(task_sidecar_path(), op).ok()?;

        let out = std::process::Command::new("schtasks.exe")
            .args(["/Run", "/TN", TASK_NAME])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }

        // 等 result 落盘（装驱动要数秒；上限 180s）。
        for _ in 0..60 {
            std::thread::sleep(std::time::Duration::from_millis(1500));
            if result_path.exists() {
                break;
            }
        }
        let text = std::fs::read_to_string(&result_path).ok()?;
        let _ = std::fs::remove_file(&result_path);
        let (ok, detail) = parse_result_file(&text);
        Some((detail, ok))
    }
    #[cfg(not(windows))]
    {
        let _ = op;
        None
    }
}

pub(super) const BOOT_TASK_NAME: &str = "Hermitix-DriverBoot";

pub(super) fn boot_bat_path() -> std::path::PathBuf {
    std::env::temp_dir().join("hermitix-driver-boot.bat")
}

///
/// # 流程
///
fn run_via_clean_tree_elevation(op: &str) -> Option<(String, bool)> {
    #[cfg(windows)]
    {
        let result_path = task_result_path();
        let _ = std::fs::remove_file(&result_path);
        let Ok(exe) = std::env::current_exe() else {
            return None;
        };

        let dir = exe.parent().map(|p| p.to_path_buf()).unwrap_or_default();
        let body = format!(
            "@echo off\r\nset PATH={dir};%PATH%\r\npowershell -NoProfile -Command \"Start-Process -FilePath '{exe}' -ArgumentList 'vdd','{op}','--result','{res}' -Verb RunAs -Wait\"\r\n",
            exe = exe.display(),
            op = op,
            res = result_path.display(),
            dir = dir.display(),
        );
        if std::fs::write(boot_bat_path(), &body).is_err() {
            return None;
        }
        if !ensure_boot_task() {
            return None;
        }
        // ③ 触发任务。
        let out = std::process::Command::new("schtasks.exe")
            .args(["/Run", "/TN", BOOT_TASK_NAME])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }

        for _ in 0..80 {
            std::thread::sleep(std::time::Duration::from_millis(2000));
            if result_path.exists() {
                break;
            }
        }
        let text = std::fs::read_to_string(&result_path).ok()?;
        let _ = std::fs::remove_file(&result_path);
        let (ok, detail) = parse_result_file(&text);
        Some((detail, ok))
    }
    #[cfg(not(windows))]
    {
        let _ = op;
        None
    }
}

fn ensure_boot_task() -> bool {
    #[cfg(windows)]
    {
        let bat = boot_bat_path();
        let action = format!("{}", bat.display());
        let out = std::process::Command::new("schtasks.exe")
            .args([
                "/Create",
                "/TN",
                BOOT_TASK_NAME,
                "/TR",
                &action,
                "/SC",
                "ONCE",
                "/ST",
                "00:00",
                "/F",
            ])
            .output();
        match out {
            Ok(o) => o.status.success(),
            Err(_) => false,
        }
    }
    #[cfg(not(windows))]
    {
        false
    }
}
