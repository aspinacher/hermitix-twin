//! B 启动语义机制（hostcmd 子模块，Moonlight 模型）：目录条目 command →
//! Windows 感知分词 → 程序路径解析 → spawn（working_dir + CREATE_NO_WINDOW）→
//! 循环等窗（200ms 节拍，预算 [`LAUNCH_WINDOW_TIMEOUT`] = 10s）→ 采集源切换。
//! URI 条目走 ShellExecuteW（启动照发，采集源不切——目标进程不可解析，如实拒收）。
//! 拒绝路径一律 Unsupported + SES 码 + payload echo（②c 路由契约：拒收必带 echo）。
//!
//! 契约（用户裁决 2026-12-17「按照 moonlight 的方式实现」）：
//! - 附加优先：条目已有可见窗口 → 直接切采集源（②c 既有行为，不重复启动）；
//! - 无窗口 → 启动进程；窗口在预算内出现 → 切采集源 + Accepted；
//! - 进程即退 / 超窗不见 / spawn 失败 / 程序不可解析 → 拒收（可操作文案）。
//!
//! 已知风险（不阻塞，如实记录）：
//! - UAC 提权进程：非提权主机 spawn 提权应用会在主机桌面弹 UAC（远端观看者不
//!   可见）；提权窗口对非提权主机 PrintWindow 受 UIPI 限制（抓帧失败由帧循环
//!   落回桌面链）；
//! - SecureDesktop（UAC 同意界面）激活期间窗口枚举/采集受限——启动可能「成功
//!   但等不到窗」→ 等窗超时后拒收；
//! - 多窗口条目：find_window_for_exe 取枚举序第一个（pick_window 规则 3）；
//! - 带参 command 条目：窗口匹配按**解析出的程序路径**（该 exe 的任意窗口），
//!   不按参数区分实例；
//! - CREATE_NO_WINDOW：控制台类条目不弹控制台窗（窗口采集语义下游离控制台是
//!   误采目标；GUI 应用不受影响）；
//! - 并发启动竞态：两个客户端同时点同一条目可能双 spawn（UI 侧有在途守卫；
//!   核心单槽后到覆盖同口径，v1 不做请求关联）。

use hermitix_core::HostCommandReport;

use super::{accepted_capture_report, rejected_capture_report};

/// 等窗预算（任务书 ≤10s，与 hostcmd live-test 范式同口径）。客户端 start_app
/// 等待上限（hermitix-client START_APP_TIMEOUT / twin GRID_LAUNCH_TIMEOUT_SECS）
/// = 15s = 本预算 + 5s 余量。
#[cfg(windows)]
const LAUNCH_WINDOW_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// URI 检测（Moonlight 式启动命令可为 URI：http/https/steam/file…）：scheme ≥2
/// 字符 ASCII 字母开头 + `://` + 整段无空白。盘符路径不算 URI（`C:\…` 无 `//`；
/// 极端 `C://foo` 的 scheme 仅 1 字符，同样排除——按普通程序路径走分词）。
#[cfg(windows)]
fn uri_target(command: &str) -> Option<&str> {
    let t = command.trim();
    if t.is_empty() || t.chars().any(char::is_whitespace) {
        return None;
    }
    let idx = t.find("://")?;
    let scheme = &t[..idx];
    let valid_scheme = scheme.len() >= 2
        && scheme
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.');
    valid_scheme.then_some(t)
}

/// Windows 命令行分词（CommandLineToArgvW 规则，纯函数可单测）：
///
/// - 空白分词；双引号包段（段内空白保留）；
/// - 反斜杠规则——N 个反斜杠后跟 `"`：N 偶数 → N/2 个反斜杠 + 引号切换引号态；
///   N 奇数 → N/2 个反斜杠 + 字面引号（不切换）；不跟引号的反斜杠原样；
/// - 空段（`""`）保留为空 token。
#[cfg(windows)]
fn windows_tokenize(s: &str) -> Vec<String> {
    let chars: Vec<char> = s.chars().collect();
    let mut tokens: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut has_token = false;
    let mut in_quotes = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' {
            let mut n = 0;
            while i < chars.len() && chars[i] == '\\' {
                n += 1;
                i += 1;
            }
            has_token = true;
            if i < chars.len() && chars[i] == '"' {
                for _ in 0..n / 2 {
                    cur.push('\\');
                }
                if n % 2 == 0 {
                    in_quotes = !in_quotes;
                } else {
                    cur.push('"');
                }
                i += 1;
            } else {
                for _ in 0..n {
                    cur.push('\\');
                }
            }
        } else if c == '"' {
            in_quotes = !in_quotes;
            has_token = true;
            i += 1;
        } else if c.is_whitespace() && !in_quotes {
            if has_token {
                tokens.push(std::mem::take(&mut cur));
                has_token = false;
            }
            i += 1;
        } else {
            cur.push(c);
            has_token = true;
            i += 1;
        }
    }
    if has_token {
        tokens.push(cur);
    }
    tokens
}
/// 程序路径解析（B 启动语义——窗口匹配需要目标进程 exe 全路径）：绝对路径原样；
/// 相对名先 working_dir 下找、再 PATH 找（无扩展名补 `.exe`，CreateProcess 同口径）。
/// None = 无法定位（启动语义下直接拒收，不盲等 10s）。
#[cfg(windows)]
fn resolve_program_path(program: &str, working_dir: Option<&str>) -> Option<String> {
    let p = std::path::Path::new(program);
    if p.is_absolute() {
        return Some(program.trim().to_string());
    }
    let has_ext = p.extension().is_some();
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    if let Some(wd) = working_dir {
        dirs.push(std::path::PathBuf::from(wd));
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path_var));
    }
    let candidates: Vec<String> = if has_ext {
        vec![program.to_string()]
    } else {
        vec![program.to_string(), format!("{program}.exe")]
    };
    for dir in &dirs {
        for name in &candidates {
            let cand = dir.join(name);
            if cand.is_file() {
                return Some(cand.to_string_lossy().into_owned());
            }
        }
    }
    None
}

/// ②c/B：条目 → 附加或启动。顺序：URI → 打开（窗口不可解析，如实拒收）；程序
/// 不可解析 → 拒收；已有可见窗口 → 附加（②c 既有行为，不重复启动）；否则启动
///（spawn + 等窗 ≤ [`LAUNCH_WINDOW_TIMEOUT`]）→ 切换或拒收。
#[cfg(windows)]
pub(super) fn launch_or_attach(entry: &hermitix_core::AppEntry) -> HostCommandReport {
    let command = entry.command.as_deref().unwrap_or(entry.exe_path.as_str());
    if let Some(uri) = uri_target(command) {
        return open_uri(entry, uri);
    }
    let tokens = windows_tokenize(command);
    let Some(program_token) = tokens.first() else {
        let detail = "启动命令为空（目录条目 command 缺失）".to_string();
        tracing::warn!("②c/B：{detail}");
        return rejected_capture_report(
            &entry.id,
            detail,
            hermitix_core::error_codes::generic(hermitix_core::error_codes::DOMAIN_SES),
        );
    };
    let Some(program) = resolve_program_path(program_token, entry.working_dir.as_deref()) else {
        let detail = format!("无法解析程序路径（窗口采集需要可定位的 exe）：{program_token}");
        tracing::warn!("②c/B：{detail}");
        return rejected_capture_report(
            &entry.id,
            detail,
            hermitix_core::error_codes::generic(hermitix_core::error_codes::DOMAIN_SES),
        );
    };
    // 附加优先：已有可见窗口 → 直接切换（不重复启动，②c 既有行为）。
    if let Some(hwnd) =
        crate::window_capture::find_window_for_exe(&program, entry.window_title_hint.as_deref())
    {
        crate::window_capture::set_capture_window(hwnd);
        tracing::info!(app_id = %entry.id, "②c/B：附加 → 采集源 = 应用窗口");
        return accepted_capture_report(&entry.id, &format!("{}（{}）", entry.name, entry.id));
    }
    launch_and_wait(entry, &program, &tokens[1..], LAUNCH_WINDOW_TIMEOUT)
}

/// B 启动语义：spawn → 循环等窗（200ms 节拍）→ 切换或拒收。CREATE_NO_WINDOW：
/// 控制台类应用不弹控制台窗——窗口采集语义下游离控制台是误采目标（GUI 应用
/// 不受影响）。`budget` 参数化供单测（生产 = [`LAUNCH_WINDOW_TIMEOUT`]）。
#[cfg(windows)]
fn launch_and_wait(
    entry: &hermitix_core::AppEntry,
    program: &str,
    args: &[String],
    budget: std::time::Duration,
) -> HostCommandReport {
    use std::os::windows::process::CommandExt;
    use std::time::Instant;
    /// CREATE_NO_WINDOW（Win32 进程创建标志）：不为本进程分配控制台窗口。
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = std::process::Command::new(program);
    cmd.args(args).creation_flags(CREATE_NO_WINDOW);
    if let Some(wd) = entry.working_dir.as_deref() {
        cmd.current_dir(wd);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let detail = format!("启动失败：{e}");
            tracing::warn!("②c/B：{detail}");
            return rejected_capture_report(
                &entry.id,
                detail,
                hermitix_core::error_codes::generic(hermitix_core::error_codes::DOMAIN_SES),
            );
        }
    };
    tracing::info!(
        app_id = %entry.id,
        program = %program,
        "②c/B：进程已 spawn，等待可见窗口（预算 {}s）",
        budget.as_secs()
    );
    let deadline = Instant::now() + budget;
    loop {
        if let Some(hwnd) =
            crate::window_capture::find_window_for_exe(program, entry.window_title_hint.as_deref())
        {
            crate::window_capture::set_capture_window(hwnd);
            tracing::info!(app_id = %entry.id, "②c/B：窗口已现 → 采集源 = 应用窗口");
            return accepted_capture_report(&entry.id, &format!("{}（{}）", entry.name, entry.id));
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                let exit = match status.code() {
                    Some(code) => format!("退出码 {code}"),
                    None => "被信号终止".to_string(),
                };
                let detail = format!(
                    "启动后进程即退（{exit}），未见可见窗口：{}（{}）",
                    entry.name, entry.id
                );
                tracing::warn!("②c/B：{detail}");
                return rejected_capture_report(
                    &entry.id,
                    detail,
                    hermitix_core::error_codes::generic(hermitix_core::error_codes::DOMAIN_SES),
                );
            }
            Ok(None) => {}
            Err(e) => {
                let detail = format!("启动状态查询失败：{e}");
                tracing::warn!("②c/B：{detail}");
                return rejected_capture_report(
                    &entry.id,
                    detail,
                    hermitix_core::error_codes::generic(hermitix_core::error_codes::DOMAIN_SES),
                );
            }
        }
        if Instant::now() >= deadline {
            let detail = format!(
                "已启动但 {}s 内未见可见窗口（进程仍在运行，采集源未切换）：{}（{}）",
                budget.as_secs(),
                entry.name,
                entry.id
            );
            tracing::warn!("②c/B：{detail}");
            return rejected_capture_report(
                &entry.id,
                detail,
                hermitix_core::error_codes::generic(hermitix_core::error_codes::DOMAIN_SES),
            );
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}
/// URI 条目（B）：ShellExecuteW("open") 交默认处理程序（与「开始菜单运行框
/// 打开 URL」同链路，settings_helpers::open_url 同款选型）。窗口采集无法解析目标
/// 进程（浏览器等不定）→ 如实拒收：启动照发、采集源不切（用户自行决定回桌面
/// 采集或改配普通条目）。
#[cfg(windows)]
fn open_uri(entry: &hermitix_core::AppEntry, uri: &str) -> HostCommandReport {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
    let operation = wide("open");
    let target = wide(uri);
    let result = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(operation.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    let ses = hermitix_core::error_codes::generic(hermitix_core::error_codes::DOMAIN_SES);
    // ShellExecuteW 返回值 > 32 = 成功；否则是错误码（手册约定，open_url 同口径）。
    if result.0 as isize > 32 {
        let detail =
            format!("URI 已交给默认处理程序，但窗口采集无法解析目标进程（采集源未切换）：{uri}");
        tracing::info!("②c/B：{detail}");
        rejected_capture_report(&entry.id, detail, ses)
    } else {
        let detail = format!(
            "URI 打开失败（默认处理程序拒绝或不存在，码 {}）：{uri}",
            result.0 as isize
        );
        tracing::warn!("②c/B：{detail}");
        rejected_capture_report(&entry.id, detail, ses)
    }
}

/// B 预门（respond_capture_target 同步判定）：返回 Some(entry) = 本请求需要
/// 「spawn + 等窗」（异步路径）；None = 同步路径（desktop / 目录无此 id / 目录
/// 读取失败 / URI / 程序不可解析 / 已有可见窗口——都是毫秒级，execute 直接出
/// 最终回执）。目录/分词/解析/找窗与 execute 内重复一遍（毫秒级文件 IO + 枚举，
/// 换取指令循环不被长等待阻塞；两次判定间条目变化由 execute 重读目录兜底）。
#[cfg(windows)]
pub(super) fn launch_needed_entry(app_id: &str) -> Option<hermitix_core::AppEntry> {
    if app_id == hermitix_core::CAPTURE_TARGET_DESKTOP {
        return None;
    }
    let entry = hermitix_core::AppCatalog::list()
        .ok()?
        .into_iter()
        .find(|e| e.id == app_id)?;
    let command = entry.command.as_deref().unwrap_or(entry.exe_path.as_str());
    if uri_target(command).is_some() {
        return None; // URI：ShellExecute 毫秒级，同步路径。
    }
    let Some(program) = windows_tokenize(command)
        .first()
        .and_then(|p| resolve_program_path(p, entry.working_dir.as_deref()))
    else {
        return None; // 程序不可解析：同步拒收。
    };
    if crate::window_capture::find_window_for_exe(&program, entry.window_title_hint.as_deref())
        .is_some()
    {
        return None; // 已有可见窗口：同步附加。
    }
    Some(entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hermitix_core::HostCommandOutcome;

    /// B 分词（纯函数）：带参/引号包裹/反斜杠引号规则（CommandLineToArgvW 口径）/
    /// 相对名/空命令/空参数段。
    #[test]
    #[cfg(windows)]
    fn windows_tokenize_covers_args_quotes_and_backslashes() {
        assert_eq!(
            windows_tokenize(r"C:\Windows\System32\notepad.exe"),
            vec![r"C:\Windows\System32\notepad.exe"]
        );
        assert_eq!(windows_tokenize("notepad"), vec!["notepad"]);
        assert_eq!(
            windows_tokenize(r#""C:\Program Files\App\app.exe" --flag"#),
            vec![r"C:\Program Files\App\app.exe", "--flag"]
        );
        assert_eq!(
            windows_tokenize(r#"app.exe "two words" third"#),
            vec!["app.exe", "two words", "third"]
        );
        // 反斜杠+引号：偶数条 → 半数反斜杠 + 引号切换；奇数条 → 字面引号不切换。
        assert_eq!(windows_tokenize(r#"a\\"b"#), vec!["a\\b"]);
        assert_eq!(
            windows_tokenize(r#"app \"quoted\" x"#),
            vec!["app", "\"quoted\"", "x"]
        );
        assert!(windows_tokenize("   ").is_empty());
        assert_eq!(windows_tokenize(r#"app "" x"#), vec!["app", "", "x"]);
    }

    /// B URI 检测：scheme ≥2 字符 + `://` + 无空白；盘符路径/单字符 scheme 不算。
    #[test]
    #[cfg(windows)]
    fn uri_target_detects_schemes_not_drive_paths() {
        assert_eq!(
            uri_target("https://example.com"),
            Some("https://example.com")
        );
        assert_eq!(
            uri_target("steam://rungameid/123"),
            Some("steam://rungameid/123")
        );
        assert_eq!(uri_target("  file:///C:/x  "), Some("file:///C:/x"));
        assert_eq!(uri_target(r"C:\Windows\notepad.exe"), None);
        assert_eq!(
            uri_target("C://foo"),
            None,
            "盘符 = 单字符 scheme，不算 URI"
        );
        assert_eq!(
            uri_target("https://example.com a b"),
            None,
            "含空白不是单 URI"
        );
        assert_eq!(uri_target("notepad"), None);
    }

    /// B 程序解析：绝对路径原样 / working_dir 命中 / 无扩展名补 .exe /
    /// PATH 命中 / 不可解析 → None（拒收不盲等）。
    #[test]
    #[cfg(windows)]
    fn resolve_program_path_covers_absolute_workingdir_and_path() {
        let abs = r"C:\Windows\System32\notepad.exe";
        assert_eq!(resolve_program_path(abs, None).as_deref(), Some(abs));
        let dir = std::env::temp_dir().join(format!("hx_resolve_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("tool.exe"), b"").unwrap();
        let wd = dir.to_string_lossy().into_owned();
        assert!(
            resolve_program_path("tool", Some(&wd)).is_some(),
            "working_dir 命中 + 补 .exe"
        );
        assert!(resolve_program_path("tool.exe", Some(&wd)).is_some());
        assert!(
            resolve_program_path("cmd.exe", None).is_some(),
            "PATH 命中（System32 恒在 PATH）"
        );
        assert!(resolve_program_path("__hx_missing_xyz__.exe", None).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ②c/B：启动后进程即退 → Unsupported + SES + echo +「进程即退」文案。
    /// 复制 cmd.exe 为独占名（必无同名窗口；CREATE_NO_WINDOW 亦无窗口闪现），
    /// 预算显式传 3s（生产 = LAUNCH_WINDOW_TIMEOUT 10s）。
    #[test]
    #[cfg(windows)]
    fn launch_exits_immediately_rejected() {
        use crate::runtime::tests_iso::TestHome;
        let _home = TestHome::new();
        hermitix_core::AppCatalog::clear().unwrap();
        let entry =
            hermitix_core::AppCatalog::add("即退", "cmd.exe /c exit 0", None, None, None).unwrap();
        let dir = std::env::temp_dir().join(format!("hx_exit_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dst = dir.join("hx_instant_exit.exe");
        std::fs::copy(r"C:\Windows\System32\cmd.exe", &dst).unwrap();
        let report = launch_and_wait(
            &entry,
            &dst.to_string_lossy(),
            &["/c".to_string(), "exit".into(), "0".into()],
            std::time::Duration::from_secs(3),
        );
        assert_eq!(report.outcome, HostCommandOutcome::Unsupported);
        assert_eq!(
            report.code,
            hermitix_core::error_codes::generic(hermitix_core::error_codes::DOMAIN_SES)
        );
        assert!(
            report.detail.contains("进程即退"),
            "文案口径锁定：{}",
            report.detail
        );
        assert!(report.payload.is_some(), "拒收必须带 echo");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ②c/B：启动成功但超窗不见（独占名 exe 跑 3s ping，预算 1s）→
    /// Unsupported + SES + echo +「未见可见窗口」文案。
    #[test]
    #[cfg(windows)]
    fn launch_timeout_without_window_rejected() {
        use crate::runtime::tests_iso::TestHome;
        let _home = TestHome::new();
        hermitix_core::AppCatalog::clear().unwrap();
        let entry = hermitix_core::AppCatalog::add(
            "慢窗",
            "cmd.exe /c ping -n 4 127.0.0.1",
            None,
            None,
            None,
        )
        .unwrap();
        let dir = std::env::temp_dir().join(format!("hx_timeout_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dst = dir.join("hx_slow_window.exe");
        std::fs::copy(r"C:\Windows\System32\cmd.exe", &dst).unwrap();
        let report = launch_and_wait(
            &entry,
            &dst.to_string_lossy(),
            &[
                "/c".to_string(),
                "ping".into(),
                "-n".into(),
                "4".into(),
                "127.0.0.1".into(),
            ],
            std::time::Duration::from_secs(1),
        );
        assert_eq!(report.outcome, HostCommandOutcome::Unsupported);
        assert_eq!(
            report.code,
            hermitix_core::error_codes::generic(hermitix_core::error_codes::DOMAIN_SES)
        );
        assert!(
            report.detail.contains("未见可见窗口"),
            "文案口径锁定：{}",
            report.detail
        );
        assert!(report.payload.is_some(), "拒收必须带 echo");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
