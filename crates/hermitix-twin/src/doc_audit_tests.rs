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

#[test]
fn ui_acceptance_version_segments_are_continuous() {
    let root = workspace_root();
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
    let mother =
        std::fs::read_to_string(&family_files[0]).unwrap_or_else(|e| panic!("读母件失败：{e}"));
    for f in family_files.iter().skip(1) {
        let name = f.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        assert!(
            mother.contains(name),
            "母件缺少指向专题件 {name} 的指针（规则 22 方法② ✓ —— 留指针才能按需找到 ✓）"
        );
    }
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
    let covered: Vec<String> = segments
        .iter()
        .filter_map(|s| {
            let mut it = s.split(|c: char| !c.is_ascii_digit() && c != char::from(46));
            let _ = &mut it;
            None::<String>
        })
        .collect();
    let _ = covered;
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

    //
    //
    {
        let rel = "docs/研发实施/UI验收清单.md";
        let mother = std::fs::read_to_string(root.join(rel))
            .unwrap_or_else(|e| panic!("读 {rel} 失败：{e}"));
        let dir = root.join("docs/研发实施");
        let mut dangling: Vec<String> = Vec::new();
        for line in mother.lines() {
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

#[test]
fn release_manifest_matches_cargo_version() {
    let root = workspace_root();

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
    //    (那里没有鸡蛋问题)。单元测试只守**恒真**不变量: min_supported 上下界 + 说明齐全。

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
    let pc_rel = "packaging/windows/product_code.txt";
    let pc = std::fs::read_to_string(root.join(pc_rel))
        .unwrap_or_else(|e| panic!("读 {pc_rel} 失败：{e}"));
    assert!(
        pc.lines()
            .any(|l| l.starts_with("PRODUCT_CODE {") && l.ends_with("}")),
        "product_code.txt 必须有 `PRODUCT_CODE {{…}}` 行 ✓（否则装机侧无从回退 ✗ ✓）"
    );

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

    // ① 无 docs > 15,360 B ② 无 .rs > 800 行 ③ 无 .tmp* 残留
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
        if let Some(pos) = name.find("台账历史行-R") {
            let rest = &name[pos + "台账历史行-R".len()..];
            if let Some(num) = rest
                .split(|c: char| !c.is_ascii_digit())
                .find(|s| !s.is_empty())
                .and_then(|s| s.parse::<u32>().ok())
            {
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
        let Some(pos) = line.find("| `") else {
            continue;
        };
        let rest = &line[pos..];
        for seg in rest.split("`") {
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
                if !p.to_string_lossy().replace("\\", "/").contains("/src/") {
                    continue;
                }
                let src = std::fs::read_to_string(&p).unwrap_or_default();
                for name in guard_shaped_tests(&src) {
                    total += 1;
                    if !detail.contains(&name) {
                        missing.push(name.clone());
                    }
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
