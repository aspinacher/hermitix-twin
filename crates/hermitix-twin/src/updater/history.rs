use super::*;
use crate::{tr, trf};

/// helper bat 全部落在应用自身目录，且与安装目录天然同分区，替换零跨卷代价）。
pub fn download_dir() -> std::path::PathBuf {
    app_data_dir().join("tmp")
}

/// 解压 zip 到目标目录（zip crate，deflate 即发布包实际压缩方式）。
///
pub(crate) fn extract_zip(zip_path: &std::path::Path, dest: &std::path::Path) -> Result<()> {
    use hermitix_core::HermitixError;
    use std::io::Read as _;

    let file = std::fs::File::open(zip_path).map_err(|e| {
        HermitixError::Config(trf!(
            "uph.read_fail",
            &[
                ("p", &(zip_path.display()).to_string()),
                ("e", &e.to_string())
            ]
        ))
    })?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| {
        HermitixError::Protocol(trf!("uph.open_zip_fail", &[("e", &e.to_string())]))
    })?;
    std::fs::create_dir_all(dest).map_err(|e| {
        HermitixError::Config(trf!(
            "uph.create_fail",
            &[("p", &(dest.display()).to_string()), ("e", &e.to_string())]
        ))
    })?;

    let canon = dest.canonicalize().map_err(|e| {
        HermitixError::Config(trf!(
            "uph.normalize_fail",
            &[("p", &(dest.display()).to_string()), ("e", &e.to_string())]
        ))
    })?;
    let mut skipped: Vec<String> = Vec::new();

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| {
            HermitixError::Protocol(trf!(
                "uph.read_entry_fail",
                &[("i", &i.to_string()), ("e", &e.to_string())]
            ))
        })?;
        let raw_name = entry.name().to_string();
        if entry.is_symlink() {
            skipped.push(trf!("uph.skipped_symlink", &[("n", &raw_name)]));
            continue;
        }
        let Some(rel) = entry.enclosed_name() else {
            skipped.push(trf!("uph.skipped_untrusted", &[("n", &raw_name)]));
            continue;
        };
        let out = canon.join(rel);
        if !out.starts_with(&canon) {
            skipped.push(trf!("uph.skipped_escape", &[("n", &raw_name)]));
            continue;
        }
        if entry.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| {
                HermitixError::Config(trf!(
                    "uph.mk_dir_fail",
                    &[("p", &(out.display()).to_string()), ("e", &e.to_string())]
                ))
            })?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                HermitixError::Config(trf!(
                    "uph.mk_parent_fail",
                    &[
                        ("p", &(parent.display()).to_string()),
                        ("e", &e.to_string())
                    ]
                ))
            })?;
        }
        let mut buf = Vec::with_capacity(entry.size() as usize);
        entry.read_to_end(&mut buf).map_err(|e| {
            HermitixError::Config(trf!(
                "uph.read_entry_content_fail",
                &[("n", &raw_name), ("e", &e.to_string())]
            ))
        })?;
        std::fs::write(&out, &buf).map_err(|e| {
            HermitixError::Config(trf!(
                "uph.write_fail",
                &[("p", &(out.display()).to_string()), ("e", &e.to_string())]
            ))
        })?;
    }

    if !skipped.is_empty() {
        return Err(HermitixError::Protocol(trf!(
            "uph.zip_untrusted",
            &[
                ("n", &skipped.len().to_string()),
                ("list", &skipped.join("; "))
            ]
        )));
    }
    flatten_single_root(dest)?;
    Ok(())
}

/// 若暂存目录只有一个子目录（发布 zip 根目录带版本名，如 `hermitix-twin-0.1.0-win64/`），
/// 把该子目录的内容提升为暂存根——否则 helper 的 robocopy 只会多复制一层目录、换不掉 exe。
pub(crate) fn flatten_single_root(staging: &std::path::Path) -> Result<()> {
    use hermitix_core::HermitixError;
    let entries: Vec<_> = std::fs::read_dir(staging)
        .map_err(|e| {
            HermitixError::Config(trf!("uph.read_staging_fail", &[("e", &e.to_string())]))
        })?
        .filter_map(|entry| entry.ok())
        .collect();
    if entries.len() != 1 {
        return Ok(());
    }
    let only = entries[0].path();
    if !only.is_dir() {
        return Ok(());
    }
    // 先把唯一子目录移出暂存区，再清掉暂存区、移回并改名（ Windows 上 rename 不能父子互换）。
    let lifted = staging.with_extension("lift-tmp");
    let _ = std::fs::remove_dir_all(&lifted);
    std::fs::rename(&only, &lifted)
        .map_err(|e| HermitixError::Config(trf!("uph.promote_fail", &[("e", &e.to_string())])))?;
    std::fs::remove_dir_all(staging)
        .map_err(|e| HermitixError::Config(trf!("uph.cleanup_fail", &[("e", &e.to_string())])))?;
    std::fs::rename(&lifted, staging)
        .map_err(|e| HermitixError::Config(trf!("uph.backfill_fail", &[("e", &e.to_string())])))?;
    log_event("info", "暂存 zip 根目录为单层版本目录，已提升为暂存根");
    Ok(())
}

// ================================================================ U3：应用与回滚

/// 可执行文件名（helper 等待退出/ relaunch 的目标）。
pub const EXE_NAME: &str = "hermitix-twin.exe";

/// 应用数据根目录：应用自身目录（exe 所在目录；`HERMITIX_DATA_DIR` 可覆盖）。
pub fn app_data_dir() -> std::path::PathBuf {
    hermitix_core::paths::app_data_dir()
}

/// 备份根目录：`应用根/backup/v{版本}/`（设计 5.4）。
pub fn backup_root() -> std::path::PathBuf {
    app_data_dir().join("backup")
}

/// 日志目录：`应用根/logs/`（滚动日志 + helper 事件文件）。
pub fn logs_dir() -> std::path::PathBuf {
    app_data_dir().join("logs")
}

pub fn history_path() -> std::path::PathBuf {
    hermitix_core::paths::history_path()
}

/// helper 事件文件：bat 侧只追加 `stage=<s> result=<r> ver=<v>` 纯文本行，
/// 由 Rust 下次启动解析成 update-history.jsonl（JSON 组装只留在 Rust 侧）。
pub(crate) fn events_path() -> std::path::PathBuf {
    logs_dir().join("update-events.log")
}

pub(crate) const LOG_MAX_BYTES: u64 = 1024 * 1024;
pub(crate) const LOG_KEEP: usize = 3;

/// 滚动文件日志（update.log）。一行一笔：`[unix秒] level 消息`。
pub fn log_event(level: &str, message: &str) {
    let path = logs_dir().join("updater.log");
    let _ = std::fs::create_dir_all(logs_dir());
    if should_rotate(std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0)) {
        rotate_logs(&path);
    }
    let line = format!("[{}] {level} {message}\n", unix_now());
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        use std::io::Write;
        let _ = file.write_all(line.as_bytes());
    }
}

pub(crate) fn should_rotate(size: u64) -> bool {
    size >= LOG_MAX_BYTES
}

pub(crate) fn rotate_logs(path: &std::path::Path) {
    // updater.3.log 删旧，.2→.3、.1→.2、当前→.1（保留 LOG_KEEP 个）。
    for i in (1..LOG_KEEP).rev() {
        let from = path.with_extension(format!("{i}.log"));
        let to = path.with_extension(format!("{}.log", i + 1));
        if from.exists() {
            let _ = std::fs::rename(&from, &to);
        }
    }
    let first = path.with_extension("1.log");
    if path.exists() {
        let _ = std::fs::rename(path, &first);
    }
}

pub fn history_line(ts: u64, from: &str, to: &str, stage: &str, result: &str) -> String {
    format!(
        "{{\"ts\":{ts},\"from\":\"{from}\",\"to\":\"{to}\",\"stage\":\"{stage}\",\"result\":\"{result}\"}}"
    )
}

/// 解析 helper 事件行：`stage=backup result=ok ver=0.3.0` → (stage, result, ver)。
/// 容忍 comment/空行；无法识别返回 None。
pub fn parse_event_line(line: &str) -> Option<(String, String, String)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with("REM") || line.starts_with('#') {
        return None;
    }
    let mut stage = None;
    let mut result = None;
    let mut ver = String::new();
    for field in line.split_whitespace() {
        if let Some(v) = field.strip_prefix("stage=") {
            stage = Some(v.to_string());
        } else if let Some(v) = field.strip_prefix("result=") {
            result = Some(v.to_string());
        } else if let Some(v) = field.strip_prefix("ver=") {
            ver = v.to_string();
        }
    }
    match (stage, result) {
        (Some(s), Some(r)) => Some((s, r, ver)),
        _ => None,
    }
}

/// helper 事件 → update-history.jsonl 归并（下次启动调用一次）。
/// 返回给人看的一句结论（有 replace 成功 / 回滚发生时有值，否则 None）。
pub fn reconcile_history(current: &str) -> Option<String> {
    let path = events_path();
    let text = std::fs::read_to_string(&path).ok()?;
    let entries: Vec<_> = text
        .lines()
        .filter_map(parse_event_line)
        .filter(|(stage, _, _)| stage != "begin")
        .collect();
    if entries.is_empty() {
        let _ = std::fs::remove_file(&path);
        return None;
    }
    let previous = last_successful_target().unwrap_or_else(|| "unknown".into());
    let summary = summarize_events(&entries, current);
    {
        use std::io::Write;
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(history_path())
        {
            for (stage, result, ver) in &entries {
                let to = if ver.is_empty() { current } else { ver };
                let _ = writeln!(
                    file,
                    "{}",
                    history_line(unix_now(), &previous, to, stage, result)
                );
            }
        }
    }
    let _ = std::fs::remove_file(&path);
    summary
}

/// 从 update-history.jsonl 反查最后一次成功 replace 的 to 版本（作为下次的 from）。
pub(crate) fn last_successful_target() -> Option<String> {
    let text = std::fs::read_to_string(history_path()).ok()?;
    text.lines()
        .filter(|l| l.contains("\"stage\":\"replace\"") && l.contains("\"result\":\"ok\""))
        .filter_map(|l| {
            let start = l.find("\"to\":\"")? + "\"to\":\"".len();
            let rest = &l[start..];
            Some(rest[..rest.find('"')?].to_string())
        })
        .next_back()
}

pub(crate) fn summarize_events(
    entries: &[(String, String, String)],
    current: &str,
) -> Option<String> {
    let replace = entries.iter().find(|(s, _, _)| s == "replace")?;
    match replace.1.as_str() {
        "ok" => Some(trf!("upd.last_ok", &[("v", current)])),
        "failed" => {
            let rolled = entries.iter().any(|(s, r, _)| s == "rollback" && r == "ok");
            Some(if rolled {
                tr!("upd.last_rolled_back")
            } else {
                tr!("upd.last_rollback_failed")
            })
        }
        _ => None,
    }
}

/// 备份目录按版本排序后应删除的名单（保留最新 keep 个；纯函数便于测试）。
pub fn select_backups_to_prune(keep: usize, versions: &[String]) -> Vec<String> {
    let mut sorted: Vec<String> = versions.to_vec();
    sorted.sort_by(|a, b| {
        // semver 数值比较，不可比时按字符串保底。
        if version_newer(a, b) {
            std::cmp::Ordering::Less
        } else if version_newer(b, a) {
            std::cmp::Ordering::Greater
        } else {
            a.cmp(b)
        }
    });
    sorted.into_iter().skip(keep).collect()
}

/// 清理过期备份目录，只保留最新 `keep` 个（设计 5.4）。
pub fn prune_backups(keep: usize) -> Vec<String> {
    let root = backup_root();
    let Ok(read) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let versions: Vec<String> = read
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter_map(|name| name.strip_prefix('v').map(|v| v.to_string()))
        .collect();
    let mut removed = Vec::new();
    for version in select_backups_to_prune(keep, &versions) {
        let dir = root.join(format!("v{version}"));
        if std::fs::remove_dir_all(&dir).is_ok() {
            removed.push(version);
        }
    }
    removed
}

pub fn prune_staging() {
    let dir = download_dir().join("staging");
    if dir.exists() {
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// 应用更新：写 helper 批处理 → 以分离进程拉起（应用随后主动退出，helper 接管替换）。
/// 全程在此函数内完成落盘与拉起，UI 只负责拿到 Ok 后退出程序。
pub fn apply_update(staging: &std::path::Path, current_version: &str) -> Result<()> {
    use hermitix_core::HermitixError;
    let exe_in_staging = staging.join(EXE_NAME);
    if !exe_in_staging.exists() {
        return Err(HermitixError::Protocol(trf!(
            "uph.staging_no_exe",
            &[("exe", EXE_NAME), ("dir", &staging.display().to_string())]
        )));
    }
    let install_dir = std::env::current_exe()
        .map_err(|e| HermitixError::Config(trf!("uph.locate_exe_fail", &[("e", &e.to_string())])))?
        .parent()
        .ok_or_else(|| HermitixError::Config(tr!("uph.no_parent_dir")))?
        .to_path_buf();
    let _ = std::fs::create_dir_all(logs_dir());
    let bat = download_dir().join("update.bat");
    std::fs::write(&bat, render_update_bat()).map_err(|e| {
        HermitixError::Config(trf!("uph.write_helper_fail", &[("e", &e.to_string())]))
    })?;

    log_event(
        "info",
        &format!(
            "apply spawned: staging={} install={} ver={}",
            staging.display(),
            install_dir.display(),
            current_version
        ),
    );
    let events = events_path();
    let mut command = std::process::Command::new(&bat);
    command.args([
        staging.to_string_lossy().to_string(),
        install_dir.to_string_lossy().to_string(),
        backup_root().to_string_lossy().to_string(),
        EXE_NAME.to_string(),
        current_version.to_string(),
        events.to_string_lossy().to_string(),
    ]);
    // 无窗口分离进程：helper 必须在应用退出后继续存活。
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command.spawn().map_err(|e| {
        HermitixError::Config(trf!("uph.spawn_helper_fail", &[("e", &e.to_string())]))
    })?;
    Ok(())
}

/// 用户数据与程序同处 exe 应用根目录：`config.json`（配置）/`trust.json`（互信）/
/// `tmp/`（下载与暂存）。早期 helper 的替换步骤用 robocopy `/MIR` 镜像，
/// 会把 staging 里不存在的这些文件一并**删除**——直接摧毁用户数据与配置，
/// 正是「更新过程中保留用户数据和配置」要修的头号缺陷。目录名进 robocopy
/// `/XD`、文件名进 `/XF`，末位注入 [`UPDATE_BAT_TEMPLATE`] 的占位符。
pub const USER_DATA_DIRS: &str = "backup logs tmp locales";
pub const USER_DATA_FILES: &str = "config.json trust.json identity.key";

/// 更新助手（U3 核心）模板：等待旧进程退出 → 整目录备份 → **无镜像**覆盖替换 →
/// 失败回滚 → 重启。参数：%~1 暂存目录 %~2 安装目录 %~3 备份根 %~4 exe 名
/// %~5 版本 %~6 事件文件。只依赖 Windows 内置命令（robocopy/ping/tasklist/start），
/// 结果以 `stage=.. result=..` 追加到事件文件，由 Rust 下次启动归并进
/// update-history.jsonl。`__USER_DATA_DIRS__` / `__USER_DATA_FILES__` 为
/// 注入占位符（见 [`render_update_bat`]）——用户数据名单只保留 Rust 单一数据源。
pub(crate) const UPDATE_BAT_TEMPLATE: &str = r#"@echo off
setlocal EnableExtensions
set "STAGING=%~1"
set "INSTALL=%~2"
set "BACKUPS=%~3"
set "EXE=%~4"
set "VER=%~5"
set "EVENTS=%~6"
set "BK=%BACKUPS%\v%VER%"

echo stage=begin result=ok ver=%VER%>>"%EVENTS%"

REM ---- 等待旧进程退出（helper 由应用退出前拉起；最多 90 秒）----
set /a WAITED=0
:waitloop
tasklist /NH /FI "IMAGENAME eq %EXE%" 2>nul | find /I "%EXE%" >nul
if errorlevel 1 goto exited
ping -n 2 127.0.0.1 >nul
set /a WAITED+=1
if %WAITED% GEQ 90 goto exited
goto waitloop
:exited

REM ---- 1) 整目录备份（robocopy /MIR 保留旧版程序文件快照）----
REM v0.7.1 修复「备份目录大量嵌套」：backup/logs/tmp 与用户数据文件本就在
REM INSTALL 内，旧备份不加排除 = 每次更新把上次的备份目录整体吞进新备份
REM （backup/v新/backup/v旧/backup/... 递归嵌套）。排除后只备份程序文件。
if exist "%BK%" rmdir /S /Q "%BK%"
robocopy "%INSTALL%" "%BK%" /MIR /XD __USER_DATA_DIRS__ /XF __USER_DATA_FILES__ /R:1 /W:1 /NFL /NDL /NJH /NJS /NC /NS /NP >nul
if errorlevel 8 goto backup_failed
echo stage=backup result=ok ver=%VER%>>"%EVENTS%"
goto replace

:backup_failed
echo stage=backup result=failed ver=%VER%>>"%EVENTS%"
echo stage=replace result=skipped ver=%VER%>>"%EVENTS%"
goto relaunch

REM ---- 2) 覆盖替换（staging -> install）----
REM 严禁无排除的 /MIR：用户数据（config.json/trust.json/identity.key/logs/
REM backup/tmp）与程序同目录，镜像会把 staging 中不存在的用户文件全部删除
REM （v0.5.0 修复）。v0.7.1：/E 改回 /MIR + 同排除表——/E 不删除旧版残留
REM 文件（旧 dll/旧组件留存），与新 exe 混装正是「更新后行为不对/不生效」
REM 的残留形态；/MIR + 排除 = 程序文件干净替换、用户数据绝不触碰。
:replace
robocopy "%STAGING%" "%INSTALL%" /MIR /XD __USER_DATA_DIRS__ /XF __USER_DATA_FILES__ /R:1 /W:1 /NFL /NDL /NJH /NJS /NC /NS /NP >nul
if errorlevel 8 goto replace_failed
echo stage=replace result=ok ver=%VER%>>"%EVENTS%"
goto relaunch

REM ---- 3) 替换失败：从备份回滚程序文件（镜像恢复 + 同样排除用户数据，
REM           不删除用户数据、不用旧快照覆盖用户数据）----
:replace_failed
echo stage=replace result=failed ver=%VER%>>"%EVENTS%"
robocopy "%BK%" "%INSTALL%" /MIR /XD __USER_DATA_DIRS__ /XF __USER_DATA_FILES__ /R:1 /W:1 /NFL /NDL /NJH /NJS /NC /NS /NP >nul
if errorlevel 8 (echo stage=rollback result=failed ver=%VER%>>"%EVENTS%") else (echo stage=rollback result=ok ver=%VER%>>"%EVENTS%")

REM ---- 4) 重启新版本（无论成败：失败时重启回滚后的旧版）----
:relaunch
REM /D 明确新进程工作目录：helper 的 cwd 继承自应用退出前的任意目录
REM （终端/快捷方式差异），显式落到安装目录避免旧 cwd 失效/污染路径解析。
start "" /D "%INSTALL%" "%INSTALL%\%EXE%"
echo stage=relaunch result=ok ver=%VER%>>"%EVENTS%"
endlocal
exit /b 0
"#;

/// 渲染最终 helper 脚本：把用户数据名单从 Rust 常量注入占位符（单一数据源，
/// 测试与生产走同一条路径）。占位符必须全部清零（debug 断言兜底）。
/// **必须归一化为 CRLF 行尾**：Rust 模板是 LF-only，而 cmd.exe 对 LF-only
/// 全部静默丢失，只打印碎片命令错误）——写盘前统一 `\n` → `\r\n`。
pub fn render_update_bat() -> String {
    let bat = UPDATE_BAT_TEMPLATE
        .replace("__USER_DATA_DIRS__", USER_DATA_DIRS)
        .replace("__USER_DATA_FILES__", USER_DATA_FILES);
    debug_assert!(
        !bat.contains("__USER_DATA"),
        "helper 占位符必须全部注入（用户数据名单单一数据源被破坏）"
    );
    // 模板恒为 LF-only；先消去可能已有的 CR 再统一补 CR，避免双 CR。
    bat.replace("\r\n", "\n").replace('\n', "\r\n")
}
