//! 文件输出路径总闸（v0.3.2 用户裁决）。
//!
//! 硬性规则：**应用的任何落盘只允许出现在「应用自身目录」，严禁
//! %TEMP% / C:\Windows\Temp / 用户主目录（~/.config、%LOCALAPPDATA% 等）**。
//! 便携 zip 解压到哪，配置/日志/备份/暂存就落在那——卸载/拷贝/分发
//! 不留痕迹，C 盘零污染。
//!
//! 解析顺序：
//! 1. `HERMITIX_DATA_DIR` 显式覆盖（测试与高级用户逃生门）；
//! 2. 可执行文件所在目录（`current_exe()` 的父目录）；
//! 3. `current_exe()` 失败时退回当前工作目录。
//!
//! 目录不可写时 `ensure_dir` 返回 `None`，调用方按「不写盘」降级
//! （配置驻内存、日志静默、托盘图标走系统默认）——**绝不再回退到
//! C 盘临时目录**。

use std::path::PathBuf;

/// 数据根目录环境变量（覆盖默认「exe 所在目录」）。
pub const DATA_DIR_ENV: &str = "HERMITIX_DATA_DIR";

/// 应用数据根目录（不保证存在/可写；调用方按需 `ensure_dir`）。
pub fn app_data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os(DATA_DIR_ENV) {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 取 `应用根/子目录` 并确保存在；不可写返回 None（调用方降级不写盘）。
pub fn ensure_dir(sub: &str) -> Option<PathBuf> {
    let dir = app_data_dir().join(sub);
    match std::fs::create_dir_all(&dir) {
        Ok(()) => Some(dir),
        Err(_) => None, // 不可写：调用方降级不写盘（不引入 tracing，core 保持纯数据层）
    }
}

/// 临时文件根：`应用根/tmp/`（更新 staging / 托盘图标等短生命周期文件）。
pub fn tmp_dir() -> Option<PathBuf> {
    ensure_dir("tmp")
}

/// 日志目录：`应用根/logs/`。
pub fn logs_dir() -> Option<PathBuf> {
    ensure_dir("logs")
}

/// 更新备份根：`应用根/backup/`。
pub fn backup_dir() -> Option<PathBuf> {
    ensure_dir("backup")
}

/// 配置文件路径：`应用根/config.json`（不保证可写）。
pub fn config_path() -> PathBuf {
    app_data_dir().join("config.json")
}

/// 信任库路径：`应用根/trust.json`（不保证可写）。
pub fn trust_path() -> PathBuf {
    app_data_dir().join("trust.json")
}

/// 长期设备身份私钥路径：`应用根/identity.key`（v0.4.3 互信机制身份层）。
/// 32 字节原始 X25519 私钥，**明文落盘是已知风险**（防护等同信任库被读取
/// 即等价于设备被冒充；Phase 2 做 Windows DPAPI / Keychain 封装）。
/// 与 trust.json 同目录同权限策略，卸载/拷贝随应用目录一并消失。
pub fn identity_path() -> PathBuf {
    app_data_dir().join("identity.key")
}

/// 更新可追溯历史：`应用根/update-history.jsonl`。
pub fn history_path() -> PathBuf {
    app_data_dir().join("update-history.jsonl")
}

/// 显示拓扑快照路径：`应用根/topology-snapshot.json`（设计 §6.3）。
///
/// `auto_configure` 改拓扑前把「原始拓扑 + 原主屏」写在这里，
/// `vdd restore`（会话结束/用户手动）据此恢复。快照不存在 = 没改过，不恢复。
pub fn topology_snapshot_path() -> PathBuf {
    app_data_dir().join("topology-snapshot.json")
}
/// 旧版配置路径（v0.3.2 前：`~/.config/hermitix-twin/config.json`）——仅迁移只读。
pub fn legacy_config_path() -> PathBuf {
    legacy_home().join("config.json")
}

/// 旧版信任库路径（v0.3.2 前：`~/.config/hermitix-twin/trust.json`）——仅迁移只读。
pub fn legacy_trust_path() -> PathBuf {
    legacy_home().join("trust.json")
}

/// 旧版更新历史路径（v0.3.2 前：`%LOCALAPPDATA%/HermitixTwin/update-history.jsonl`）。
pub fn legacy_history_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|p| p.join("HermitixTwin").join("update-history.jsonl"))
}

fn legacy_home() -> PathBuf {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".config").join("hermitix-twin")
}

/// 系统盘判定（用户裁决 2026-12-03：部署后不允许有任何文件输出到 C 盘）。
/// Windows 按 `%SystemDrive%`（缺省 `C:`）前缀比对；其他平台恒 false——
/// 该红线是 Windows 部署治理规则，非跨平台语义。
pub fn on_system_drive(path: &std::path::Path) -> bool {
    #[cfg(windows)]
    {
        let drive = std::env::var_os("SystemDrive").unwrap_or_else(|| "C:".into());
        let prefix = drive.to_string_lossy().to_lowercase().replace('\\', "/");
        let s = path.to_string_lossy().to_lowercase().replace('\\', "/");
        s.starts_with(&format!("{prefix}/"))
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

/// 一次性迁移（v0.3.2 起）：把散落在 C 盘的旧文件**复制**进应用目录
/// （`copy` 而非 `move`——旧文件不删，是否清理由用户决定）。
/// 目标已存在时跳过；返回实际迁移的 (源, 目标) 列表，供启动日志播报。
pub fn migrate_legacy_files() -> Vec<(PathBuf, PathBuf)> {
    let mut migrated = Vec::new();
    let pairs: Vec<(PathBuf, PathBuf)> = [
        (legacy_config_path(), config_path()),
        (legacy_trust_path(), trust_path()),
    ]
    .into_iter()
    .chain(legacy_history_path().map(|from| (from, history_path())))
    .collect();
    for (from, to) in pairs {
        if !from.is_file() || to.exists() {
            continue;
        }
        if let Some(dir) = to.parent() {
            if std::fs::create_dir_all(dir).is_err() {
                continue;
            }
        }
        if std::fs::copy(&from, &to).is_ok() {
            migrated.push((from, to));
        }
    }
    migrated
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_dir_env_override_wins() {
        if let Some(dir) = std::env::var_os(DATA_DIR_ENV) {
            assert_eq!(app_data_dir(), PathBuf::from(dir));
        }
    }

    #[test]
    fn default_data_dir_is_not_user_profile() {
        // 未设环境变量时不得落在用户主目录/.config（C 盘治理红线）。
        if std::env::var_os(DATA_DIR_ENV).is_some() {
            return;
        }
        let dir = app_data_dir();
        let s = dir.to_string_lossy().to_lowercase().replace('\\', "/");
        assert!(!s.contains("/.config/"), "不得落在 ~/.config: {dir:?}");
        assert!(!s.contains("/appdata/"), "不得落在 AppData: {dir:?}");
        assert!(
            !s.contains("/windows/temp"),
            "不得落在 Windows Temp: {dir:?}"
        );
    }

    #[test]
    fn sub_paths_live_under_data_root() {
        let root = app_data_dir();
        for p in [config_path(), trust_path(), history_path(), identity_path()] {
            assert_eq!(p.parent(), Some(root.as_path()), "{p:?} 必须位于数据根下");
        }
    }

    #[test]
    fn legacy_paths_point_into_user_profile_only_for_migration() {
        // 迁移专用：旧路径必须在用户目录（证明它们已废弃，不被新代码使用）。
        let cfg = legacy_config_path().to_string_lossy().replace('\\', "/");
        assert!(cfg.contains("/.config/hermitix-twin/"), "{cfg}");
    }

    /// 系统盘判定（Windows）：C: 前缀为真，其他盘符/相对路径为假。
    #[cfg(windows)]
    #[test]
    fn on_system_drive_flags_windows_system_prefix() {
        assert!(on_system_drive(std::path::Path::new("C:\\Users\\x")));
        assert!(on_system_drive(std::path::Path::new("c:/program files/x")));
        assert!(!on_system_drive(std::path::Path::new("D:\\Hermitix Twin")));
        assert!(!on_system_drive(std::path::Path::new("relative/dir")));
    }
}
