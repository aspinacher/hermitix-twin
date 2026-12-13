//! 自动更新：版本清单拉取 / 语义化版本比较 / 制品下载 / SHA-256 校验。
//! 设计见《docs/研发实施/自动更新方案.md》——制品托管于公开 Gitee 仓库
//! `aspinacher/hermitix-twin`（release 附件直链匿名可拉，应用不携带任何凭据）。

use crate::{tr, trf}; // R-181 ✓ 更新文案走词条 ✓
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
                "拉取更新清单",
                resp.status(),
            )));
        }
        let text = resp.into_string().map_err(|e| {
            HermitixError::Network(trf!("upx.read_manifest_fail", &[("e", &e.to_string())]))
        })?;
        Self::parse(&text)
    }

    /// 解析清单 JSON：schema 必须为 1，assets 非空。
    pub fn parse(text: &str) -> Result<Self> {
        let manifest: Self = serde_json::from_str(text)
            .map_err(|e| HermitixError::Protocol(trf!("upx.bad_json", &[("e", &e.to_string())])))?;
        if manifest.schema != 1 {
            return Err(HermitixError::Protocol(format!(
                "不支持的更新清单 schema: {}",
                manifest.schema
            )));
        }
        if manifest.assets.is_empty() {
            return Err(HermitixError::Protocol(tr!("upx.no_assets")));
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
        std::fs::create_dir_all(parent).map_err(|e| {
            HermitixError::Config(trf!("upx.mk_dir_fail", &[("e", &e.to_string())]))
        })?;
    }
    let resp = http_agent()
        .get(&asset.url)
        .set("User-Agent", "hermitix-twin-updater")
        .call()
        .map_err(|e| {
            HermitixError::Network(describe_request_failure(
                &trf!("upx.download", &[("n", &asset.name)]),
                e,
            ))
        })?;
    if resp.status() != 200 {
        return Err(HermitixError::Network(describe_http_failure(
            &trf!("upx.download", &[("n", &asset.name)]),
            resp.status(),
        )));
    }
    let total = asset.size_bytes;
    let mut downloaded: u64 = 0;
    let mut reader = resp.into_reader();
    let mut file = std::fs::File::create(dest).map_err(|e| {
        HermitixError::Config(trf!(
            "upx.create_file_fail",
            &[("p", &(dest.display()).to_string()), ("e", &e.to_string())]
        ))
    })?;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf).map_err(|e| {
            HermitixError::Network(trf!("upx.stream_cut", &[("e", &e.to_string())]))
        })?;
        if n == 0 {
            break;
        }
        std::io::Write::write_all(&mut file, &buf[..n]).map_err(|e| {
            HermitixError::Config(trf!(
                "upx.write_fail",
                &[("p", &(dest.display()).to_string()), ("e", &e.to_string())]
            ))
        })?;
        downloaded += n as u64;
        on_progress(downloaded, total);
    }
    Ok(())
}

/// SHA-256 校验：文件内容与期望值（小写十六进制）一致才通过。
pub fn verify_asset(path: &Path, expected_sha256: &str) -> Result<()> {
    let mut file = std::fs::File::open(path).map_err(|e| {
        HermitixError::Config(trf!(
            "upx.open_fail",
            &[("p", &(path.display()).to_string()), ("e", &e.to_string())]
        ))
    })?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| {
            HermitixError::Config(trf!(
                "upx.read_fail",
                &[("p", &(path.display()).to_string()), ("e", &e.to_string())]
            ))
        })?;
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
        404 => trf!("upd.http404", &[("what", what), ("url", RELEASES_PAGE_URL)]),
        403 => trf!("upd.http403", &[("what", what)]),
        429 => trf!("upd.http429", &[("what", what)]),
        s if (500..600).contains(&s) => {
            trf!("upd.http5xx", &[("what", what), ("s", &s.to_string())])
        }
        s => trf!("upd.http_other", &[("what", what), ("s", &s.to_string())]),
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
                &trf!("upx.probe", &[("n", &asset.name)]),
                e,
            ))
        })?;
    if resp.status() != 200 {
        return Err(HermitixError::Network(describe_http_failure(
            &trf!("upx.probe", &[("n", &asset.name)]),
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
                trf!("upd.timeout", &[("what", what)])
            } else {
                trf!("upd.net_err", &[("what", what), ("e", &e.to_string())])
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
    /// **低于最低支持版**（清单的 `min_supported` ✓）→ 需**手动**装新版 ✓。
    ///
    /// 为什么单独一个变体 ✓：旧实现里 `min_supported` 只在 Manifest 存着 ✓、
    /// **没有任何消费者** ✓ → 用户会以为它在把关 ✗（误导性契约 ✓）✓。
    /// 2026-12-11 核 manifest 时发现 ✓：`release.sh` 把 min_supported 硬写为当前版本 ✓ →
    /// 每次发新版都自动追平 latest ✓ → 若没这个判定 ✓ → 旧版本只会得到一句
    /// 「已是最新版本」✗（其实低于最低支持版 ✓）→ 用户不会去升级 ✗。
    UnsupportedVersion {
        /// 当前版本。
        current: String,
        /// 最低支持版本（来自清单 ✓）。
        min_supported: String,
    },
    /// 失败（中文原因，直接展示给用户）。
    Failed { reason: String },
}

impl UpdatePhase {
    /// 状态 → 用户可见文案（单一映射点，设置页状态标签与主窗口提示同源）。
    pub fn describe(&self) -> String {
        match self {
            UpdatePhase::Idle => tr!("upd.idle"),
            UpdatePhase::Checking => tr!("upd.checking"),
            UpdatePhase::UpToDate => {
                trf!("upd.uptodate", &[("v", env!("CARGO_PKG_VERSION"))])
            }
            UpdatePhase::UnsupportedVersion {
                current,
                min_supported,
            } => {
                trf!(
                    "upd.unsupported",
                    &[("cur", current), ("min", min_supported)]
                )
            }
            UpdatePhase::NewAvailable { latest } => {
                trf!(
                    "upd.new_avail",
                    &[("latest", latest), ("cur", env!("CARGO_PKG_VERSION"))]
                )
            }
            UpdatePhase::Downloading { recv, total } => {
                if *total > 0 {
                    let pct = (recv * 100 / total).min(100);

                    trf!(
                        "upd.downloading",
                        &[
                            ("pct", &pct.to_string()),
                            ("recv", &format!("{:.1}", *recv as f64 / 1048576.0)),
                            ("total", &format!("{:.1}", *total as f64 / 1048576.0))
                        ]
                    )
                } else {
                    trf!(
                        "upd.downloading_nosize",
                        &[("mb", &format!("{:.1}", *recv as f64 / 1048576.0))]
                    )
                }
            }
            UpdatePhase::Verifying => tr!("upd.verifying"),
            UpdatePhase::Staged { latest, .. } => {
                trf!("upd.staged", &[("v", latest)])
            }
            UpdatePhase::Failed { reason } => trf!("upd.failed", &[("r", reason)]),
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
            // 低于最低支持版 → 优先告知 ✓（「已是最新」会是**假话** ✗）。
            // 清单未给 min_supported（旧清单 ✓ / serde(default) ✓）→ 视为无门槛 ✓ 不阻断 ✓。
            if !manifest.min_supported.is_empty() && version_older(current, &manifest.min_supported)
            {
                return UpdatePhase::UnsupportedVersion {
                    current: current.to_string(),
                    min_supported: manifest.min_supported.clone(),
                };
            }
            if manifest.has_newer_than(current) {
                UpdatePhase::NewAvailable {
                    latest: manifest.latest.clone(),
                }
            } else {
                UpdatePhase::UpToDate
            }
        }
        Err(e) => UpdatePhase::Failed {
            reason: e.to_string(),
        },
    }
}

/// `a` 是否**旧于** `b`（语义化版本比较 ✓）。
///
/// 与 `version_newer` 互为补集但**不共用实现** ✓：那个是「能不能更新」的判据 ✓、
/// 这个是「是否已被放弃支持」的判据 ✓ —— 语义不同 ✗ 混用会让一边的修正
/// 悄悄改变另一边 ✗。
pub fn version_older(a: &str, b: &str) -> bool {
    version_newer(b, a)
}

/// 某阶段是否给出「**应记住的最新版本号**」，以及记哪个值 ✓。
///
/// 为什么抽成纯函数 ✓：UI（`app_runtime.rs` ✓）与测试必须**同源** ✓ ——
/// 旧实现把这段判断写在 UI 的 match 里 ✓ → 无人能单测 ✓ → 阶段一变多
/// 就会漏挂 ✓（2026-12-11 实测漏了 `UnsupportedVersion` ✓ →
/// 设置页「最新版本」行空着 ✗ → 用户最需要知道「最低要装到哪一版」时反而看不到 ✗）。
///
/// 口径 ✓：
/// - `NewAvailable{latest}` → `Some(latest)`（有新版本 ✓）✓；
/// - `UpToDate` → `Some(当前版本)`（已最新 ✓）✓；
/// - `UnsupportedVersion{min_supported}` → `Some(min_supported)`
///   （**最低也要装到这一版** ✓ —— 这是该阶段最该显示给用户的数字 ✓）✓；
/// - 其余 → `None`（不更新缓存 ✓ 保留上一次已知值 ✓）。
pub fn phase_known_latest(phase: &UpdatePhase) -> Option<String> {
    match phase {
        UpdatePhase::NewAvailable { latest } => Some(latest.clone()),
        UpdatePhase::UpToDate => Some(env!("CARGO_PKG_VERSION").to_string()),
        UpdatePhase::UnsupportedVersion { min_supported, .. } => Some(min_supported.clone()),
        _ => None,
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
    on_phase(UpdatePhase::Downloading {
        recv: 0,
        total: asset.size_bytes,
    });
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
                    last_reason.as_deref().unwrap_or(&tr!("upx.unknown_reason"))
                ),
            );
            on_phase(UpdatePhase::Downloading {
                recv: 0,
                total: asset.size_bytes,
            });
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
                    &format!(
                        "download failed on attempt {attempt}/{DOWNLOAD_MAX_ATTEMPTS}: {reason}"
                    ),
                );
                last_reason = Some(reason);
            }
        }
    }
    Err(HermitixError::Network(format!(
        "自动重试 {DOWNLOAD_MAX_ATTEMPTS} 次后下载仍失败：{}",
        last_reason.unwrap_or_else(|| tr!("upx.unknown_reason"))
    )))
}

/// 从制品名解出版本号（`hermitix-twin-v0.3.0-win64-portable.zip` → `0.3.0`）。
fn latest_of(name: &str) -> String {
    name.split('-')
        .find_map(|part| part.strip_prefix('v'))
        .unwrap_or("unknown")
        .to_string()
}

// 以下模块按规则 22（单代码文件 ≤800 行）拆出；父模块私有项对子模块可见。
mod history;
pub(crate) use self::history::*; // crate 内路径不变（crate::updater::log_event 等仍可用）
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_split; // 按规则 22 拆出 ✓
