//! vdd_control 的cli段（按规则 22 从 vdd_control.rs 拆出）。

use super::*;

/// CLI 用法文本（一行行拼，便于单测断言子命令齐全）。
pub fn cli_usage() -> String {
    [
        "ZakoVDD 驱动调试（用户态控制通道）",
        "",
        "用法：hermitix-twin.exe vdd <子命令> [参数...]",
        "",
        "  ping            存活探测（最便宜；打开接口本身会唤醒驱动）",
        "  caps            查询 v2 帧通道能力（槽位数/元数据大小/标志）",
        "  CMD <命令>      透传驱动命令，例如：",
        "                      CREATEMONITOR / DESTROYMONITOR",
        "                      SETMODES 1920x1080x60",
        "                      REFRESHMODES / RELOAD_DRIVER",
        "                      HDRPLUS / SDR10 / CUSTOMEDID <hex>",
        "  info            控制接口 + 后端可用性一览（设置页同源）",
        "  list            后端探测详情（含驱动版本/虚拟屏数）",
        "  driver          驱动安装态（是否注册/版本/DLL哈希/随包INF/帧通道）",
        "  install         一键安装（注册驱动包 + 装设备，需管理员）",
        "  install_display 显示器驱动一键安装（① 装设备 → ② 等控制接口 → ③ 建虚拟屏，",
        "                     只装显示器 ✓ 一次 UAC ✓）",
        "  install_all     一键安装并配置（显示器链 + ④ 装鼠标 → ⑤ 鼠标复检；一次 UAC ✓）",
        "  reinstall       一键重装（先卸后装，需管理员）",
        "  reinstall_display 显示器驱动一键修复（先卸后装 + 建屏，需管理员）",
        "  uninstall       卸载驱动（需管理员）",
        "  config          自动配置：建虚拟显示器 + 克隆拓扑（需管理员）",
        "  restore         恢复自动配置前的显示拓扑（需管理员）",
        "",
        "退出码：0 成功；1 操作失败；2 用法错误；3 控制接口不可用",
    ]
    .join("\n")
}

/// CLI 主入口。返回进程退出码。
///
/// 分流逻辑独立成函数（而非塞在 main.rs）是为了可单测——
/// 参数解析与错误映射是纯逻辑，不碰真实设备也能验。
pub fn run_cli(args: &[String]) -> i32 {
    let Some(sub) = args.first() else {
        // 无子命令：打用法并返回 2（惯例：用法错误不给 1，避免与操作失败混淆）。

        println!("{}", cli_usage());

        return 2;
    };

    // 提权子进程回传通道：--result <path>（与 vmouse 同格式：首行 0/1 + 人话说明）。
    // 提权重启的自己带上它，父进程/UI 才能拿到结果（ShellExecuteExW 捕获不了 stdout）。
    let result_path = args
        .windows(2)
        .find(|w| w[0] == "--result")
        .map(|w| w[1].clone());

    match sub.as_str() {
        "driver" => {
            // 驱动安装态一览（自动识别是否安装的地基；纯查询，无需提权）。
            let r = probe_driver();
            println!("{}", r.summary());
            println!(
                "  驱动包已注册   : {}",
                if r.package_registered { "是" } else { "否" }
            );
            if !r.published_name.is_empty() {
                println!("  发布名         : {}", r.published_name);
            }
            if !r.driver_version.is_empty() {
                println!("  驱动版本       : {}", r.driver_version);
            }
            if !r.installed_dll_hash.is_empty() {
                println!("  已装 DLL 哈希  : {}…", r.installed_dll_hash);
            } else {
                println!("  已装 DLL 哈希  : （UMDF DLL 不在系统目录）");
            }
            println!(
                "  随包 INF 存在  : {}",
                if r.bundled_inf_present { "是" } else { "否" }
            );
            if r.bundled_inf_present {
                println!("  INF 路径       : {}", r.bundled_inf_path);
            }
            println!(
                "  帧通道在线     : {}",
                if r.frame_channel_online {
                    "是"
                } else {
                    "否（无活动虚拟屏）"
                }
            );
            0
        }
        // 驱动管理走 run_driver_op——CLI 与设置页 UI 同一实现，
        // 不在这两处各写一遍（改一处忘另一处必然漂移）。
        // install_display / reinstall_display = 显示器单驱动完整链（装 → 等接口 →
        //   建屏 ✓ 收口即用 ✓ 不顺手装鼠标 ✓）；install_all = 同一条链 + 鼠标步骤。
        // 漏列 = UI 能一键装、命令行不能 → 又是「一处有一处没有」的分裂。
        "install" | "install_display" | "reinstall_display" | "install_all" | "reinstall"
        | "config" | "restore" | "uninstall" => {
            // 未提权：先用 runas 重启自己干活；拿不到 result（本机 runas 通道失效）时
            // 由 run_driver_op_elevated 内部降级到「提权计划任务」通道 ✓
            //（v0.16.26：实测 runas 返回 True 但目标程序从不运行 ✓ 故必须有降级 ✓）。
            if !is_elevated() {
                let (text, ok) = super::elevated::run_driver_op_elevated(sub);
                println!("{text}");
                if let Some(rp) = result_path {
                    let _ = std::fs::write(&rp, format!("{}\n{}\n", if ok { 1 } else { 0 }, text));
                }
                if ok {
                    return 0;
                }
                eprintln!("ERR: {text}");
                return 1;
            }
            let (text, ok) = run_driver_op(sub);
            println!("{text}");
            if let Some(rp) = result_path {
                let _ = std::fs::write(&rp, format!("{}\n{}\n", if ok { 1 } else { 0 }, text));
            }
            if ok {
                0
            } else {
                eprintln!("ERR: {text}");
                1
            }
        }
        "run-task-op" => {
            // 供「驱动运维计划任务」的提权进程执行：op 走 sidecar 文件，
            // 结果写固定 result 文件（由 run_via_scheduled_task 读回）。
            let op =
                std::fs::read_to_string(super::elevated::task_sidecar_path()).unwrap_or_default();
            let op = op.trim();
            if op.is_empty() {
                let _ = std::fs::write(
                    super::elevated::task_result_path(),
                    "0\n降级通道：sidecar 里没有 op\n",
                );
                return 1;
            }
            let (text, ok) = run_driver_op(op);
            let _ = std::fs::write(
                super::elevated::task_result_path(),
                format!("{}\n{}\n", if ok { 1 } else { 0 }, text),
            );
            if ok {
                0
            } else {
                eprintln!("ERR: {text}");
                1
            }
        }
        "ping" => {
            let ch = match ControlChannel::open() {
                Ok(c) => c,

                Err(ControlError::NotFound) => {
                    eprintln!("ERR: 控制接口不存在（驱动未安装或未创建虚拟显示器）");

                    return 3;
                }

                Err(e) => {
                    eprintln!("ERR: {e}");

                    return 1;
                }
            };

            match ch.ping() {
                Ok(()) => {
                    println!("OK: pong  device={}", ch.device_path());

                    0
                }

                Err(e) => {
                    eprintln!("ERR: {e}");

                    1
                }
            }
        }

        "caps" => {
            let ch = match open_or_report() {
                Ok(c) => c,

                Err(code) => return code,
            };

            match ch.frame_channel_caps() {
                Ok(Some(c)) => {
                    println!(
                        "OK: caps max_slots={} metadata_size={} flags={:#x}",
                        c.max_shared_slots, c.metadata_size, c.flags
                    );

                    0
                }

                Ok(None) => {
                    // 驱动不实现 v2 协商（ERROR_NOT_SUPPORTED）或返回空。

                    // 这不是错误：头文件规定此时按 legacy 命名对象对待。

                    println!("OK: caps legacy");

                    println!("    驱动未实现 v2 帧通道协商（或返回空能力）。");

                    println!(
                        "    按 legacy 路径读取：Global\\ZakoVDD_Meta_0 / Frame_0 / FrameReady_0。"
                    );

                    println!("    这与 vdd_channel 的探测逻辑一致，无需额外处理。");

                    0
                }

                Err(e) => {
                    eprintln!("ERR: {e}");

                    1
                }
            }
        }

        "CMD" => {
            // 后续参数以空格拼回一条命令（驱动侧按整串解析）。
            // v0.43.7：--result <path> 是本进程的结果回传通道，**不是驱动命令的一部分**，
            // 必须剔掉再拼——否则驱动收到 "REFRESHMODES --result D:\..." 这种污染串，
            // 解析失败只会回空（实测踩到：命令看似下发成功、实际什么都没干）。
            let rest: Vec<String> = {
                let src = &args[1..];
                let mut out = Vec::new();
                let mut i = 0;
                while i < src.len() {
                    if src[i] == "--result" {
                        i += 2; // 连它的路径值一起跳过
                        continue;
                    }
                    out.push(src[i].clone());
                    i += 1;
                }
                out
            };

            if rest.is_empty() {
                eprintln!("ERR: vdd CMD 缺少命令内容");

                return 2;
            }

            let command = rest.join(" ");

            // v0.43.7：未提权就自己弹 UAC 干活（与 install 同一套路）。
            // 以前这里只打一句 WARN——命令被驱动「静默无效果」地收下，
            // 调用方还以为成功了（2026-12-07 实测：REFRESHMODES 既无 UAC 也无回传）。
            if !is_elevated() {
                return elevate_self(args);
            }
            let ch = match open_or_report() {
                Ok(c) => c,

                Err(code) => return code,
            };

            match ch.command(&command) {
                Ok(reply) => {
                    // 驱动回了话就原样展示——这是判断「真成功还是被拒」的唯一依据。

                    let shown = if reply.trim().is_empty() {
                        println!("OK: 命令已下发 command={command}");
                        format!("OK: 命令已下发 command={command}")
                    } else {
                        println!("OK: command={command}");

                        println!("    driver: {reply}");
                        format!("OK: command={command} driver: {reply}")
                    };
                    if let Some(rp) = result_path {
                        let _ = std::fs::write(&rp, format!("1\n{shown}\n"));
                    }

                    0
                }

                Err(e) => {
                    eprintln!("ERR: {e}");

                    1
                }
            }
        }

        "info" => {
            // 控制接口存在性 + 后端探针总览（设置页同源，但不依赖 UI）。

            let present = control_interface_present();

            println!("控制接口: {}", if present { "在线" } else { "不在" });
            // 锁屏捕获就绪度（v0.20.0）：只看「通道在」不够，拓扑不对也读不到锁屏。
            #[cfg(windows)]
            {
                let topo = crate::display::current_topology();
                let v = crate::vdd_backend::lock_screen_capture_ready(topo);
                match v {
                    crate::vdd_backend::LockScreenVerdict::Ready { note } => {
                        println!("锁屏捕获: 就绪（{note}）");
                    }
                    crate::vdd_backend::LockScreenVerdict::NotReady { reason } => {
                        println!("锁屏捕获: 未就绪（{reason}）");
                    }
                }
            }
            let elev = is_elevated();
            println!(
                "管理员权限: {}",
                if elev {
                    "是"
                } else {
                    "否（改动拓扑的命令可能无效）"
                }
            );

            if !present {
                println!("  （驱动未安装，或未创建过虚拟显示器）");
            }

            let (chosen, probes) =
                crate::vdd_backend::resolve(crate::vdd_backend::VddBackendKind::Auto);

            println!(
                "生效后端: {}",
                chosen
                    .map(|k| k.label().to_string())
                    .unwrap_or_else(|| "无（两个后端都不可用）".into())
            );

            for p in &probes {
                let mark = if p.available { "可用" } else { "不可用" };

                let mut line = format!("  {}: {}", p.kind.label(), mark);

                if !p.detail.is_empty() {
                    line.push_str(&format!("（{}", p.detail));

                    if p.available && p.display_count > 0 {
                        line.push_str(&format!("，{} 块虚拟屏", p.display_count));
                    }

                    if !p.driver_version.is_empty() {
                        line.push_str(&format!("，驱动 v{}", p.driver_version));
                    }

                    line.push(')');
                }

                println!("{line}");
            }

            0
        }

        "list" => {
            let (chosen, probes) =
                crate::vdd_backend::resolve(crate::vdd_backend::VddBackendKind::Auto);

            println!(
                "生效: {}",
                chosen
                    .map(|k| k.as_str().to_string())
                    .unwrap_or_else(|| "none".into())
            );

            for p in &probes {
                println!(
                    // 定长对齐便于扫读：标签统一占 24 列。
                    "  {:<24} available={} displays={} version={} detail={}",
                    p.kind.as_str(),
                    p.available,
                    p.display_count,
                    p.driver_version,
                    p.detail
                );
            }

            0
        }

        "-h" | "--help" | "help" => {
            println!("{}", cli_usage());

            0
        }

        other => {
            eprintln!("ERR: 未知子命令「{other}」\n");

            eprintln!("{}", cli_usage());

            2
        }
    }
}

/// 打开控制接口；失败时打印人话并返回退出码。
fn open_or_report() -> Result<ControlChannel, i32> {
    match ControlChannel::open() {
        Ok(c) => Ok(c),

        Err(ControlError::NotFound) => {
            eprintln!("ERR: 控制接口不存在（驱动未安装或未创建虚拟显示器）");

            Err(3)
        }

        Err(e) => {
            eprintln!("ERR: {e}");

            Err(1)
        }
    }
}
