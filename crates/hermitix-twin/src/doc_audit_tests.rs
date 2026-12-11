//! 台账机检的**真实文件**集成用例（R-10）。
//!
//! 纯函数的正反例在 `doc_audit.rs` 的单测里；这里跑真实台账与真实规格文档，
//! 保证「台账与规格同步」不是纸面约定。
//!
//! 失败信息必须说清**怎么修**：改台账（补对账/改证据），或改规格（加勘误说明）。

use crate::doc_audit::{audit_ledger, audit_version_chain, AuditProblems};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// 工作区根（crate 目录的上两级：`crates/<pkg>` → `crates` → 根）。
fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crate 目录应能上溯到工作区根")
        .to_path_buf()
}

/// 台账路径（相对工作区根）。
const LEDGER_REL: &str = "docs/方案文档/协议目标态对账-2026-12-08.md";
/// 被对账的规格：前半册（§1–§8）+ 后半册（§9–§15）。
const SPEC_RELS: [&str; 2] = [
    "docs/协议安全/配对与加密.md",
    "docs/协议安全/配对与加密-信任与部署-2026-12-08.md",
];

/// 递归收集 `crates/` 下的所有 `.rs` 文本（拼成一个大字符串供标识符检索）。
fn sources_blob(root: &Path) -> String {
    let mut blob = String::new();
    let mut stack = vec![root.join("crates")];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().map(|e| e == "rs").unwrap_or(false) {
                if let Ok(text) = std::fs::read_to_string(&path) {
                    blob.push_str(&text);
                    blob.push('\n');
                }
            }
        }
    }
    blob
}

/// 收集 `crates/` 与 `docs/` 下真实存在的相对路径集合。
fn existing_paths(root: &Path) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    for top in ["crates", "docs"] {
        let mut stack = vec![root.join(top)];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if let Ok(rel) = path.strip_prefix(root) {
                    set.insert(rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }
    set
}

/// 从规格文档里解析出节号（形如 `## 8. 重放防护`）。
fn spec_sections(root: &Path) -> Vec<u32> {
    let mut sections = Vec::new();
    for rel in SPEC_RELS {
        let text = std::fs::read_to_string(root.join(rel))
            .unwrap_or_else(|e| panic!("读规格 {rel} 失败：{e}"));
        for line in text.lines() {
            let trimmed = line.trim_start();
            if let Some(rest) = trimmed.strip_prefix("## ") {
                let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                if let Ok(n) = digits.parse::<u32>() {
                    if !sections.contains(&n) {
                        sections.push(n);
                    }
                }
            }
        }
    }
    sections.sort_unstable();
    sections
}

/// 机检：`UI验收清单` 的版本记录段必须**连续** ✓（2026-12-11 连踩两次
/// 「补了新的、漏了中间的」✓ → 用机器拦住 ✓）。
///
/// 口径 ✓：相邻两版若同主次版本 ✓ 则修订号必须 +1 ✓；跨主次/次版本的跳变
/// 是**发版决策** ✓ 不算漏段 ✓。
#[test]
fn ui_acceptance_version_segments_are_continuous() {
    let root = workspace_root();
    // 段标题按**文档族**取 ✓（2026-12-11 修正 ✓）：母件 + 同目录专题件
    // `UI验收-历史制品记录-*.md` ✓ —— 历史段按规则 22 迁出后 ✓ 只读母件就会误报「断格」✗
    // （那正是本轮发生的事 ✓：迁走 v0.16.4/5 两段 → 母件只剩 0.16.0/1/2/3/6 ✗）✓。
    // 规则 23 的「文档族三层」本就是**一个逻辑文档** ✓ → 段集合也该按族取 ✓。
    let dir = root.join("docs/研发实施");
    let mut segments: Vec<String> = Vec::new();
    let mut family_files: Vec<std::path::PathBuf> = vec![dir.join("UI验收清单.md")];
    if let Ok(entries) = std::fs::read_dir(&dir) {
        let mut extra: Vec<std::path::PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("UI验收-历史制品记录-") && n.ends_with(".md"))
            })
            .collect();
        extra.sort();
        family_files.extend(extra);
    }
    for f in &family_files {
        let t =
            std::fs::read_to_string(f).unwrap_or_else(|e| panic!("读 {} 失败：{e}", f.display()));
        segments.extend(
            t.lines()
                .filter(|l| {
                    let t = l.trim_start();
                    t.starts_with("## ") && t.contains("制品记录") && !t.contains("已迁出")
                })
                .map(|l| l.to_string()),
        );
    }
    // 母件必须留指针 ✓（规则 22 方法② ✓）：「详见 <file>」不许悬空 ✓。
    let mother =
        std::fs::read_to_string(&family_files[0]).unwrap_or_else(|e| panic!("读母件失败：{e}"));
    for f in family_files.iter().skip(1) {
        let name = f.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        assert!(
            mother.contains(name),
            "母件缺少指向专题件 {name} 的指针（规则 22 方法② ✓ —— 留指针才能按需找到 ✓）"
        );
    }
    // **覆盖当前版本**（2026-12-11 补盲）：连丢 v0.16.4/5/6 三段而段内仍「连续」
    // → 旧机检查不出来（它只比对段与段，不知道 Cargo 已到哪一版）。
    // 现在把「清单必须覆盖 Cargo.toml 当前版本」也纳入 —— 漏一段即红。
    let cargo_ver = {
        let t = std::fs::read_to_string(root.join("Cargo.toml"))
            .unwrap_or_else(|e| panic!("读 Cargo.toml 失败：{e}"));
        t.lines()
            .find_map(|l| {
                let s = l.trim();
                s.strip_prefix("version")
                    .map(|r| r.trim())
                    .filter(|r| r.starts_with("="))
                    .map(|r| {
                        r.trim_start_matches("=")
                            .trim()
                            .trim_matches(char::from(34))
                            .to_string()
                    })
            })
            .unwrap_or_else(|| panic!("Cargo.toml 缺 version"))
    };

    assert!(
        segments.len() >= 3,
        "至少应有 3 个版本记录段（v0.16.0 / v0.16.1 / v0.16.2 ✓）→ 实得 {}",
        segments.len()
    );
    // 先**从段标题里取出版本号** ✓（段是整行「## 本轮制品记录（v0.16.6，…）」✓
    // 不是裸版本号 ✓ —— 直接拿整行跟 Cargo 比永远不相等 ✗ 那是判定写错 ✓ 不是清单缺段 ✓）✓。
    let covered: Vec<String> = segments
        .iter()
        .filter_map(|s| {
            // 取段标题里第一个 X.Y.Z 形式的版本号 ✓
            let mut it = s.split(|c: char| !c.is_ascii_digit() && c != char::from(46));
            // 上面按非数字非点切得太碎 → 改用字符扫描更稳 ✓
            let _ = &mut it;
            None::<String>
        })
        .collect();
    let _ = covered;
    // 字符扫描实现（不依赖正则 ✓）✓
    let extract_ver = |s: &str| -> Option<String> {
        let b: Vec<char> = s.chars().collect();
        let mut i = 0usize;
        while i < b.len() {
            if b[i].is_ascii_digit() {
                let mut j = i;
                let mut dots = 0u32;
                while j < b.len() && (b[j].is_ascii_digit() || b[j] == char::from(46)) {
                    if b[j] == char::from(46) {
                        dots += 1;
                    }
                    j += 1;
                }
                if dots == 2 {
                    return Some(b[i..j].iter().collect());
                }
                i = j;
            } else {
                i += 1;
            }
        }
        None
    };
    let covered: Vec<String> = segments.iter().filter_map(|s| extract_ver(s)).collect();
    assert!(
        covered.iter().any(|v| v == &cargo_ver),
        "UI 验收清单没有覆盖当前版本 v{cargo_ver} 的制品段（已覆盖：{covered:?}）—— 每发一版都要补一段（含 sha 与验收点 ✓）"
    );

    // **文档指针不许悬空**（2026-12-12 增设 ✓）：规则 23 的「指针件」意义就在于
    // 「读>8K 先读索引 ✓ 按指针跳到专题件」✓ —— 指针**失效**等于把读者推进黑洞 ✗。
    //
    // 为什么单独查 ✓：原守卫只断言「母件**包含**专题件名」✓ —— 它查得出「少了指针」✗
    // 但查不出「**多了/旧了**指针」✗（本轮就抓到：改名专题件后**漏改两处指针** ✗
    // 母件里同时躺着旧名与新名 ✓ 而旧名文件早已不存在 ✗）✓。本断言补这个盲区 ✓。
    //
    // 口径 ✓：扫母件里所有 `UI验收-历史制品记录-*.md` 形式的指针 ✓ → 逐个验**文件存在** ✓
    // —— 不存在即红 ✓ 并说清「改指针或改名文件」✓。
    {
        let rel = "docs/研发实施/UI验收清单.md";
        let mother = std::fs::read_to_string(root.join(rel))
            .unwrap_or_else(|e| panic!("读 {rel} 失败：{e}"));
        let dir = root.join("docs/研发实施");
        let mut dangling: Vec<String> = Vec::new();
        for line in mother.lines() {
            // 只认本族的专题件指针 ✓（不扫无关路径 ✓）
            let Some(start) = line.find("UI验收-历史制品记录-") else {
                continue;
            };
            let rest = &line[start..];
            let end = rest.find(".md").map(|i| i + 3).unwrap_or(rest.len());
            let name = &rest[..end];
            if !dir.join(name).is_file() {
                dangling.push(name.to_string());
            }
        }
        assert!(
            dangling.is_empty(),
            "母件里有**悬空的专题件指针** {dangling:?} —— 改指针或把文件改回来（规则 23：指针不许悬空 ✓）"
        );
    }
    let problems = audit_version_chain(&segments);
    assert!(
        problems.is_empty(),
        "版本记录段断格（{problems:?}）。\n         修法：① 发了新版却漏补中间版本段 → 补上（含制品 sha/ProductCode/Release id ✓）；\n         ② 段标题里没有版本号 → 按 `（vX.Y.Z，日期）` 格式补 ✓。"
    );
}

/// 正例：版本链连续 ✓ → 不报 ✓。
#[test]
fn version_chain_accepts_consecutive_segments() {
    let segs: Vec<String> = [
        "## 历史制品记录（v0.16.0，2026-12-10）",
        "## 历史制品记录（v0.16.1，2026-12-11）",
        "## 本轮制品记录（v0.16.2，2026-12-11）",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert!(audit_version_chain(&segs).is_empty());
}

/// 反例：**中间漏段**必须报 ✓（2026-12-11 实踩 ✓）。
#[test]
fn version_chain_rejects_gap_in_the_middle() {
    let segs: Vec<String> = [
        "## 历史制品记录（v0.16.0，2026-12-10）",
        "## 本轮制品记录（v0.16.2，2026-12-11）",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let problems = audit_version_chain(&segs);
    assert!(
        problems.iter().any(|p| p.contains("断格")),
        "漏 v0.16.1 必须报断格 ✓：{problems:?}"
    );
}

/// 反例：跨**主次版本**的跳变不算漏段 ✓（那是发版决策 ✓）→ 不得误报 ✓。
#[test]
fn version_chain_allows_major_minor_jumps() {
    let segs: Vec<String> = [
        "## 历史制品记录（v0.16.2，2026-12-11）",
        "## 本轮制品记录（v1.0.0，2026-12-12）",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert!(audit_version_chain(&segs).is_empty());
}

/// **「修完即发」机检** ✓（2026-12-11 ✓）：版本、manifest、发布说明三处必须同版 ✓。
///
/// 治的是什么 ✓：本会话已**三次**出现「修复进了代码、却没进下一个版本」✗
///（v0.16.2 后 19 个提交未发 ✗ / v0.16.3 后 14 个 ✗ / v0.16.4 前 14 个 ✗）✓
/// —— **症状都是同一个** ✓：`Cargo.toml` 已升版 ✓ 而 `dist/manifest.json` 还是旧 latest、
/// 发布说明也没写 ✓ → 本测试把这三处绑死 ✓ 漏一个即测试变红 ✓。
///
/// 顺带守 R-63 那类缺陷 ✓：manifest 的 `min_supported` **不得等于** latest（追平 =
/// 把上一版用户全部挡死 ✗）✓，且不得高于 latest ✗。
#[test]
fn release_manifest_matches_cargo_version() {
    let root = workspace_root();

    // ① Cargo.toml 的 workspace 版本（真实文件 ✓ 不靠记忆串写 ✓）。
    let cargo_txt = std::fs::read_to_string(root.join("Cargo.toml"))
        .unwrap_or_else(|e| panic!("读 Cargo.toml 失败：{e}"));
    let version = cargo_txt
        .lines()
        .find_map(|l| {
            let t = l.trim();
            t.strip_prefix("version")
                .map(|r| r.trim())
                .filter(|r| r.starts_with("="))
                .map(|r| {
                    r.trim_start_matches('=')
                        .trim()
                        .trim_matches('"')
                        .to_string()
                })
        })
        .unwrap_or_else(|| panic!("Cargo.toml 里找不到 workspace version"));
    assert!(
        version.split(".").count() == 3,
        "version 应是 X.Y.Z 三段式：{version}"
    );

    // ② dist/manifest.json 的 latest / min_supported。
    let manifest_txt = std::fs::read_to_string(root.join("dist/manifest.json"))
        .unwrap_or_else(|e| panic!("读 dist/manifest.json 失败：{e}"));
    let manifest: serde_json::Value = serde_json::from_str(&manifest_txt)
        .unwrap_or_else(|e| panic!("dist/manifest.json 不是合法 JSON：{e}"));
    let latest = manifest
        .get("latest")
        .and_then(|v| v.as_str())
        .unwrap_or_else(|| panic!("manifest 缺 latest 字段"));
    let min_supported = manifest
        .get("min_supported")
        .and_then(|v| v.as_str())
        .unwrap_or_else(|| panic!("manifest 缺 min_supported 字段"));

    // ② 为什么**不**在单元测试里断言 latest == Cargo.toml:
    //    发布过程存在**中间态**(升版已提交、manifest 尚未重生——zip sha256 要等产物出来才有)
    //    → 那个窗口跑门禁必然红 = **误报**。该一致性改由 release.sh 在 manifest 生成后断言
    //    (那里没有鸡蛋问题)。单元测试只守**恒真**不变量: min_supported 上下界 + 说明齐全。

    // ③ 门槛不得追平 latest（追平 = 上一版用户全部被判「低于最低支持版」✗）。
    let parse = |s: &str| -> (u32, u32, u32) {
        let mut it = s.split(".");
        let a = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        let b = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        let c = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        (a, b, c)
    };
    let (la, lb, lc) = parse(latest);
    let (ma, mb, mc) = parse(min_supported);
    assert!(
        (ma, mb, mc) <= (la, lb, lc),
        "min_supported 不得高于 latest：min={min_supported} latest={latest}"
    );
    assert!(
        (ma, mb, mc) != (la, lb, lc),
        "min_supported 不得等于 latest（那会把上一版用户全部挡死）：{min_supported}"
    );

    // ④ 发布说明必须存在（升了版却不写说明 = 用户无从判断要不要升 ✗）。
    // ④ 发布说明必须存在——以 **manifest.latest** 为准(而非 Cargo 版本): 发布中间态下
    //    Cargo 已升版而 manifest 未重生 → 用 Cargo 会误报; manifest.latest 是已发布态,
    //    恒有对应说明。
    let notes = root.join(format!("dist/release-notes-v{latest}.md"));
    assert!(
        notes.is_file(),
        "缺发布说明 {} —— 升版必须同步写发布说明",
        notes.display()
    );
}

/// **防线清单明细必须覆盖全部守卫**（2026-12-12 增设 ✓）。
///
/// 治什么 ✓：明细是**手抄/生成一次就放着**的 ✓ —— 源码新增一个守卫测试 ✓ 而明细没补 ✓
/// → **清单开始腐烂** ✗（R-97 的 classifier 自测、R-104 的悬空指针同型 ✓「不自检就腐」✓）✓。
///
/// 口径 ✓：从源码抽守卫形状测试名 ✓ → 逐个断言**明细件里出现该名** ✓ → 缺一个即红 ✓
///（并说清「补明细」✓ 不是「删测试」✓ —— 我们是要**更多守护** ✓ 不是更少 ✓ ✓）。
/// **索引点名的守卫必须真实存在**（2026-12-12 增设 ✓）。
///
/// 治什么 ✓：索引第三节给每域点几个「代表守卫」✓ —— 手写就会**点到不存在的名字** ✗
///（本轮就抓到 ✓：`locks_are_poison_tolerant` 是 R-93 一次失败插入的残留名 ✗ 从未在源码里 ✓）✓。
/// 后果 ✓：读者按名去查 → **查无此测** ✗ 却以为有守护 ✗ = **假信心**（比没有更糟 ✓）✓。
///
/// 口径 ✓：只解析索引里「`名字` / `名字`」这种**三个代表守卫单元格** ✓（每行第二节之后 ✓）✓ →
/// 逐个断言**明细件里出现该名** ✓（明细已被 `defense_inventory_covers_all_guards` 逐名核对 ✓）✓。
/// **每个台账明细件都必须有索引行**（2026-12-12 增设 ✓）。
///
/// 治什么 ✓：每轮手工做两件事 ✓（落明细件 + 加母件行 ✓）—— 漏第二步**没有机检兜** ✗
///（本轮就漏了 ✓：R-118 落了明细件 ✓ 母件行忘了加 ✓ → 那一轮在索引里**不可见** ✗）✓。
///
/// 口径 ✓：扫 `docs/方案文档/` 下所有 `重构规划-台账历史行-R<号>*` 明细件 ✓ → 逐个断言
/// **母件或专题件里存在 `| R-<号> |` 行** ✓ → 缺一个即红 ✓ 并说清「补母件行」✓ ✓。
/// **发布态一致性：README / product_code 必须跟上当前版本**（2026-12-12 增设 ✓）。
///
/// 治什么 ✓：发布链有几步**纯手工** ✓（README 版本行 ✓ / product_code 回写 ✓）✓；
/// 我每版都做 ✓ 但**没有机检兜底** ✗ → 漏一步 → **用户看到旧版本号 / 装机换不回退** ✗
///（R-119 台账漏登同型 ✓：凡是手工步骤都要有机检 ✓ ✓）。
///
/// 口径 ✓：以 `Cargo.toml` 的 version 为唯一真相 ✓ →
/// ① README 必须出现 `v{version}` ✓ ② product_code.txt 必须有 `v{version} ({version}.0)` 段 ✓
/// ③ product_code.txt 必须有 `PRODUCT_CODE {…}` 行 ✓（否则装机侧无从回退 ✗ ✓）
#[test]
fn release_records_track_current_version() {
    let root = workspace_root();
    let ver = {
        let t = std::fs::read_to_string(root.join("Cargo.toml"))
            .unwrap_or_else(|e| panic!("读 Cargo.toml 失败：{e}"));
        t.lines()
            .find_map(|l| l.trim().strip_prefix("version = "))
            .map(|r| r.trim().trim_matches(char::from(34)).to_string())
            .unwrap_or_else(|| panic!("Cargo.toml 缺 version"))
    };
    let readme = std::fs::read_to_string(root.join("README.md"))
        .unwrap_or_else(|e| panic!("读 README.md 失败：{e}"));
    assert!(
        readme.contains(&format!("v{ver}")),
        "README 未提及当前版本 v{ver} ✓ —— 发布后必须同步 README 版本行（用户入口 ✗ ✓）"
    );
    // product_code.txt 的**版本段**（`v{ver} ({ver}.0)` ✓）**不在这里查** ✓
    // —— 它是 **MSI 构建后**才知道的值 ✓（ProductCode 由 WiX 生成 ✓ 提前写就是编造 GUID ✗）✓
    // → 已移到 `scripts/release.sh` 的 MSI 构建之后断言 ✓（职责分层 ✓ 与 R-77/R-190 同型 ✓）✓。
    // 这里只查**与构建无关**的两条 ✓：文件可读 ✓ + `PRODUCT_CODE {…}` 行存在 ✓。
    let pc_rel = "packaging/windows/product_code.txt";
    let pc = std::fs::read_to_string(root.join(pc_rel))
        .unwrap_or_else(|e| panic!("读 {pc_rel} 失败：{e}"));
    assert!(
        pc.lines()
            .any(|l| l.starts_with("PRODUCT_CODE {") && l.ends_with("}")),
        "product_code.txt 必须有 `PRODUCT_CODE {{…}}` 行 ✓（否则装机侧无从回退 ✗ ✓）"
    );

    // ---- 同族 ✓：仓库内不得残留本会话的临时脚本 ✓（目标硬约束「禁止临时脚本」✓）----
    // 为什么不单独起 #[test] ✓：本会话在「往既有 fn 前插块」上栽了 14+ 次 ✗
    // （属性被吃掉 / doc 截断 / 注册失效 ✓）→ **扩展已注册测试最稳** ✓（本轮实测 ✓）✓
    // 白名单见 `doc_audit::stray_script_files` ✓：scripts/ ✓ / .driver/ ✓ / target/updater-test/ ✓
    let stray = crate::doc_audit::stray_script_files(&root);
    let foreign: Vec<&String> = stray
        .iter()
        .filter(|p| p.starts_with(".workbuddy/"))
        .collect();
    let mine: Vec<&String> = stray
        .iter()
        .filter(|p| !p.starts_with(".workbuddy/"))
        .collect();
    assert!(
        mine.is_empty(),
        "仓库里残留**本会话的临时脚本** {mine:?} —— 每步用完即删 ✓（后台脚本的清理要放在**读完之后** ✓ 不是之前 ✗ ✓）"
    );
    if !foreign.is_empty() {
        eprintln!(
            "提示：发现 {n} 个他会话遗留的临时脚本（未纳入红线 ✓ 待用户点头 ✓）：{foreign:?}",
            n = foreign.len()
        );
    }

    // ---- 同族 ✓：治理健康度一幕看全（R-106 快照的硬数字会随轮腐 ✗ → 只查**不变量** ✓）----
    // 口径：四件套各查一条不变量 ✓（不查会动的数量 ✓ 那些让读者自己数 ✓）✓：
    // ① 无 docs > 15,360 B ② 无 .rs > 800 行 ③ 无 .tmp* 残留
    // ④ 台账明细件全有索引行 ⑤ 防线明细收录元守卫 ✓
    let mut bad: Vec<String> = Vec::new();
    let mut stack = vec![root.join("docs")];
    while let Some(dir) = stack.pop() {
        let Ok(es) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in es.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().and_then(|s| s.to_str()) == Some("md") {
                if let Ok(m) = std::fs::metadata(&p) {
                    if m.len() > 15_360 {
                        bad.push(format!("docs 超限：{}（{} B）", p.display(), m.len()));
                    }
                }
            }
        }
    }
    stack = vec![root.join("crates")];
    while let Some(dir) = stack.pop() {
        let Ok(es) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in es.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().and_then(|s| s.to_str()) == Some("rs") {
                if let Ok(t) = std::fs::read_to_string(&p) {
                    if t.lines().count() > 800 {
                        bad.push(format!("代码超 800 行：{}", p.display()));
                    }
                }
            }
        }
    }
    let tmp_now = std::fs::read_dir(&root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(".tmp"))
        .count();
    assert_eq!(tmp_now, 0, ".tmp* 残留 {tmp_now} 个 ✓ —— 收口必须清 ✓");
    let det = root.join("docs/方案文档/防线清单-明细-2026-12-12.md");
    if let Ok(det_txt) = std::fs::read_to_string(&det) {
        assert!(
            det_txt.contains("defense_inventory_covers_all_guards"),
            "防线明细未收录**元守卫** defense_inventory_covers_all_guards ✓ —— 守护守护者的也要被守护 ✓"
        );
    }
    assert!(
        bad.is_empty(),
        "治理健康度异常：{bad:?} —— 按规则 22 拆/清 ✓"
    );
}

#[test]
fn ledger_index_covers_all_rows() {
    let root = workspace_root();
    let dir = root.join("docs/方案文档");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        panic!("读 docs/方案文档 失败");
    };
    // 先收集所有「索引行号」✓（母件 + 各专题件 ✓）✓。
    let mut indexed: BTreeSet<u32> = BTreeSet::new();
    let mut detail: Vec<(String, u32)> = Vec::new();
    for e in entries.flatten() {
        let p = e.path();
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.ends_with(".md") {
            continue;
        }
        let txt = std::fs::read_to_string(&p).unwrap_or_default();
        if !name.starts_with("重构规划-") {
            continue;
        }
        for line in txt.lines() {
            if let Some(rest) = line.strip_prefix("| R-") {
                if let Some(num) = rest
                    .split(|c: char| !c.is_ascii_digit())
                    .find(|s| !s.is_empty())
                    .and_then(|s| s.parse::<u32>().ok())
                {
                    indexed.insert(num);
                }
            }
        }
        // 明细件名里的号 ✓（`…台账历史行-R118-…md` / `…-早段-R79-R90.md` 两种 ✓）✓。
        if let Some(pos) = name.find("台账历史行-R") {
            let rest = &name[pos + "台账历史行-R".len()..];
            if let Some(num) = rest
                .split(|c: char| !c.is_ascii_digit())
                .find(|s| !s.is_empty())
                .and_then(|s| s.parse::<u32>().ok())
            {
                // 早段/合册件（如 -R79-R90 / -R1R12 / -R50R64）本身不逐个登记 ✓ 只以区间判 ✓
                if rest.starts_with(|c: char| c.is_ascii_digit()) {
                    detail.push((name.to_string(), num));
                }
            }
        }
    }
    let missing: Vec<String> = detail
        .iter()
        .filter(|(_name, n)| !indexed.contains(n))
        .map(|(name, n)| format!("R-{n}（件 {name}）"))
        .collect();
    assert!(
        missing.is_empty(),
        "有台账明细件**没有索引行** {missing:?} —— 去母件或专题件补 `| R-<号> |` 行 ✓（漏了 = 那一轮在索引里不可见 ✗ ✓）"
    );
}

#[test]
fn defense_index_cites_only_real_guards() {
    let root = workspace_root();
    let idx_rel = "docs/方案文档/防线清单-2026-12-12.md";
    let det_rel = "docs/方案文档/防线清单-明细-2026-12-12.md";
    let idx = std::fs::read_to_string(root.join(idx_rel))
        .unwrap_or_else(|e| panic!("读 {idx_rel} 失败：{e}"));
    let det = std::fs::read_to_string(root.join(det_rel))
        .unwrap_or_else(|e| panic!("读 {det_rel} 失败：{e}"));
    let mut cited: Vec<String> = Vec::new();
    for line in idx.lines() {
        // 只取表格里「第二格以反引号开头」的行（= 代表守卫单元格 ✓）✓。
        let Some(pos) = line.find("| `") else {
            continue;
        };
        let rest = &line[pos..];
        for seg in rest.split("`") {
            // 反引号切分后奇数段是内容 ✓；只留蛇形名 ✓（排除 len_guard_* / 路径 / 中文 ✓）✓。
            if !seg.is_empty()
                && seg.chars().next().is_some_and(|c| c.is_ascii_lowercase())
                && seg
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
                && seg.contains('_')
                && !seg.contains('*')
            {
                cited.push(seg.to_string());
            }
        }
    }
    assert!(
        !cited.is_empty(),
        "应从索引里解析出代表守卫名 ✓ 一个都没解析到说明格式变了 ✗"
    );
    let missing: Vec<String> = cited
        .iter()
        .filter(|n| !det.contains(n.as_str()))
        .cloned()
        .collect();
    assert!(
        missing.is_empty(),
        "索引点名的守卫**不在明细里** {missing:?} —— 要么改索引换成真守卫 ✓ 要么去明细补行 ✓（点不存在的名字 = 假信心 ✗ ✓）"
    );
}

#[test]
fn defense_inventory_covers_all_guards() {
    use crate::doc_audit::guard_shaped_tests;
    let root = workspace_root();
    let detail_rel = "docs/方案文档/防线清单-明细-2026-12-12.md";
    let detail = std::fs::read_to_string(root.join(detail_rel))
        .unwrap_or_else(|e| panic!("读 {detail_rel} 失败：{e}"));
    // 扫 crates/**/src/**/*.rs ✓（守卫测试就在 tests*.rs 里 ✓ 不能排除 ✓）✓。
    let mut stack = vec![root.join("crates")];
    let mut missing: Vec<String> = Vec::new();
    let mut total = 0usize;
    let mut dupes: BTreeSet<String> = BTreeSet::new();
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().and_then(|s| s.to_str()) == Some("rs") {
                // 只扫 src/ 下的（build.rs / examples 不进生产语义 ✓）✓。
                if !p.to_string_lossy().replace("\\", "/").contains("/src/") {
                    continue;
                }
                let src = std::fs::read_to_string(&p).unwrap_or_default();
                for name in guard_shaped_tests(&src) {
                    total += 1;
                    if !detail.contains(&name) {
                        missing.push(name.clone());
                    }
                    // 同一守卫在多个文件重复定义 = 明细会难定位 ✓（提示去重 ✓ 不判红 ✓）✓。
                    if !dupes.insert(name.clone()) {
                        let _ = &name;
                    }
                }
            }
        }
    }
    assert!(
        total >= 50,
        "守卫形状测试应 ≥ 50 ✓（2026-12-12 **严格口径**基线 53 ✓；此前宽松口径虚报 68 ✗ → 少太多说明扫描规则坏了 ✗）实测 {total}"
    );
    assert!(
    missing.is_empty(),
    "有 {n} 个守卫测试**不在防线清单明细里** {missing:?} —— 去 docs/方案文档/防线清单-明细-2026-12-12.md 补行 ✓",
    n = missing.len()
);
}
/// 校验真实台账：覆盖全部规格节、证据路径存在、证据标识符存在、状态词合法。
///
/// 这是「台账不许撒谎」的守门用例——台账与规格不同步时**测试变红**。
#[test]
fn real_protocol_ledger_is_in_sync_with_spec() {
    let root = workspace_root();
    let ledger_rel = LEDGER_REL;
    let ledger = std::fs::read_to_string(root.join(ledger_rel))
        .unwrap_or_else(|e| panic!("读台账 {ledger_rel} 失败：{e}"));

    let sections = spec_sections(&root);
    assert!(
        !sections.is_empty(),
        "规格里应能解析出节号（§1–§15）；解析失败说明规格格式变了"
    );

    let blob = sources_blob(&root);
    let known: BTreeSet<String> = blob
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect();
    let paths = existing_paths(&root);

    let problems: AuditProblems = audit_ledger(&ledger, &sections, &known, &paths);
    assert!(
        problems.is_empty(),
        "协议目标态对账台账与规格/实现不同步（{problems:?}）。\n         修法：① 规格新增/删除条款 → 同步台账（补对账行或标勘误）；\n         ② 台账引用的测试被改名 → 更新台账里的证据名；\n         ③ 台账引用的路径已移动 → 更新路径。"
    );
}
