//! 自动更新：版本清单拉取 / 语义化版本比较 / 制品下载 / SHA-256 校验。
//! 设计见《docs/研发实施/自动更新方案.md》——制品托管于公开 Gitee 仓库
//! `aspinacher/hermitix-twin`（release 附件直链匿名可拉，应用不携带任何凭据）。

use hermitix_core::{HermitixError, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::Path;
use std::time::Duration;

/// 清单固定来源：仓库 `dist/manifest.json`（git raw 302 后匿名可读，
/// ureq 默认跟随跳转；内容与 Release 附件中的 manifest 保持同步）。
pub const MANIFEST_URL: &str =
    "https://gitee.com/aspinacher/hermitix-twin/raw/master/dist/manifest.json";

/// 版本清单（schema = 1）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub schema: u32,
    pub latest: String,
    #[serde(default)]
    pub min_supported: String,
    #[serde(default)]
    pub channel: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub published_at: String,
    pub assets: Vec<Asset>,
}

/// 单个制品资产。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub size_bytes: u64,
}

impl Manifest {
    /// 拉取并解析清单；格式/字段非法时给出明确错误（调用方转 UI 文案）。
    pub fn fetch(url: &str) -> Result<Self> {
        let resp = ureq::get(url)
            .set("User-Agent", "hermitix-twin-updater")
            .call()
            .map_err(|e| HermitixError::Network(format!("拉取更新清单失败: {e}")))?;
        if resp.status() != 200 {
            return Err(HermitixError::Network(format!(
                "拉取更新清单失败：HTTP {}",
                resp.status()
            )));
        }
        let text = resp
            .into_string()
            .map_err(|e| HermitixError::Network(format!("读取更新清单失败: {e}")))?;
        Self::parse(&text)
    }

    /// 解析清单 JSON：schema 必须为 1，assets 非空。
    pub fn parse(text: &str) -> Result<Self> {
        let manifest: Self = serde_json::from_str(text)
            .map_err(|e| HermitixError::Protocol(format!("更新清单不是合法 JSON: {e}")))?;
        if manifest.schema != 1 {
            return Err(HermitixError::Protocol(format!(
                "不支持的更新清单 schema: {}",
                manifest.schema
            )));
        }
        if manifest.assets.is_empty() {
            return Err(HermitixError::Protocol("更新清单没有制品资产".into()));
        }
        if !is_semver(&manifest.latest) {
            return Err(HermitixError::Protocol(format!(
                "更新清单 latest 不是三段式版本号: {}",
                manifest.latest
            )));
        }
        Ok(manifest)
    }

    /// 首选资产：Windows 便携 zip（按名称匹配）。
    pub fn win64_asset(&self) -> Option<&Asset> {
        self.assets
            .iter()
            .find(|a| a.name.ends_with("-win64-portable.zip"))
    }

    /// 是否存在比当前版本更新的版本（语义化比较）。
    pub fn has_newer_than(&self, current: &str) -> bool {
        version_newer(&self.latest, current)
    }
}

/// 语义化版本比较：candidate 是否严格新于 current。
/// 逐段按数值比较（"0.10.0" > "0.9.0"）；任何一段非数字即视为不可比 → false。
pub fn version_newer(candidate: &str, current: &str) -> bool {
    let parse = |v: &str| -> Option<(u32, u32, u32)> {
        let mut parts = v.trim().trim_start_matches('v').splitn(4, '.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None; // 不允许第四段
        }
        Some((major, minor, patch))
    };
    match (parse(candidate), parse(current)) {
        (Some(c), Some(cur)) => c > cur,
        _ => false,
    }
}

fn is_semver(v: &str) -> bool {
    let mut parts = v.trim().trim_start_matches('v').split('.');
    parts.next().is_some_and(|s| s.parse::<u32>().is_ok())
        && parts.next().is_some_and(|s| s.parse::<u32>().is_ok())
        && parts.next().is_some_and(|s| s.parse::<u32>().is_ok())
        && parts.next().is_none()
}

/// 下载资产到目标路径；`on_progress(已下载字节, 总字节)` 供 UI 显示进度。
pub fn download_asset(
    asset: &Asset,
    dest: &Path,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<()> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| HermitixError::Config(format!("创建下载目录失败: {e}")))?;
    }
    let resp = ureq::get(&asset.url)
        .set("User-Agent", "hermitix-twin-updater")
        .call()
        .map_err(|e| HermitixError::Network(format!("下载 {} 失败: {e}", asset.name)))?;
    if resp.status() != 200 {
        return Err(HermitixError::Network(format!(
            "下载 {} 失败：HTTP {}",
            asset.name,
            resp.status()
        )));
    }
    let total = asset.size_bytes;
    let mut downloaded: u64 = 0;
    let mut reader = resp.into_reader();
    let mut file = std::fs::File::create(dest)
        .map_err(|e| HermitixError::Config(format!("创建 {} 失败: {e}", dest.display())))?;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| HermitixError::Network(format!("下载流中断: {e}")))?;
        if n == 0 {
            break;
        }
        std::io::Write::write_all(&mut file, &buf[..n])
            .map_err(|e| HermitixError::Config(format!("写入 {} 失败: {e}", dest.display())))?;
        downloaded += n as u64;
        on_progress(downloaded, total);
    }
    Ok(())
}

/// SHA-256 校验：文件内容与期望值（小写十六进制）一致才通过。
pub fn verify_asset(path: &Path, expected_sha256: &str) -> Result<()> {
    let mut file = std::fs::File::open(path)
        .map_err(|e| HermitixError::Config(format!("打开 {} 失败: {e}", path.display())))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| HermitixError::Config(format!("读取 {} 失败: {e}", path.display())))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual = hex_lower(&hasher.finalize());
    if actual != expected_sha256.trim().to_lowercase() {
        return Err(HermitixError::Protocol(format!(
            "SHA-256 校验失败：期望 {expected_sha256}，实际 {actual}（镜像被篡改或下载不完整，已拒绝更新）"
        )));
    }
    Ok(())
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// 更新状态机（与《自动更新机制详细设计》4.2 一致；UI 文案单点映射见 describe）。
#[derive(Debug, Clone, PartialEq)]
pub enum UpdatePhase {
    /// 未开始（未检查 / 已取消）。
    Idle,
    /// 正在检查清单。
    Checking,
    /// 已是最新版本。
    UpToDate,
    /// 发现新版本（latest 版本号）。
    NewAvailable { latest: String },
    /// 下载中（已接收字节 / 总字节；总量为 0 表示清单未给 size）。
    Downloading { recv: u64, total: u64 },
    /// 下载完成，正在做 SHA-256 校验。
    Verifying,
    /// 已下载并校验通过，暂存就绪（等 U3 的退出-替换-重启应用）。
    Staged { latest: String },
    /// 失败（中文原因，直接展示给用户）。
    Failed { reason: String },
}

impl UpdatePhase {
    /// 状态 → 用户可见文案（单一映射点，设置页状态标签与主窗口提示同源）。
    pub fn describe(&self) -> String {
        match self {
            UpdatePhase::Idle => "尚未检查更新".into(),
            UpdatePhase::Checking => "正在检查更新…".into(),
            UpdatePhase::UpToDate => {
                format!("已是最新版本 v{}", env!("CARGO_PKG_VERSION"))
            }
            UpdatePhase::NewAvailable { latest } => {
                format!("发现新版本 v{latest}（当前 v{}）", env!("CARGO_PKG_VERSION"))
            }
            UpdatePhase::Downloading { recv, total } => {
                if *total > 0 {
                    let pct = (recv * 100 / total).min(100);
                    format!("下载中 {pct}%（{:.1}/{:.1} MB）", *recv as f64 / 1048576.0, *total as f64 / 1048576.0)
                } else {
                    format!("下载中 {:.1} MB", *recv as f64 / 1048576.0)
                }
            }
            UpdatePhase::Verifying => "正在校验完整性…".into(),
            UpdatePhase::Staged { latest } => {
                format!("v{latest} 已下载并通过校验，暂存就绪")
            }
            UpdatePhase::Failed { reason } => format!("更新失败：{reason}"),
        }
    }
}

/// 当前 Unix 秒（上次检查时间戳 / 周期到期判定共用）。
pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 周期到期判定：interval_hours = 0 表示仅手动；last = 0 表示从未检查（视为到期）。
/// 用秒数差值判定，不受跨天/时区影响（设计 D10）。
pub fn due_for_check(last: u64, interval_hours: u32, now: u64) -> bool {
    if interval_hours == 0 {
        return false;
    }
    let elapsed = now.saturating_sub(last);
    elapsed >= interval_hours as u64 * 3600
}

/// 执行一次检查：拉清单 → 比较版本 → 结构化状态。
/// 网络/协议/清单解析失败统一为 Failed{中文原因}（UI 不再需要分辨错误类型）。
pub fn check_update(current: &str) -> UpdatePhase {
    match Manifest::fetch(MANIFEST_URL) {
        Ok(manifest) => {
            if manifest.has_newer_than(current) {
                UpdatePhase::NewAvailable { latest: manifest.latest.clone() }
            } else {
                UpdatePhase::UpToDate
            }
        }
        Err(e) => UpdatePhase::Failed { reason: e.to_string() },
    }
}

/// 下载 + 校验全链路：zip 落 `%TEMP%/hermitix-update/`，SHA-256 通过后解压到 staging/。
/// `on_phase` 用于把 Downloading / Verifying / Staged / Failed 送回 UI。
pub fn download_and_verify(
    asset: &Asset,
    on_phase: &mut dyn FnMut(UpdatePhase),
) -> Result<std::path::PathBuf> {
    let dest = download_dir().join(&asset.name);
    let mut last_emit = std::time::Instant::now();
    on_phase(UpdatePhase::Downloading { recv: 0, total: asset.size_bytes });
    download_asset(asset, &dest, |recv, total| {
        // 节流：每 250ms 或完成时回一次，避免 UI 被刷爆。
        if last_emit.elapsed() >= Duration::from_millis(250) || recv >= total {
            last_emit = std::time::Instant::now();
            on_phase(UpdatePhase::Downloading { recv, total });
        }
    })?;
    on_phase(UpdatePhase::Verifying);
    verify_asset(&dest, &asset.sha256)?;
    let staging = download_dir().join("staging");
    if staging.exists() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    extract_zip(&dest, &staging)?;
    on_phase(UpdatePhase::Staged { latest: latest_of(&asset.name) });
    Ok(staging)
}

/// 从制品名解出版本号（`hermitix-twin-v0.3.0-win64-portable.zip` → `0.3.0`）。
fn latest_of(name: &str) -> String {
    name.split('-')
        .find_map(|part| part.strip_prefix('v'))
        .unwrap_or("unknown")
        .to_string()
}

/// 更新工作目录：`%TEMP%/hermitix-update/`（设计 5.4）。
pub fn download_dir() -> std::path::PathBuf {
    std::env::temp_dir().join("hermitix-update")
}

/// 解压 zip 到目标目录（zip crate，deflate 即发布包实际压缩方式）。
fn extract_zip(zip_path: &std::path::Path, dest: &std::path::Path) -> Result<()> {
    use hermitix_core::HermitixError;
    let file = std::fs::File::open(zip_path)
        .map_err(|e| HermitixError::Config(format!("读取 {} 失败: {e}", zip_path.display())))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| HermitixError::Protocol(format!("打开 zip 失败: {e}")))?;
    archive
        .extract(dest)
        .map_err(|e| HermitixError::Config(format!("解压到 {} 失败: {e}", dest.display())))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_comparison_is_numeric_not_lexicographic() {
        assert!(version_newer("0.2.8", "0.2.7"));
        assert!(version_newer("0.3.0", "0.2.99"));
        assert!(!version_newer("0.2.7", "0.2.7"));
        assert!(!version_newer("0.2.6", "0.2.7"));
        // 关键用例：字符串比较会把 0.10.0 判为旧于 0.9.0。
        assert!(version_newer("0.10.0", "0.9.0"));
        assert!(version_newer("1.0.0", "0.99.99"));
        // v 前缀容错（tag 命名）。
        assert!(version_newer("v1.2.3", "1.2.2"));
    }

    #[test]
    fn malformed_versions_are_not_comparable() {
        for bad in ["", "1", "1.2", "1.2.3.4", "x.y.z", "1..2", "1.2.x"] {
            assert!(
                !version_newer(bad, "1.0.0"),
                "非法 candidate 不应判为更新: {bad}"
            );
            assert!(
                !version_newer("1.0.0", bad),
                "非法 current 不应触发更新: {bad}"
            );
        }
    }

    #[test]
    fn manifest_parse_accepts_repo_layout() {
        // 与仓库 dist/manifest.json 同构（含新增 channel 字段）。
        let manifest = Manifest::parse(
            r#"{
                "schema": 1,
                "latest": "0.2.8",
                "min_supported": "0.2.7",
                "channel": "stable",
                "notes": "测试",
                "assets": [{
                    "name": "hermitix-twin-v0.2.8-win64-portable.zip",
                    "url": "https://gitee.com/aspinacher/hermitix-twin/releases/download/v0.2.8/hermitix-twin-v0.2.8-win64-portable.zip",
                    "sha256": "abc123",
                    "size_bytes": 14910705
                }]
            }"#,
        )
        .unwrap();
        assert!(manifest.has_newer_than("0.2.7"));
        assert!(!manifest.has_newer_than("0.2.8"));
        let asset = manifest.win64_asset().unwrap();
        assert_eq!(asset.sha256, "abc123");
    }

    #[test]
    fn manifest_parse_rejects_bad_shape() {
        assert!(Manifest::parse("{}").is_err(), "缺 assets/latest 必须拒绝");
        assert!(Manifest::parse(r#"{"schema":2,"latest":"1.0.0","assets":[]}"#).is_err());
        assert!(
            Manifest::parse(r#"{"schema":1,"latest":"1.0","assets":[{"name":"a","url":"u","sha256":"s"}]}"#)
                .is_err(),
            "latest 非三段式必须拒绝"
        );
    }

    #[test]
    fn sha256_verify_rejects_mismatch() {
        let dir = std::env::temp_dir().join("hermitix-update-test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("probe.bin");
        std::fs::write(&path, b"hermitix-twin-update-probe").unwrap();
        // 已知内容哈希（sha256("hermitix-twin-update-probe")）。
        let expected = {
            use sha2::{Digest, Sha256};
            let mut h = Sha256::new();
            h.update(b"hermitix-twin-update-probe");
            h.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>()
        };
        verify_asset(&path, &expected).expect("正确哈希必须通过");
        assert!(verify_asset(&path, &expected.to_uppercase()).is_ok(), "大小写应容错");
        let err = verify_asset(&path, &"0".repeat(64)).unwrap_err();
        assert!(err.to_string().contains("SHA-256 校验失败"), "错误必须指明校验失败: {err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 网络冒烟（手动跑，CI 不依赖 Gitee 可用性）：
    /// `cargo test -p hermitix-twin updater::tests::live_fetch -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_fetch_manifest_from_gitee() {
        let manifest = Manifest::fetch(MANIFEST_URL).expect("拉取仓库清单");
        println!(
            "清单 latest={} assets={:?}",
            manifest.latest,
            manifest.assets.iter().map(|a| a.name.clone()).collect::<Vec<_>>()
        );
        assert!(is_semver(&manifest.latest));
        assert!(manifest.win64_asset().is_some());
    }

    #[test]
    fn phase_describe_maps_every_state_to_user_text() {
        assert!(UpdatePhase::Checking.describe().contains("正在检查"));
        assert!(UpdatePhase::UpToDate.describe().contains("已是最新版本"));
        assert!(UpdatePhase::NewAvailable { latest: "0.3.0".into() }
            .describe()
            .contains("发现新版本 v0.3.0"));
        assert!(
            UpdatePhase::Downloading { recv: 5_242_880, total: 10_485_760 }
                .describe()
                .contains("下载中 50%")
        );
        assert!(UpdatePhase::Verifying.describe().contains("校验"));
        assert!(UpdatePhase::Staged { latest: "0.3.0".into() }
            .describe()
            .contains("暂存就绪"));
        let failed = UpdatePhase::Failed { reason: "网络不可达".into() };
        assert!(failed.describe().starts_with("更新失败：网络不可达"));
    }

    #[test]
    fn due_for_check_respects_interval_and_never_checked() {
        let now = 1_700_000_000;
        // 0 = 仅手动：任何情况都不自动查。
        assert!(!due_for_check(0, 0, now));
        assert!(!due_for_check(now - 999_999, 0, now));
        // 从未检查（last=0）视为到期。
        assert!(due_for_check(0, 24, now));
        // 24h 周期：23h59m 不到期，正好 24h 到期。
        assert!(!due_for_check(now - 24 * 3600 + 60, 24, now));
        assert!(due_for_check(now - 24 * 3600, 24, now));
        // 时钟回拨（last 在未来）不会误判为到期。
        assert!(!due_for_check(now + 3600, 1, now));
    }

    #[test]
    fn latest_of_extracts_version_from_asset_name() {
        assert_eq!(
            latest_of("hermitix-twin-v0.3.0-win64-portable.zip"),
            "0.3.0"
        );
        assert_eq!(latest_of("hermitix-twin-v1.2.3-win64-portable.zip"), "1.2.3");
    }
}