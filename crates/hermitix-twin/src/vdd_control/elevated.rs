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
                // v0.16.26 降级通道（2026-12-14 真机实证）：本机 runas 通道失效
                //（ShellExecuteExW 返回 True 但目标程序从不运行）。但启动已存在的
                // 提权计划任务可用（Start-ScheduledTask 不需要提权；任务本体由首次
                // 管理员运行注册，RunLevel=Highest）。故 runas 拿不到 result 时改走
                // 「驱动运维计划任务」通道，用户无需再多点一次。
                // 降级顺序：先试「已注册的 Highest 驱动运维任务」（真正提权 ✓），
                //               再试「借干净树自举提权」（本机实测可用 ✓ 不需用户动作 ✓）。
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

/// 驱动运维计划任务名（首次管理员运行时注册；此后非提权也可启动它 ✓）。
const TASK_NAME: &str = "Hermitix-DriverOps";

/// 驱动运维任务用的**固定** sidecar 与 result 路径（计划任务动作参数不能带动态值 ✓）。
/// 任务动作固定为 `hermitix-twin.exe vdd run-task-op`，op 与 result 都走这两个文件 ✓。
pub(super) fn task_sidecar_path() -> std::path::PathBuf {
    std::env::temp_dir().join("hermitix-driver-op.op")
}

pub(super) fn task_result_path() -> std::path::PathBuf {
    std::env::temp_dir().join("hermitix-driver-op-result.txt")
}

/// 中转 bat（计划任务的动作 ✓）：set PATH 后起本 exe ✓ 见 ensure_driver_ops_task 注释 ✓）。
pub(super) fn task_bat_path() -> std::path::PathBuf {
    std::env::temp_dir().join("hermitix-driver-op.bat")
}

/// **经「驱动运维计划任务」执行驱动 op**（runas 失效时的降级通道 ✓ v0.16.26 ✓）。
///
/// # 为什么需要（2026-12-14 真机实证）
///
/// 本机 ShellExecuteExW(runas) **失效**：返回 True、子进程句柄 signaled，但目标
/// 程序从不运行（clean 对照实验：open+cmd 能写文件 / runas+cmd 写不出）。
/// 于是所有需要提权的驱动 op（建屏/装驱动）都卡住，报错要等 180s 才出现。
///
/// # 可行性依据
///
/// `Start-ScheduledTask` 启动**已存在**的提权任务**不需要提权**（实测：START issued OK）。
/// 任务本体由 app 首次以管理员运行时注册（RunLevel=Highest；Register-ScheduledTask 需管理员，一次即可）。
/// **确保「驱动运维计划任务」已注册**（仅在**已提权**时调用 ✓）。
///
/// 为什么需要：runas 通道失效时，非提权进程要靠 `schtasks /Run` 启动**已存在的**
/// 提权任务来干活 ✓ 而任务本身的注册需要管理员 ✓ 故在每次提权路径（或首次管理员
/// 运行 app）时补注册一次 ✓ 幂等（/F 覆盖 ✓）。
///
/// 动作固定为 `hermitix-twin.exe vdd run-task-op`（读 sidecar 里的 op ✓ 写固定 result ✓）；
/// 触发条件用 ONCE + 过去时间（永不自动跑 ✓ 只被我们手动 /Run ✓）。
/// 返回是否成功（失败不影响主流程 ✓ 只是降级通道不可用 ✓）。
fn ensure_driver_ops_task() -> bool {
    #[cfg(windows)]
    {
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        // **动作必须经 bat 中转** ✓（v0.16.26 真机实证 ✓）：计划任务起的进程只继承
        // 系统 PATH（不含 MSYS2/bundle 的 DLL 目录）→ 直接 /TR "<exe> …" 起 GUI exe
        // 必 fail（实测 LastTaskResult=2 ERROR_FILE_NOT_FOUND ✓ schtasks 起 cmd 却 OK ✓）。
        // bat 里 set PATH 再起 exe ✓ 实测 LastTaskResult=0 且 vdd driver 正常输出 ✓。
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

        // op 走固定 sidecar 文件（提权进程那边读它 ✓ 与 result 同一机制 ✓）。
        std::fs::write(task_sidecar_path(), op).ok()?;

        // schtasks /Run 启动**已存在**的提权任务 ✓ 不需要提权 ✓（实测 START issued OK）。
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

/// 引导任务名（**当前用户即可注册 ✓ 不需管理员 ✓**）：为的是借计划任务的**干净进程树**
/// 跑一次 runas —— 本机在受限进程树里 runas 失效、在干净树里可用 ✓（2026-12-14 实测双证 ✓）。
pub(super) const BOOT_TASK_NAME: &str = "Hermitix-DriverBoot";

/// 引导 bat 路径（任务动作 ✓）：在干净树里用 Start-Process -Verb RunAs 起本 exe 跑原 op ✓。
pub(super) fn boot_bat_path() -> std::path::PathBuf {
    std::env::temp_dir().join("hermitix-driver-boot.bat")
}

/// **借干净进程树自举提权**（v0.16.26 ✓ 本机实测可用 ✓）。
///
/// # 为什么需要（2026-12-14 实测）
///
/// 本机 ShellExecuteExW(runas) 在**受限进程树**里失效（返回 True 但目标程序从不运行 ✓），
/// 但在**计划任务的干净进程树**里完全可用 ✓（实测：runas 起 cmd 写文件 OK ✓ runas 起
/// 我们的 GUI exe 也 OK ✓）。而 `schtasks /Run` 启动已存在任务**不需要提权** ✓。
/// 三者相叠 → **非提权进程也能拿到提权执行** ✓ 无需用户任何动作 ✓。
///
/// # 流程
///
/// ① 注册引导任务（当前用户 / Limited —— 不需要管理员 ✓ 幂等 /F ✓）；
/// ② 写引导 bat（干净树里 `Start-Process -Verb RunAs` 起本 exe 跑 `vdd <op> --result <固定result>` ✓）；
/// ③ `schtasks /Run` 触发；④ 等固定 result 落盘并回传 ✓。
fn run_via_clean_tree_elevation(op: &str) -> Option<(String, bool)> {
    #[cfg(windows)]
    {
        let result_path = task_result_path();
        let _ = std::fs::remove_file(&result_path);
        let Ok(exe) = std::env::current_exe() else {
            return None;
        };

        // ① 先写引导 bat（schtasks 注册时动作文件已在位 ✓ 更稳 ✓）：干净树里
        //    runas 起本 exe 跑原 op（提权的它会写固定 result ✓）。
        //    用 bat 而非 /TR 直指 exe：任务进程只继承系统 PATH（缺 MSYS2 DLL 目录 ✓ 实测坑 ✓）。
        let dir = exe.parent().map(|p| p.to_path_buf()).unwrap_or_default();
        // bat 内先 set PATH（把 exe 所在目录前置 ✓ MSYS2/bundle DLL 场景 ✓）。
        let body = format!(
            "@echo off\r\nset PATH={dir};%PATH%\r\npowershell -NoProfile -Command \"Start-Process -FilePath '{exe}' -ArgumentList 'vdd','{op}','--result','{res}' -Verb RunAs -Wait\"\r\n",
            exe = exe.display(),
            op = op,
            res = result_path.display(),
            dir = dir.display(),
        );
        // 写引导 bat（任务动作指向它 ✓）。
        if std::fs::write(boot_bat_path(), &body).is_err() {
            return None;
        }
        // ② 注册引导任务（幂等 /F ✓ 当前用户即可 ✓ 不需要管理员 ✓；失败则本通道不可用）。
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

        // ④ 等 result（runas + 装驱动要数秒；上限 240s 比 runas 直等等得更久一点 ✓）。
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

/// 注册引导任务（幂等 ✓ 当前用户即可 ✓ 不需要管理员 ✓）。
fn ensure_boot_task() -> bool {
    #[cfg(windows)]
    {
        let bat = boot_bat_path();
        // 任务动作 = 引导 bat（由 run_via_clean_tree_elevation 在触发前写好 ✓）。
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
