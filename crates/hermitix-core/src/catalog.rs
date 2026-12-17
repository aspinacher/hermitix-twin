//! 应用目录（AppTile 数据链路②a）：用户「可串流应用」清单的类型、存储与 CRUD。
//!
//! 存储完全沿用仓库既有 JSON 范式（config.json / trust.json 同款）：
//! - 路径：`应用根/apps.json`（[`crate::paths::apps_json_path`]）；
//! - 原子写：同目录 `.tmp` + rename（对齐 [`crate::config::Config::save`] 的口径）；
//! - 目录不存在 / 文件缺失 / 内容损坏 → 一律按空目录处理，不报错。
//!
//! 本模块不做缓存：每个操作都「读盘 → 改 → 原子写回」，避免两个实例各持
//! 一份内存副本互相覆盖。进程内并发 add/remove/clear 由 [`WRITE_LOCK`]
//! 串行化，保证 id 不冲突、写入不丢（跨进程并发不在本期范围）。

use std::path::Path;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::{HermitixError, Result};

/// 应用名最大字符数（按 `chars()` 计，非字节）。
pub const APP_NAME_MAX: usize = 64;

/// 进程级写锁：add/remove/clear 都是「读→改→写」的 read-modify-write，
/// 单进程内并发操作必须串行，否则后写者会覆盖先写者的新增条目。
static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// 应用目录条目（apps.json 数组元素）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppEntry {
    /// 主机分配的唯一 id（`app-{n}` 形式；[`AppCatalog::add`] 自动生成并保证不冲突）。
    pub id: String,
    /// 显示名（非空，≤ [`APP_NAME_MAX`] 字符）。
    pub name: String,
    /// 可执行文件**绝对路径**（存在性不校验——用户可能从别的机器拷路径过来）。
    pub exe_path: String,
    /// 窗口标题匹配提示（串流端据此把已有窗口对应到本条目）。
    #[serde(default)]
    pub window_title_hint: Option<String>,
    /// 封面图路径（给了就必须是绝对路径；**文件可以暂不存在**，用户后补图）。
    #[serde(default)]
    pub artwork_path: Option<String>,
}

/// 封面图缺失（未设置或文件不存在）时返回 true。
///
/// [`AppCatalog::add`] 对缺图**不拒绝**（用户可能后补图）；UI 层用本函数
/// 决定是否显示「封面缺失」之类的提示——只警告，不拦截。
pub fn artwork_missing(entry: &AppEntry) -> bool {
    match &entry.artwork_path {
        Some(p) => !Path::new(p).exists(),
        None => true,
    }
}

/// add 入参校验：name 非空且 ≤ [`APP_NAME_MAX`] 字符；exe_path 非空且绝对路径；
/// artwork_path 若给必须绝对路径。校验失败一律 [`HermitixError::InvalidArgument`]。
fn validate_input(name: &str, exe_path: &str, artwork_path: Option<&str>) -> Result<()> {
    if name.trim().is_empty() {
        return Err(HermitixError::InvalidArgument("应用名不能为空".into()));
    }
    if name.chars().count() > APP_NAME_MAX {
        return Err(HermitixError::InvalidArgument(format!(
            "应用名不能超过 {APP_NAME_MAX} 个字符"
        )));
    }
    if exe_path.trim().is_empty() {
        return Err(HermitixError::InvalidArgument(
            "应用可执行文件路径不能为空".into(),
        ));
    }
    if !Path::new(exe_path).is_absolute() {
        return Err(HermitixError::InvalidArgument(format!(
            "应用可执行文件路径必须是绝对路径：{exe_path}"
        )));
    }
    if let Some(art) = artwork_path {
        if !Path::new(art).is_absolute() {
            return Err(HermitixError::InvalidArgument(format!(
                "封面图路径必须是绝对路径：{art}"
            )));
        }
    }
    Ok(())
}

/// 生成下一个空闲 id：`app-{n}`，n 取现有最大编号 + 1；极端情况下（id 非
/// 顺序生成导致有空洞）逐个试探直到不冲突。
fn next_free_id(apps: &[AppEntry]) -> String {
    let mut max_n: u64 = 0;
    for a in apps {
        if let Some(rest) = a.id.strip_prefix("app-") {
            if let Ok(n) = rest.parse::<u64>() {
                max_n = max_n.max(n);
            }
        }
    }
    let mut id = format!("app-{}", max_n + 1);
    while apps.iter().any(|a| a.id == id) {
        max_n += 1;
        id = format!("app-{}", max_n + 1);
    }
    id
}

/// 应用目录 CRUD。无状态单元结构体：所有数据都在 `应用根/apps.json`，
/// 每次操作现读现写（见模块注释）。
pub struct AppCatalog;

impl AppCatalog {
    /// 目录文件路径：`应用根/apps.json`（不保证可写）。
    pub fn path() -> std::path::PathBuf {
        crate::paths::apps_json_path()
    }

    /// 读取目录。目录不存在 / 文件缺失 / JSON 损坏一律回落空目录（不报错，
    /// 与 `Config::load` 的容错口径一致）；真实 IO 错误（如权限）才返回 Err。
    pub fn list() -> Result<Vec<AppEntry>> {
        let text = match std::fs::read_to_string(Self::path()) {
            Ok(t) => t,
            Err(_) => return Ok(Vec::new()),
        };
        Ok(serde_json::from_str(&text).unwrap_or_default())
    }

    /// 原子写回（同目录 `.tmp` + rename；rename 失败清掉临时文件，
    /// 与 [`crate::config::Config::save`] 同范式）。
    fn save(entries: &[AppEntry]) -> Result<()> {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| HermitixError::Config(e.to_string()))?
        }
        let text = serde_json::to_string_pretty(entries)
            .map_err(|e| HermitixError::Config(e.to_string()))?;
        let mut tmp = path.clone().into_os_string();
        tmp.push(".tmp");
        let tmp = std::path::PathBuf::from(tmp);
        std::fs::write(&tmp, &text).map_err(|e| HermitixError::Config(e.to_string()))?;
        if let Err(e) = std::fs::rename(&tmp, &path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(HermitixError::Config(format!("应用目录原子替换失败：{e}")));
        }
        Ok(())
    }

    /// 添加应用：校验 → 分配不冲突的 id（[`next_free_id`]）→ 写回 → 返回新条目。
    ///
    /// `artwork_path` 给了就必须是绝对路径，但**文件可以不存在**（缺图只警告
    /// 不拒绝，见 [`artwork_missing`]）。
    pub fn add(
        name: &str,
        exe_path: &str,
        window_title_hint: Option<String>,
        artwork_path: Option<String>,
    ) -> Result<AppEntry> {
        validate_input(name, exe_path, artwork_path.as_deref())?;
        let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut apps = Self::list()?;
        let entry = AppEntry {
            id: next_free_id(&apps),
            name: name.to_string(),
            exe_path: exe_path.to_string(),
            window_title_hint,
            artwork_path,
        };
        apps.push(entry.clone());
        Self::save(&apps)?;
        Ok(entry)
    }

    /// 按 id 删除：命中则删除并写回（true）；未命中静默返回 false（幂等删除，
    /// 对齐 `Config::remove_static_host` 的语义）。
    pub fn remove(id: &str) -> Result<bool> {
        let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut apps = Self::list()?;
        let before = apps.len();
        apps.retain(|a| a.id != id);
        if apps.len() == before {
            return Ok(false);
        }
        Self::save(&apps)?;
        Ok(true)
    }

    /// 清空目录（写回空数组）。
    pub fn clear() -> Result<()> {
        let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        Self::save(&[])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试间串行化 env 改动：`HERMITIX_DATA_DIR` 是进程级共享资源，
    /// 并发改它会互相污染（cargo test 同二进制多线程跑用例）。
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn test_dir(name: &str) -> std::path::PathBuf {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/catalog-test")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn restore_data_dir(prev: Option<std::ffi::OsString>) {
        match prev {
            Some(v) => std::env::set_var(crate::paths::DATA_DIR_ENV, v),
            None => std::env::remove_var(crate::paths::DATA_DIR_ENV),
        }
    }

    /// 在 target/ 下的隔离目录里跑 f（paths.rs `data_dir_env_override_wins`
    /// 同款 env 覆盖模式；目录用后即删，不污染仓库）。
    fn with_data_dir<T>(name: &str, f: impl FnOnce() -> T) -> T {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = test_dir(name);
        let prev = std::env::var_os(crate::paths::DATA_DIR_ENV);
        std::env::set_var(crate::paths::DATA_DIR_ENV, &dir);
        let out = f();
        restore_data_dir(prev);
        let _ = std::fs::remove_dir_all(&dir);
        out
    }

    /// 跨平台绝对路径样例（`current_dir()` 在任何平台都是绝对路径）。
    fn abs_exe(name: &str) -> String {
        std::env::current_dir()
            .unwrap()
            .join(name)
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn missing_dir_or_file_is_empty_catalog() {
        with_data_dir("missing", || {
            assert!(
                AppCatalog::list().unwrap().is_empty(),
                "目录/文件缺失 = 空目录，不报错"
            );
        });
    }

    #[test]
    fn add_and_list_roundtrip() {
        with_data_dir("roundtrip", || {
            let exe = abs_exe("game.exe");
            let e =
                AppCatalog::add("我的游戏", &exe, Some("Game Window".to_string()), None).unwrap();
            assert_eq!(e.id, "app-1");
            assert_eq!(e.name, "我的游戏");
            assert_eq!(e.exe_path, exe);
            assert_eq!(e.window_title_hint.as_deref(), Some("Game Window"));
            assert_eq!(e.artwork_path, None);
            assert_eq!(AppCatalog::list().unwrap(), vec![e]);
        });
    }

    #[test]
    fn remove_roundtrip_and_idempotent() {
        with_data_dir("remove", || {
            let a = AppCatalog::add("A", &abs_exe("a.exe"), None, None).unwrap();
            let b = AppCatalog::add("B", &abs_exe("b.exe"), None, None).unwrap();
            assert_eq!(AppCatalog::list().unwrap().len(), 2);
            assert!(AppCatalog::remove(&a.id).unwrap(), "命中必须返回 true");
            let rest = AppCatalog::list().unwrap();
            assert_eq!(rest, vec![b.clone()]);
            assert!(
                !AppCatalog::remove(&a.id).unwrap(),
                "重复删除必须静默 false"
            );
            assert_eq!(AppCatalog::list().unwrap(), vec![b]);
        });
    }

    #[test]
    fn persist_is_reloadable_and_atomic() {
        with_data_dir("persist", || {
            let e = AppCatalog::add("持久化", &abs_exe("p.exe"), None, Some(abs_exe("art.png")))
                .unwrap();
            // 重新读盘（不经过任何缓存）必须拿回同一条目。
            assert_eq!(AppCatalog::list().unwrap(), vec![e]);
            // 落盘内容是合法 JSON 数组，且原子写不留 .tmp 半成品。
            let text = std::fs::read_to_string(AppCatalog::path()).unwrap();
            let back: Vec<AppEntry> = serde_json::from_str(&text).expect("apps.json 必须可解析");
            assert_eq!(back.len(), 1);
            let mut tmp = AppCatalog::path().into_os_string();
            tmp.push(".tmp");
            assert!(
                !std::path::PathBuf::from(tmp).exists(),
                "不得留下 .tmp 半成品"
            );
        });
    }

    #[test]
    fn validation_rejects_bad_input() {
        with_data_dir("validation", || {
            let ok_exe = abs_exe("game.exe");
            let too_long = "名".repeat(65);
            let cases: Vec<(String, String, Option<String>)> = vec![
                (String::new(), ok_exe.clone(), None),
                ("   ".to_string(), ok_exe.clone(), None),
                (too_long, ok_exe.clone(), None),
                ("A".to_string(), String::new(), None),
                ("A".to_string(), "   ".to_string(), None),
                ("A".to_string(), "relative/game.exe".to_string(), None),
                ("A".to_string(), ok_exe.clone(), Some("art.png".to_string())),
            ];
            for (name, exe, art) in cases {
                let r = AppCatalog::add(&name, &exe, None, art.clone());
                assert!(
                    r.is_err(),
                    "必须拒绝: name={name:?} exe={exe:?} art={art:?}"
                );
            }
            // 边界：64 字符名合法；绝对路径但文件不存在的封面图不拒绝（缺图只警告）。
            assert!(AppCatalog::add(&"名".repeat(64), &ok_exe, None, None).is_ok());
            let e = AppCatalog::add("后补图", &ok_exe, None, Some(abs_exe("not-yet.png"))).unwrap();
            assert!(artwork_missing(&e), "文件不存在的封面图 = 缺失（警告信号）");
            assert!(AppCatalog::list().unwrap().iter().any(|a| a.id == e.id));
        });
    }

    #[test]
    fn data_dir_switch_isolates_catalogs() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir_a = test_dir("iso-a");
        let dir_b = test_dir("iso-b");
        let prev = std::env::var_os(crate::paths::DATA_DIR_ENV);
        std::env::set_var(crate::paths::DATA_DIR_ENV, &dir_a);
        AppCatalog::add("A 盘条目", &abs_exe("a.exe"), None, None).unwrap();
        std::env::set_var(crate::paths::DATA_DIR_ENV, &dir_b);
        assert!(
            AppCatalog::list().unwrap().is_empty(),
            "换 data dir 必须看不到旧目录的条目"
        );
        restore_data_dir(prev);
        let _ = std::fs::remove_dir_all(&dir_a);
        let _ = std::fs::remove_dir_all(&dir_b);
    }

    #[test]
    fn concurrent_adds_keep_ids_unique() {
        with_data_dir("concurrent", || {
            const N: usize = 8;
            let mut handles = Vec::new();
            for i in 0..N {
                handles.push(std::thread::spawn(move || {
                    AppCatalog::add(
                        &format!("并发{i}"),
                        &abs_exe(&format!("game{i}.exe")),
                        None,
                        None,
                    )
                }));
            }
            let mut ids: Vec<String> = Vec::new();
            for h in handles {
                ids.push(h.join().unwrap().unwrap().id);
            }
            let uniq: std::collections::HashSet<&String> = ids.iter().collect();
            assert_eq!(uniq.len(), N, "并发 add 的 id 不得冲突: {ids:?}");
            assert_eq!(
                AppCatalog::list().unwrap().len(),
                N,
                "并发写入必须全部落盘（写锁串行化，后写者不得覆盖先写者）"
            );
        });
    }
}
