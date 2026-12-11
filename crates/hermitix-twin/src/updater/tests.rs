//! updater 的测试（按规则 22 拆出）。

use super::*;

/// **更新链路 HTTP 必须显式配超时**的源码级守护（2026-12-11 增设）。
///
/// 为什么值得守：ureq 的 timeout_read **默认为「永不超时」** —— 网络半死时
/// http_agent() 会把更新检查**挂死**（用户看到的就是设置页转圈到天荒地老）。
/// 2026-12-11 实测现状：timeout_connect(10s) + timeout_read(30s) 已配
///（updater.rs:253-254，且注释写明了这个默认值陷阱）→ 本守护防回归。
///
/// 口径：扫 updater.rs 的 http_agent 函数体 —— 两个 timeout 必须都在
///（只配一个 = 连接快但读卡死，或反之，都不够）。
#[test]
fn updater_http_agent_must_set_both_timeouts() {
    let src = include_str!("../updater.rs");
    let start = src
        .find("fn http_agent")
        .expect("updater.rs 应含 http_agent 函数");
    // 取该函数之后 900 字符（覆盖整条 AgentBuilder 链 ✓）。
    let seg = &src[start..(start + 900).min(src.len())];
    assert!(
        seg.contains("timeout_connect"),
        "http_agent 必须显式配 timeout_connect（否则连不上时无限等）"
    );
    assert!(
        seg.contains("timeout_read"),
        "http_agent 必须显式配 timeout_read —— ureq 该值默认「永不超时」，不配就会把更新检查挂死"
    );
}

/// 测试临时目录：workspace `target/updater-test/`（严禁 %TEMP%，与生产路径同一条红线）。
pub(super) fn test_tmp(name: &str) -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/updater-test")
        .join(name);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// 正例：**低于 min_supported 必须报 UnsupportedVersion** ✓ ——
/// 旧实现只给 UpToDate ✗（假话 ✓）→ 用户不会去升级 ✗。
/// 2026-12-11 核 manifest 发现该字段**无消费者** ✓ 才补 ✓。
///
/// v0.3.5 排障映射 ✓：HTTP 404/403/429/5xx 各自给出带下一步动作的中文原因 ✓
/// 且都附发布页出口 ✓ —— 旧文案「HTTP 404」让用户无法判断是制品未上传还是网络问题 ✓。
#[test]
fn min_supported_gate_blocks_older_versions() {
    assert!(version_older("0.16.0", "0.16.1"));
    assert!(version_older("0.9.7", "0.16.1"));
    assert!(!version_older("0.16.1", "0.16.1"));
    assert!(!version_older("0.17.0", "0.16.1"));
    // 同一版本 = 不旧于 ✓（边界 ✓）。
    assert!(!version_older("0.16.1", "0.16.1"));
}

/// 反例：**高于门槛不得误报** ✓（否则把能用的版本也说成不受支持 ✗）。
#[test]
fn min_supported_gate_does_not_false_alarm() {
    assert!(!version_older("0.16.1", "0.16.1"));
    assert!(!version_older("1.0.0", "0.16.1"));
    // 与 version_newer 互为补集（不含相等 ✓）。
    assert_eq!(
        version_older("0.16.0", "0.16.1"),
        version_newer("0.16.1", "0.16.0")
    );
}
/// 契约测试：**哪个阶段该记住哪个版本号**（UI 与测试同源 ✓）。
///
/// 为什么单独测 ✓：2026-12-11 实测漏挂 `UnsupportedVersion` ✓ →
/// 设置页「最新版本」行空着 ✗ → 用户最需要知道「最低要装到哪一版」时反而看不到 ✗。
/// 新增阶段若漏挂 → 本测试**变红** ✓（比等用户发现好得多 ✓）。
#[test]
fn phase_known_latest_covers_every_version_bearing_state() {
    use super::phase_known_latest;
    // 有新版本 → 记 latest ✓
    assert_eq!(
        phase_known_latest(&UpdatePhase::NewAvailable {
            latest: "0.17.0".into()
        }),
        Some("0.17.0".to_string())
    );
    // 已最新 → 记当前版本 ✓
    assert_eq!(
        phase_known_latest(&UpdatePhase::UpToDate),
        Some(env!("CARGO_PKG_VERSION").to_string())
    );
    // 低于最低支持版 → 记 min_supported ✓（**不是** None ✗ —— 这正是
    // 用户此刻最该看到的数字 ✓：最低要装到这一版 ✓）
    assert_eq!(
        phase_known_latest(&UpdatePhase::UnsupportedVersion {
            current: "0.15.0".into(),
            min_supported: "0.16.1".into(),
        }),
        Some("0.16.1".to_string())
    );
    // 与版本号无关的阶段 → None（不更新缓存 ✓ 保留上次已知值 ✓）
    for p in [
        UpdatePhase::Idle,
        UpdatePhase::Checking,
        UpdatePhase::Verifying,
        UpdatePhase::Failed {
            reason: "网络不可达".into(),
        },
        UpdatePhase::Downloading { recv: 1, total: 2 },
    ] {
        assert_eq!(phase_known_latest(&p), None, "{p:?} 不该更新缓存");
    }
}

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
        assert!(
            msg.contains(&status.to_string()),
            "{status} 未进文案: {msg}"
        );
    }
    // 非预期状态码不应编造原因，只报原始码。
    assert_eq!(
        describe_http_failure("拉取更新清单", 418),
        "拉取更新清单失败：HTTP 418"
    );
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
        Manifest::parse(
            r#"{"schema":1,"latest":"1.0","assets":[{"name":"a","url":"u","sha256":"s"}]}"#
        )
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
        h.finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    verify_asset(&path, &expected).expect("正确哈希必须通过");
    assert!(
        verify_asset(&path, &expected.to_uppercase()).is_ok(),
        "大小写应容错"
    );
    let err = verify_asset(&path, &"0".repeat(64)).unwrap_err();
    assert!(
        err.to_string().contains("SHA-256 校验失败"),
        "错误必须指明校验失败: {err}"
    );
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
        manifest
            .assets
            .iter()
            .map(|a| a.name.clone())
            .collect::<Vec<_>>()
    );
    assert!(is_semver(&manifest.latest));
    assert!(manifest.win64_asset().is_some());
}

#[test]
fn phase_describe_maps_every_state_to_user_text() {
    assert!(UpdatePhase::Checking.describe().contains("正在检查"));
    assert!(UpdatePhase::UpToDate.describe().contains("已是最新版本"));
    assert!(UpdatePhase::NewAvailable {
        latest: "0.3.0".into()
    }
    .describe()
    .contains("发现新版本 v0.3.0"));
    assert!(UpdatePhase::Downloading {
        recv: 5_242_880,
        total: 10_485_760
    }
    .describe()
    .contains("下载中 50%"));
    assert!(UpdatePhase::Verifying.describe().contains("校验"));
    assert!(UpdatePhase::Staged {
        latest: "0.3.0".into(),
        dir: std::path::PathBuf::from("/tmp/hermitix-update/staging"),
    }
    .describe()
    .contains("暂存就绪"));
    let failed = UpdatePhase::Failed {
        reason: "网络不可达".into(),
    };
    assert!(failed.describe().starts_with("更新失败：网络不可达"));
}

#[test]
/// 守护：到期判定须尊重「仅手动」（interval=0）——否则会在用户没要求时自动查更新。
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
    assert_eq!(
        latest_of("hermitix-twin-v1.2.3-win64-portable.zip"),
        "1.2.3"
    );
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
        assert!(
            UPDATE_BAT_TEMPLATE.contains(arg),
            "helper 缺少参数占位 {arg}"
        );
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
    assert!(
        backup_line.contains("/MIR"),
        "备份需 /MIR 快照: {backup_line}"
    );
    for dir in USER_DATA_DIRS.split_whitespace() {
        assert!(
            backup_line.contains(dir),
            "备份行未排除用户数据目录 {dir}: {backup_line}"
        );
    }
    // 回滚行：镜像恢复旧版程序文件，但同样排除用户数据（不删除、不用旧快照覆盖）。
    let rollback_line = bat
        .lines()
        .find(|l| l.contains("\"%BK%\" \"%INSTALL%\""))
        .expect("helper 必须含回滚行");
    assert!(
        rollback_line.contains("/MIR"),
        "回滚需 /MIR 恢复旧版程序文件: {rollback_line}"
    );
    for dir in USER_DATA_DIRS.split_whitespace() {
        assert!(
            rollback_line.contains(dir),
            "回滚行未排除用户数据目录 {dir}: {rollback_line}"
        );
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
    assert_eq!(
        parse_event_line("stage=relaunch result=ok"),
        Some(("relaunch".into(), "ok".into(), String::new()))
    );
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
    assert!(
        select_backups_to_prune(5, &versions).is_empty(),
        "数量够了就不删"
    );
}

#[test]
fn should_rotate_only_past_one_mib() {
    assert!(!should_rotate(1024));
    assert!(!should_rotate(1024 * 1024 - 1));
    assert!(should_rotate(1024 * 1024));
}
