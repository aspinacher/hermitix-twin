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
    "https://gitee.com/aspinacher/hermitix-twin/raw/main/dist/manifest.json";

/// 发布页（404 时的可操作指引出口：手动下载/查看附件是否上传）。
pub const RELEASES_PAGE_URL: &str = "https://gitee.com/aspinacher/hermitix-twin/releases";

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
        let resp = http_agent()
            .get(url)
            .set("User-Agent", "hermitix-twin-updater")
            .call()
            .map_err(|e| HermitixError::Network(describe_request_failure("拉取更新清单", e)))?;
        if resp.status() != 200 {
            return Err(HermitixError::Network(describe_http_failure(
                "拉取更新清单", resp.status(),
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
    let resp = http_agent()
        .get(&asset.url)
        .set("User-Agent", "hermitix-twin-updater")
        .call()
        .map_err(|e| {
            HermitixError::Network(describe_request_failure(
                &format!("下载 {}", asset.name),
                e,
            ))
        })?;
    if resp.status() != 200 {
        return Err(HermitixError::Network(describe_http_failure(
            &format!("下载 {}", asset.name),
            resp.status(),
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

/// HTTP 非 200 的单一中文映射点（纯函数，单测覆盖）。
///
/// v0.3.5 排障实录：清单 URL 200 正常但制品直链 404——原因是 manifest 的
/// `assets[].url` 指向 Gitee **Release 附件**，而该 Release 从未创建
/// （附件上传一直缺 `GITEE_TOKEN`），`releases/download/<tag>/<name>` 对
/// 未创建的 Release 一律返回 404。旧文案只报「HTTP 404」，用户无法判断
/// 是网络抖动还是制品缺失、更无处手动下载；本函数把 404/403/5xx 各自
/// 映射为「带下一步动作」的可读原因，并附发布页链接。
pub fn describe_http_failure(what: &str, status: u16) -> String {
    match status {
        404 => format!(
            "{what}失败：远端资源不存在（HTTP 404）。若为下载制品，多为该版本的 Gitee Release 尚未创建或附件未上传—— \
             可打开发布页 {RELEASES_PAGE_URL} 手动下载，或稍后重试"
        ),
        403 => format!(
            "{what}失败：访问被拒绝（HTTP 403）。若为下载制品，多为 Gitee 匿名下载限额/风控——请稍后重试或改从发布页下载"
        ),
        429 => format!("{what}失败：请求过于频繁（HTTP 429），请稍后重试"),
        s if (500..600).contains(&s) => format!("{what}失败：Gitee 服务端错误（HTTP {s}），请稍后重试"),
        s => format!("{what}失败：HTTP {s}"),
    }
}

/// 下载前预检：HEAD 式探测资产直链是否可拉（Gitee Release 未创建 = 404）。
/// 复用 GET 但不读 Body（ureq 连接即关），只取状态码；失败即返回可读原因。
pub fn probe_asset(asset: &Asset) -> Result<()> {
    let resp = http_agent()
        .get(&asset.url)
        .set("User-Agent", "hermitix-twin-updater")
        .call()
        .map_err(|e| {
            HermitixError::Network(describe_request_failure(
                &format!("预检 {}", asset.name),
                e,
            ))
        })?;
    if resp.status() != 200 {
        return Err(HermitixError::Network(describe_http_failure(
            &format!("预检 {}", asset.name),
            resp.status(),
        )));
    }
    Ok(())
}

/// 更新用 HTTP 客户端（进程级单例，复用连接）。
/// **必须显式配置超时**：ureq 的 `timeout_read` 默认为「永不超时」——网络
/// stall（防火墙丢包/对端假死）时检查线程会永久挂起，状态文本停在
/// 「正在检查…」且 update_busy 不释放，只能重启应用。连接 10s / 单次读 30s：
/// 清单（几 KB）与制品（十几 MB，健康链路下每次读都远小于 30s）都够用。
fn http_agent() -> ureq::Agent {
    use std::sync::OnceLock;
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT
        .get_or_init(|| {
            ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(10))
                .timeout_read(Duration::from_secs(30))
                .build()
        })
        .clone()
}

/// 请求失败 → 可读中文：HTTP 状态码走 [`describe_http_failure`]；
/// 传输层失败单列「网络超时」（连接阶段 10s / 读取阶段 30s 各一次机会）。
/// 必须显式识别 TimedOut：Windows 的 WSAETIMEDOUT 本地化文案不含
/// timeout/timed out 字样，靠字符串匹配会漏判（诊断黑屏）。
fn describe_request_failure(what: &str, e: ureq::Error) -> String {
    match &e {
        ureq::Error::Status(code, _) => describe_http_failure(what, *code),
        ureq::Error::Transport(t) => {
            let timed_out = std::error::Error::source(t)
                .and_then(|s| s.downcast_ref::<std::io::Error>())
                .is_some_and(|io| io.kind() == std::io::ErrorKind::TimedOut);
            if timed_out {
                format!(
                    "{what}失败：网络超时（连接 10s / 读取 30s 内无响应）。请检查网络、代理或防火墙设置后重试"
                )
            } else {
                format!("{what}失败：{e}。请检查网络连接后重试")
            }
        }
    }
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
    /// 已下载并校验通过，暂存就绪（dir = 解压后的 staging 目录，等 U3 的退出-替换-重启应用）。
    Staged {
        latest: String,
        dir: std::path::PathBuf,
    },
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
            UpdatePhase::Staged { latest, .. } => {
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

/// 周期到期判定：interval_min = 0 表示仅手动；last = 0 表示从未检查（视为到期）。
/// **分钟粒度**（v0.5.0 起替代原小时参数——用户规格「检查间隔可配置且最短为
/// 每分钟一次」）。用秒数差值判定，不受跨天/时区影响（设计 D10）。
pub fn due_for_check(last: u64, interval_min: u32, now: u64) -> bool {
    if interval_min == 0 {
        return false;
    }
    let elapsed = now.saturating_sub(last);
    elapsed >= interval_min as u64 * 60
}

/// 下载/安装链路的自动重试上限（v0.5.0「若下载或安装失败需自动重试」规格）：
/// 单轮共 4 次尝试（首次 + 3 次退避重试），最坏约 6 分钟（30+90+240 秒退避，
/// 600 秒为档位封顶值）后放弃——既不无限占用更新线程，也覆盖绝大多数瞬时
/// 网络故障；彻底失败时由用户手动重试或回滚到当前稳定版本。
pub const DOWNLOAD_MAX_ATTEMPTS: u32 = 4;

/// 第 N 次尝试失败后的退避秒数（N 从 1 开始；第 0 次视同首次档）。
/// 阶梯：30s → 90s → 240s → 600s 封顶（纯函数，单测覆盖）。
pub fn retry_delay_secs(attempt: u32) -> u64 {
    match attempt {
        1 => 30,
        2 => 90,
        3 => 240,
        _ => 600,
    }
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

/// 下载 + 校验全链路：zip 落 `app_data_dir()/tmp`（v0.3.2 起禁写 C 盘与
/// %TEMP%，见 paths 总闸；早期文档写的 %TEMP%/hermitix-update/ 已作废），
/// SHA-256 通过后解压到 `tmp/staging/`。
/// `on_phase` 用于把 Downloading / Verifying / Staged / Failed 送回 UI。
pub fn download_and_verify(
    asset: &Asset,
    on_phase: &mut dyn FnMut(UpdatePhase),
) -> Result<std::path::PathBuf> {
    let dest = download_dir().join(&asset.name);
    let mut last_emit = std::time::Instant::now();
    // 下载前预检：Release 未创建/附件缺失时 404，提前给出可读原因与发布页出口，
    // 而不是下到一半才失败（v0.3.5 排障：manifest 200 但 assets 直链 404）。
    probe_asset(asset)?;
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
    on_phase(UpdatePhase::Staged {
        latest: latest_of(&asset.name),
        dir: staging.clone(),
    });
    Ok(staging)
}

/// 带自动重试的下载 + 校验（v0.5.0「下载失败自动重试」规格）：单轮共
/// [`DOWNLOAD_MAX_ATTEMPTS`] 次尝试，退避阶梯见 [`retry_delay_secs`]；每次失败
/// 都写更新日志（`warn`，末次一并汇总）以便事后排查。重试前通过 `on_phase`
/// 下发 `Downloading{recv:0}`，UI 据此显示「重试中」而不是假进度。
pub fn download_with_retry(
    asset: &Asset,
    on_phase: &mut dyn FnMut(UpdatePhase),
) -> Result<std::path::PathBuf> {
    let mut last_reason: Option<String> = None;
    for attempt in 1..=DOWNLOAD_MAX_ATTEMPTS {
        if attempt > 1 {
            let delay = retry_delay_secs(attempt - 1);
            log_event(
                "warn",
                &format!(
                    "download retry {attempt}/{DOWNLOAD_MAX_ATTEMPTS}: 退避 {delay}s（上次失败：{}）",
                    last_reason.as_deref().unwrap_or("未知原因")
                ),
            );
            on_phase(UpdatePhase::Downloading { recv: 0, total: asset.size_bytes });
            std::thread::sleep(Duration::from_secs(delay));
        }
        match download_and_verify(asset, on_phase) {
            Ok(staging) => {
                if attempt > 1 {
                    log_event(
                        "info",
                        &format!("download retry succeeded on attempt {attempt}"),
                    );
                }
                return Ok(staging);
            }
            Err(e) => {
                let reason = e.to_string();
                log_event(
                    "warn",
                    &format!("download failed on attempt {attempt}/{DOWNLOAD_MAX_ATTEMPTS}: {reason}"),
                );
                last_reason = Some(reason);
            }
        }
    }
    Err(HermitixError::Network(format!(
        "自动重试 {DOWNLOAD_MAX_ATTEMPTS} 次后下载仍失败：{}",
        last_reason.unwrap_or_else(|| "未知原因".into())
    )))
}

/// 从制品名解出版本号（`hermitix-twin-v0.3.0-win64-portable.zip` → `0.3.0`）。
fn latest_of(name: &str) -> String {
    name.split('-')
        .find_map(|part| part.strip_prefix('v'))
        .unwrap_or("unknown")
        .to_string()
}

/// 更新工作目录：`应用根/tmp/`（v0.3.2 起严禁 %TEMP%：下载 zip、staging、
/// helper bat 全部落在应用自身目录，且与安装目录天然同分区，替换零跨卷代价）。
pub fn download_dir() -> std::path::PathBuf {
    app_data_dir().join("tmp")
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
    flatten_single_root(dest)?;
    Ok(())
}

/// 若暂存目录只有一个子目录（发布 zip 根目录带版本名，如 `hermitix-twin-0.1.0-win64/`），
/// 把该子目录的内容提升为暂存根——否则 helper 的 robocopy 只会多复制一层目录、换不掉 exe。
fn flatten_single_root(staging: &std::path::Path) -> Result<()> {
    use hermitix_core::HermitixError;
    let entries: Vec<_> = std::fs::read_dir(staging)
        .map_err(|e| HermitixError::Config(format!("读取暂存目录失败: {e}")))?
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
        .map_err(|e| HermitixError::Config(format!("提升暂存根目录失败: {e}")))?;
    std::fs::remove_dir_all(staging)
        .map_err(|e| HermitixError::Config(format!("清理旧暂存目录失败: {e}")))?;
    std::fs::rename(&lifted, staging)
        .map_err(|e| HermitixError::Config(format!("回填暂存根目录失败: {e}")))?;
    log_event("info", "暂存 zip 根目录为单层版本目录，已提升为暂存根");
    Ok(())
}

// ================================================================ U3：应用与回滚

/// 可执行文件名（helper 等待退出/ relaunch 的目标）。
pub const EXE_NAME: &str = "hermitix-twin.exe";

/// 应用数据根目录：应用自身目录（exe 所在目录；`HERMITIX_DATA_DIR` 可覆盖）。
/// v0.3.2 起由 `hermitix_core::paths` 统一解析——严禁 %LOCALAPPDATA% / %TEMP%。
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

/// 可追溯历史（每行一条 JSON；helper 事件在下次启动时由 Rust 归并到这里）。
pub fn history_path() -> std::path::PathBuf {
    hermitix_core::paths::history_path()
}

/// helper 事件文件：bat 侧只追加 `stage=<s> result=<r> ver=<v>` 纯文本行，
/// 由 Rust 下次启动解析成 update-history.jsonl（JSON 组装只留在 Rust 侧）。
fn events_path() -> std::path::PathBuf {
    logs_dir().join("update-events.log")
}

/// 单个更新日志最大字节（超过即滚动），保留 3 个历史文件。
const LOG_MAX_BYTES: u64 = 1024 * 1024;
const LOG_KEEP: usize = 3;

/// 滚动文件日志（update.log）。一行一笔：`[unix秒] level 消息`。
pub fn log_event(level: &str, message: &str) {
    let path = logs_dir().join("updater.log");
    let _ = std::fs::create_dir_all(logs_dir());
    if should_rotate(std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0)) {
        rotate_logs(&path);
    }
    let line = format!("[{}] {level} {message}\n", unix_now());
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        use std::io::Write;
        let _ = file.write_all(line.as_bytes());
    }
}

fn should_rotate(size: u64) -> bool {
    size >= LOG_MAX_BYTES
}

fn rotate_logs(path: &std::path::Path) {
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

/// 历史行（JSON Lines）：一笔应用尝试的结果，供事后审计（设计 5.3）。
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
    // to = 本次运行版本；from = 历史里最后一次成功 replace 的版本（找不到记 unknown）。
    let previous = last_successful_target().unwrap_or_else(|| "unknown".into());
    let summary = summarize_events(&entries, current);
    {
        use std::io::Write;
        if let Ok(mut file) =
            std::fs::OpenOptions::new().create(true).append(true).open(history_path())
        {
            for (stage, result, ver) in &entries {
                let to = if ver.is_empty() { current } else { ver };
                let _ = writeln!(file, "{}", history_line(unix_now(), &previous, to, stage, result));
            }
        }
    }
    let _ = std::fs::remove_file(&path);
    summary
}

/// 从 update-history.jsonl 反查最后一次成功 replace 的 to 版本（作为下次的 from）。
fn last_successful_target() -> Option<String> {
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

fn summarize_events(entries: &[(String, String, String)], current: &str) -> Option<String> {
    let replace = entries.iter().find(|(s, _, _)| s == "replace")?;
    match replace.1.as_str() {
        "ok" => Some(format!("上次更新到 v{current} 成功")),
        "failed" => {
            let rolled = entries
                .iter()
                .any(|(s, r, _)| s == "rollback" && r == "ok");
            Some(if rolled {
                "上次更新失败，已自动回滚到旧版本".into()
            } else {
                "上次更新失败，回滚也未成功——请联系作者或手动恢复备份".into()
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

/// 暂存区清理：删除旧的 staging 目录与已应用的 zip（保留正在使用的那份由调用方判断）。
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
        return Err(HermitixError::Protocol(format!(
            "暂存目录缺少 {EXE_NAME}：{}",
            staging.display()
        )));
    }
    let install_dir = std::env::current_exe()
        .map_err(|e| HermitixError::Config(format!("定位当前程序失败: {e}")))?
        .parent()
        .ok_or_else(|| HermitixError::Config("当前程序没有父目录".into()))?
        .to_path_buf();
    let _ = std::fs::create_dir_all(logs_dir());
    let bat = download_dir().join("update.bat");
    std::fs::write(&bat, render_update_bat())
        .map_err(|e| HermitixError::Config(format!("写入更新助手失败: {e}")))?;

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
    command
        .spawn()
        .map_err(|e| HermitixError::Config(format!("拉起更新助手失败: {e}")))?;
    Ok(())
}

/// 安装目录内的用户数据项——更新替换时**绝不触碰**的物理实体（v0.5.0）。
/// 用户数据与程序同处 exe 应用根目录：`config.json`（配置）/`trust.json`（互信）/
/// `identity.key`（长期设备身份）+ `logs/`（更新与运行日志）/`backup/`（旧版备份）/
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
const UPDATE_BAT_TEMPLATE: &str = r#"@echo off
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
/// 批处理的 goto/label 跳转会跳飞（2026-12-01 e2e 实证：替换/备份/事件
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试临时目录：workspace `target/updater-test/`（严禁 %TEMP%，与生产路径同一条红线）。
    fn test_tmp(name: &str) -> std::path::PathBuf {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/updater-test")
            .join(name);
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    /// v0.3.5 排障映射：HTTP 404/403/429/5xx 各自给出带下一步动作的中文原因，
    /// 且都附发布页出口——旧文案「HTTP 404」让用户无法判断是制品未上传还是网络问题。
    #[test]
    fn http_failures_map_to_actionable_reasons() {
        let not_found = describe_http_failure("下载 hermitix-twin-v0.3.5-win64-portable.zip", 404);
        assert!(not_found.contains("404"), "应保留状态码: {not_found}");
        assert!(
            not_found.contains(RELEASES_PAGE_URL),
            "404 必须给发布页出口: {not_found}"
        );
        assert!(
            not_found.contains("尚未创建") || not_found.contains("未上传"),
            "404 应解释 Release 缺失: {not_found}"
        );
        for status in [403u16, 429, 502, 503] {
            let msg = describe_http_failure("拉取更新清单", status);
            assert!(msg.contains(&status.to_string()), "{status} 未进文案: {msg}");
        }
        // 非预期状态码不应编造原因，只报原始码。
        assert_eq!(describe_http_failure("拉取更新清单", 418), "拉取更新清单失败：HTTP 418");
    }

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
        let dir = test_tmp("sha256");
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
        assert!(
            UpdatePhase::Staged {
                latest: "0.3.0".into(),
                dir: std::path::PathBuf::from("/tmp/hermitix-update/staging"),
            }
            .describe()
            .contains("暂存就绪")
        );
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
        assert!(due_for_check(0, 24 * 60, now));
        // 24h 周期（分钟语义）：23h59m 不到期，正好 24h 到期。
        assert!(!due_for_check(now - 24 * 3600 + 60, 24 * 60, now));
        assert!(due_for_check(now - 24 * 3600, 24 * 60, now));
        // 分钟粒度下限：1 分钟周期，59s 不到期、60s 到期（v0.5.0 规格最短间隔）。
        assert!(!due_for_check(now - 59, 1, now));
        assert!(due_for_check(now - 60, 1, now));
        // 时钟回拨（last 在未来）不会误判为到期。
        assert!(!due_for_check(now + 3600, 1, now));
    }

    #[test]
    fn retry_policy_backs_off_and_caps() {
        // v0.5.0 自动重试阶梯：30s → 90s → 240s → 600s 封顶。
        assert_eq!(retry_delay_secs(1), 30);
        assert_eq!(retry_delay_secs(2), 90);
        assert_eq!(retry_delay_secs(3), 240);
        assert_eq!(retry_delay_secs(4), 600);
        assert_eq!(retry_delay_secs(99), 600, "封顶后不再增长");
        // 单轮尝试上限与最坏总耗时（不含下载本身）自洽。
        assert_eq!(DOWNLOAD_MAX_ATTEMPTS, 4);
        let worst_wait: u64 = (1..DOWNLOAD_MAX_ATTEMPTS).map(retry_delay_secs).sum();
        assert_eq!(worst_wait, 30 + 90 + 240, "最坏退避合计约 6 分钟");
    }

    #[test]
    fn latest_of_extracts_version_from_asset_name() {
        assert_eq!(
            latest_of("hermitix-twin-v0.3.0-win64-portable.zip"),
            "0.3.0"
        );
        assert_eq!(latest_of("hermitix-twin-v1.2.3-win64-portable.zip"), "1.2.3");
    }

    #[test]
    fn update_bat_covers_backup_replace_rollback_relaunch() {
        // 四阶段事件行必须齐全（Rust 侧据此归并历史）。
        for stage in ["begin", "backup", "replace", "rollback", "relaunch"] {
            assert!(
                UPDATE_BAT_TEMPLATE.contains(&format!("stage={stage} result=")),
                "helper 缺少事件行: {stage}"
            );
        }
        // 关键能力：备份镜像（带排除）、镜像替换（带排除）、回滚镜像恢复、
        // 等待退出、重启（显式工作目录）、六参数占位。v0.7.1：替换 /E → /MIR。
        assert!(UPDATE_BAT_TEMPLATE.contains("robocopy \"%INSTALL%\" \"%BK%\" /MIR"));
        assert!(UPDATE_BAT_TEMPLATE.contains("robocopy \"%STAGING%\" \"%INSTALL%\" /MIR"));
        assert!(UPDATE_BAT_TEMPLATE.contains("robocopy \"%BK%\" \"%INSTALL%\" /MIR"));
        assert!(UPDATE_BAT_TEMPLATE.contains("tasklist /NH /FI \"IMAGENAME eq %EXE%\""));
        assert!(UPDATE_BAT_TEMPLATE.contains("start \"\" /D \"%INSTALL%\" \"%INSTALL%\\%EXE%\""));
        for arg in ["%~1", "%~2", "%~3", "%~4", "%~5", "%~6"] {
            assert!(UPDATE_BAT_TEMPLATE.contains(arg), "helper 缺少参数占位 {arg}");
        }
    }

/// v0.5.0 头号缺陷守卫 + v0.7.1 重设计：用户数据与程序同目录
/// （config.json/trust.json/identity.key/logs/backup/tmp）。v0.5.0 的教训是
/// 替换步骤无排除的 /MIR 会删除用户数据；v0.7.1 的教训是替换步骤 /E 不删除
/// 旧版残留（更新不生效）而备份步骤无排除会把 backup 自身吞进新备份形成
/// 递归嵌套。终态语义：**备份/替换/回滚三行统一 /MIR + 同一排除表**——
/// 程序文件干净替换，用户数据三步全程不触碰。
#[test]
fn replace_step_never_mirrors_and_excludes_user_data() {
    let bat = render_update_bat();
    // v0.7.1：替换行改回 /MIR + 排除（/E 残留旧版文件 = 更新不生效根因）。
    let replace_line = bat
        .lines()
        .find(|l| l.contains("\"%STAGING%\" \"%INSTALL%\""))
        .expect("helper 必须含替换行");
    assert!(
        replace_line.contains("/MIR"),
        "替换行须 /MIR + 排除（/E 不删旧版残留 = 更新不生效）: {replace_line}"
    );
    for dir in USER_DATA_DIRS.split_whitespace() {
        assert!(
            replace_line.contains("/XD") && replace_line.contains(dir),
            "替换行未排除用户数据目录 {dir}: {replace_line}"
        );
    }
    for file in USER_DATA_FILES.split_whitespace() {
        assert!(
            replace_line.contains("/XF") && replace_line.contains(file),
            "替换行未排除用户数据文件 {file}: {replace_line}"
        );
    }
    // v0.7.1：备份行同样排除用户数据目录——backup/logs/tmp 就在 INSTALL 内，
    // 不排除则每次备份把上次的 backup 整体吞进新备份（递归嵌套根因）。
    let backup_line = bat
        .lines()
        .find(|l| l.contains("\"%INSTALL%\" \"%BK%\""))
        .expect("helper 必须含备份行");
    assert!(backup_line.contains("/MIR"), "备份需 /MIR 快照: {backup_line}");
    for dir in USER_DATA_DIRS.split_whitespace() {
        assert!(backup_line.contains(dir), "备份行未排除用户数据目录 {dir}: {backup_line}");
    }
    // 回滚行：镜像恢复旧版程序文件，但同样排除用户数据（不删除、不用旧快照覆盖）。
    let rollback_line = bat
        .lines()
        .find(|l| l.contains("\"%BK%\" \"%INSTALL%\""))
        .expect("helper 必须含回滚行");
    assert!(rollback_line.contains("/MIR"), "回滚需 /MIR 恢复旧版程序文件: {rollback_line}");
    for dir in USER_DATA_DIRS.split_whitespace() {
        assert!(rollback_line.contains(dir), "回滚行未排除用户数据目录 {dir}: {rollback_line}");
    }
    // v0.7.1：重启显式 /D 落安装目录（helper cwd 继承应用退出前任意目录）。
    let relaunch_line = bat
        .lines()
        .find(|l| l.contains("start \"\""))
        .expect("helper 必须含重启行");
    assert!(
        relaunch_line.contains("/D \"%INSTALL%\""),
        "重启行须 /D 显式工作目录: {relaunch_line}"
    );
    // 占位符全部注入。
    assert!(!bat.contains("__USER_DATA"), "渲染后不得残留占位符: {bat}");
        // CRLF 行尾（cmd.exe 对 LF-only 批处理的 goto/label 会跳飞——
        // 2026-12-01 e2e 实证：备份/替换/事件全部静默丢失）。
        assert!(
            !bat.replace("\r\n", "").contains('\n'),
            "helper 必须为 CRLF 行尾（LF-only 会让 cmd 跳飞）: 发现裸 LF"
        );
        assert!(bat.ends_with("\r\n"), "helper 应以 CRLF 收尾");
    }

    #[test]
    fn parse_event_line_extracts_stage_result_and_version() {
        assert_eq!(
            parse_event_line("stage=replace result=ok ver=0.3.0"),
            Some(("replace".into(), "ok".into(), "0.3.0".into()))
        );
        assert_eq!(
            parse_event_line("  stage=rollback result=failed ver=0.3.0  "),
            Some(("rollback".into(), "failed".into(), "0.3.0".into()))
        );
        assert_eq!(parse_event_line("stage=relaunch result=ok"), Some(("relaunch".into(), "ok".into(), String::new())));
        assert_eq!(parse_event_line(""), None);
        assert_eq!(parse_event_line("stage=begin"), None, "缺 result 不可解析");
    }

    #[test]
    fn history_line_is_json_lines_shape() {
        let line = history_line(1_700_000_000, "0.2.7", "0.3.0", "replace", "ok");
        assert!(line.starts_with('{') && line.ends_with('}'));
        for field in [
            "\"ts\":1700000000",
            "\"from\":\"0.2.7\"",
            "\"to\":\"0.3.0\"",
            "\"stage\":\"replace\"",
            "\"result\":\"ok\"",
        ] {
            assert!(line.contains(field), "历史行缺字段: {field} -> {line}");
        }
    }

    #[test]
    fn select_backups_to_prune_keeps_newest_versions() {
        let versions = ["0.2.7", "0.3.0", "0.2.6", "0.10.0", "0.2.8"]
            .map(String::from)
            .to_vec();
        // 保留最新 3 个：0.10.0 / 0.3.0 / 0.2.8（数值比较，非字典序）。
        let mut pruned = select_backups_to_prune(3, &versions);
        pruned.sort();
        assert_eq!(pruned, vec!["0.2.6".to_string(), "0.2.7".to_string()]);
        assert!(select_backups_to_prune(5, &versions).is_empty(), "数量够了就不删");
    }

    #[test]
    fn should_rotate_only_past_one_mib() {
        assert!(!should_rotate(1024));
        assert!(!should_rotate(1024 * 1024 - 1));
        assert!(should_rotate(1024 * 1024));
    }

    #[test]
    fn apply_update_rejects_staging_without_exe() {
        // 指向必然不存在的目录：必须拒绝且不产生任何副作用（写文件/拉进程之前先校验）。
        let missing = test_tmp("absent-staging");
        let _ = std::fs::remove_dir_all(&missing);
        let err = apply_update(&missing, "0.2.7").unwrap_err();
        assert!(err.to_string().contains(EXE_NAME), "错误必须指出缺 exe: {err}");
    }

    #[test]
    fn flatten_single_root_lifts_version_dir_to_staging_root() {
        // 复刻发布 zip 的目录形态：暂存根下只有一个带版本名的子目录。
        let base = test_tmp("flatten");
        let _ = std::fs::remove_dir_all(&base);
        let staging = base.join("staging");
        let nested = staging.join("hermitix-twin-0.1.0-win64");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join(EXE_NAME), b"exe").unwrap();
        std::fs::create_dir_all(nested.join("share")).unwrap();
        flatten_single_root(&staging).unwrap();
        assert!(staging.join(EXE_NAME).exists(), "exe 必须被提升到暂存根");
        assert!(staging.join("share").is_dir(), "子目录内容一并提升");
        assert!(
            !staging.join("hermitix-twin-0.1.0-win64").exists(),
            "旧版本目录不得残留"
        );
        // 已是正确布局（根有多个条目）时不得改动。
        std::fs::write(staging.join("README.txt"), b"readme").unwrap();
        flatten_single_root(&staging).unwrap();
        assert!(staging.join(EXE_NAME).exists() && staging.join("README.txt").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 真实发布包冒烟（仅本机有 dist/ 制品时运行；反斜杠条目来自 Compress-Archive）。
    /// 若失败，说明 zip crate 吃不下非标准分隔符——extract_zip 需要加名字规整。
    #[test]
    fn extract_real_published_zip_with_backslash_entries() {
        let zip_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../dist/hermitix-twin-v0.2.7-win64-portable.zip");
        if !zip_path.exists() {
            eprintln!("跳过：无本地发布包（非发布机）");
            return;
        }
        let dest = test_tmp("extract-check");
        let _ = std::fs::remove_dir_all(&dest);
        extract_zip(&zip_path, &dest).expect("必须能解压真实发布包");
        // flatten 后 hermitix-twin.exe 必须在暂存根（修复 zip 根目录错位的兼容路径）。
        assert!(
            dest.join(EXE_NAME).exists(),
            "解压+提升后暂存根必须含 {EXE_NAME}"
        );
        let _ = std::fs::remove_dir_all(&dest);
    }

    /// 手动 e2e 辅助（CI 不跑）：把渲染后的 helper 脚本落盘到
    /// `target/updater-test/e2e-bat/update.bat`，供在隔离目录里手工驱动
    /// bat 验证 robocopy 排除语义（见交接文档 v0.5.0「e2e」节）。
    /// 运行：`cargo test -p hermitix-twin updater::tests::materialize_update_bat -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn materialize_update_bat_for_manual_e2e() {
        let dir = test_tmp("e2e-bat");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("update.bat");
        std::fs::write(&path, render_update_bat()).unwrap();
        println!("{}", path.display());
    }

    // ============================================================ 假服务器 e2e
    //
    // v0.5.0 自动更新只做过「直连真实 Gitee」的 live_fetch（#[ignore] 手动跑），
    // 全链路（拉清单→比版本→预检→下载→校验→解压提升）从未用受控数据闭环过。
    // 这里在 127.0.0.1 ephemeral 端口起一个零依赖迷你 HTTP 源，用自制发布 zip
    // 把整条链路跑通；下载/解压一律落 target/updater-test（不碰真实数据路径，
    // 符合单测落盘纪律）。

    /// 迷你的受控 HTTP 源：serve /manifest.json 与 /asset，其余一律 404。
    /// 清单体按实际绑定端口现场生成（闭包传入）；Drop 时置停止位并唤醒
    /// accept，服务线程随即退出。
    struct FakeOrigin {
        port: u16,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl FakeOrigin {
        fn start(
            manifest_body: impl FnOnce(&str) -> Vec<u8> + Send + 'static,
            asset_body: Vec<u8>,
        ) -> Self {
            use std::io::{Read as _, Write as _};
            use std::net::TcpListener;
            use std::sync::atomic::{AtomicBool, Ordering};
            use std::sync::Arc;
            let listener = TcpListener::bind("127.0.0.1:0").expect("绑定本地 ephemeral 端口");
            let port = listener.local_addr().expect("取本地监听端口").port();
            let stop = Arc::new(AtomicBool::new(false));
            let stop_in_thread = stop.clone();
            let handle = std::thread::spawn(move || {
                // 端口已定：现场生成引用本机 URL 的清单。
                let manifest = manifest_body(&format!("http://127.0.0.1:{port}"));
                for stream in listener.incoming() {
                    if stop_in_thread.load(Ordering::SeqCst) {
                        break; // Drop 的唤醒连接：识别停止位后退出
                    }
                    let Ok(mut stream) = stream else { continue };
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                    // 读请求头（GET 无 body，读到 \r\n\r\n 即够解出请求行）。
                    let mut head = Vec::new();
                    let mut chunk = [0u8; 1024];
                    loop {
                        match stream.read(&mut chunk) {
                            Ok(0) => break,
                            Ok(n) => {
                                head.extend_from_slice(&chunk[..n]);
                                if head.windows(4).any(|w| w == b"\r\n\r\n")
                                    || head.len() > 16 * 1024
                                {
                                    break;
                                }
                            }
                            Err(_) => break,
                        }
                    }
                    let request_line = String::from_utf8_lossy(&head);
                    let path = request_line
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/")
                        .to_string();
                    let (status, body): (&str, &[u8]) = match path.as_str() {
                        "/manifest.json" => ("200 OK", manifest.as_slice()),
                        "/asset" => ("200 OK", asset_body.as_slice()),
                        _ => ("404 Not Found", b"not found"),
                    };
                    // Connection: close：ureq 不保留连接，每个请求一个连接，
                    // 服务端计数与 Drop 唤醒逻辑才能保持简单确定。
                    let response_head = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(response_head.as_bytes());
                    let _ = stream.write_all(body);
                    let _ = stream.flush();
                }
            });
            Self {
                port,
                stop,
                handle: Some(handle),
            }
        }

        fn url(&self, path: &str) -> String {
            format!("http://127.0.0.1:{}{path}", self.port)
        }
    }

    impl Drop for FakeOrigin {
        fn drop(&mut self) {
            use std::sync::atomic::Ordering;
            self.stop.store(true, Ordering::SeqCst);
            // 唤醒阻塞在 accept 的服务线程（连上即断，由线程识别停止位后退出）。
            let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    /// 自制一份与真实发布包同构的 zip：根目录为单层 `hermitix-twin-v{ver}-win64/`，
    /// 内含 exe 与 share/ 子目录（供验证解压后的 flatten 提升逻辑）。
    fn build_fake_release_zip(version: &str) -> Vec<u8> {
        use std::io::Write as _;
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut cursor);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            let root = format!("hermitix-twin-v{version}-win64");
            zip.start_file(format!("{root}/{EXE_NAME}"), options)
                .expect("写入 zip 条目：exe");
            zip.write_all(b"MZ-fake-release-binary")
                .expect("写 exe 内容");
            zip.start_file(format!("{root}/share/readme.txt"), options)
                .expect("写入 zip 条目：share");
            zip.write_all(b"share-note").expect("写 share 内容");
            zip.finish().expect("收尾 zip");
        }
        cursor.into_inner()
    }

    /// 自动更新全链路 e2e（假 manifest 服务器）：拉清单 → 解析/比版本 →
    /// 预检 → 下载（进度回调单调递增）→ SHA-256 通过/篡改拒绝 → 解压+根目录提升。
    /// 另覆盖 404 制品直链经真实传输路径的可读原因映射（含发布页出口）。
    #[test]
    fn e2e_fake_origin_full_update_chain() {
        const NEW_VERSION: &str = "9.9.9";
        let asset_name = format!("hermitix-twin-v{NEW_VERSION}-win64-portable.zip");
        let zip_bytes = build_fake_release_zip(NEW_VERSION);
        let sha = hex_lower(&{
            use sha2::Digest;
            let mut hasher = sha2::Sha256::new();
            hasher.update(&zip_bytes);
            hasher.finalize()
        });
        let manifest_asset_name = asset_name.clone();
        let manifest_sha = sha.clone();
        let zip_len = zip_bytes.len();
        let origin = FakeOrigin::start(
            move |base| {
                format!(
                    r#"{{"schema":1,"latest":"{NEW_VERSION}","min_supported":"0.5.0","channel":"stable","notes":"e2e","published_at":"2026-12-02T00:00:00Z","assets":[{{"name":"{manifest_asset_name}","url":"{base}/asset","sha256":"{manifest_sha}","size_bytes":{zip_len}}}]}}"#
                )
                .into_bytes()
            },
            zip_bytes.clone(),
        );

        // 1) 拉清单 + 解析 + 语义化比版本。
        let manifest = Manifest::fetch(&origin.url("/manifest.json")).expect("假源拉取清单");
        assert_eq!(manifest.latest, NEW_VERSION);
        assert!(
            manifest.has_newer_than(env!("CARGO_PKG_VERSION")),
            "{NEW_VERSION} 必须新于当前版本"
        );
        assert!(!manifest.has_newer_than(NEW_VERSION), "同版本不算新");
        let asset = manifest
            .win64_asset()
            .expect("必须命中 win64 便携 zip 资产");
        assert_eq!(asset.name, asset_name);
        assert_eq!(asset.size_bytes, zip_bytes.len() as u64);

        // 2) 预检：可达 Ok；缺失资产 404 → 带发布页出口的可读原因。
        probe_asset(asset).expect("假源预检必须通过");
        let missing = Asset {
            name: "hermitix-twin-v9.9.9-win64-portable.zip".into(),
            url: origin.url("/no-such-asset"),
            sha256: "0".repeat(64),
            size_bytes: 0,
        };
        let err = probe_asset(&missing).unwrap_err().to_string();
        assert!(err.contains("404"), "必须带状态码: {err}");
        assert!(err.contains(RELEASES_PAGE_URL), "404 必须给发布页出口: {err}");

        // 3) 下载 + 进度回调（节流后仍必须单调不减、完成时已下载=总量）。
        let base = test_tmp("e2e-origin");
        let _ = std::fs::remove_dir_all(&base);
        let dest = base.join(&asset_name);
        let mut progress: Vec<(u64, u64)> = Vec::new();
        download_asset(asset, &dest, |recv, total| progress.push((recv, total)))
            .expect("假源下载");
        assert!(!progress.is_empty(), "进度回调必须有调用");
        for pair in progress.windows(2) {
            assert!(pair[0].0 <= pair[1].0, "已下载字节必须单调不减: {progress:?}");
        }
        assert_eq!(
            progress.last().unwrap().0,
            zip_bytes.len() as u64,
            "完成时已下载必须等于总量"
        );
        let on_disk = std::fs::read(&dest).expect("读回下载文件");
        assert_eq!(on_disk, zip_bytes, "下载内容必须与源一致");

        // 4) SHA-256：正确哈希通过；篡改（伪造 manifest）拒绝。
        verify_asset(&dest, &sha).expect("正确哈希必须通过");
        let err = verify_asset(&dest, &"f".repeat(64))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("SHA-256 校验失败"),
            "篡改必须在校验步被拒绝: {err}"
        );

        // 5) 解压 + 单层根目录提升（对齐真实发布 zip 形态）。
        let staging = base.join("staging");
        extract_zip(&dest, &staging).expect("解压自制发布 zip");
        assert!(staging.join(EXE_NAME).exists(), "exe 必须提升到暂存根");
        assert!(
            staging.join("share/readme.txt").exists(),
            "share 内容一并提升"
        );
        assert!(
            !staging
                .join(format!("hermitix-twin-v{NEW_VERSION}-win64"))
                .exists(),
            "提升后旧版本目录不得残留"
        );

        let _ = std::fs::remove_dir_all(&base);
        // origin 在此 Drop：停止位 + 唤醒 accept，服务线程退出。
    }
}