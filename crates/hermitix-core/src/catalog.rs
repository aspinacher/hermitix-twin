//! 应用目录（AppTile 数据链路②a）：用户「可串流应用」清单的类型、存储与 CRUD。
//!
//! 存储完全沿用仓库既有 JSON 范式（config.json / trust.json 同款）：
//! - 路径：`应用根/apps.json`（[`crate::paths::apps_json_path`]）；
//! - 原子写：同目录 `.tmp` + rename（对齐 [`crate::config::Config::save`] 的口径）；
//! - 目录不存在 / 文件缺失 / 内容损坏 → 一律按空目录处理，不报错。
//!
//! P10-A（应用目录对齐 Moonlight · A 范围）：启动目标从「exe 绝对路径」升级为
//! 「完整启动命令」（[`AppEntry::command`]，可带参数/URI）+ 可选工作目录
//! （[`AppEntry::working_dir`]）。serde 向后兼容：旧文件（只有 `exe_path`）可直接
//! 加载——自定义 Deserialize 把 `exe_path` 值迁移进 `command`；`exe_path` 保留为
//! 弃用兼容镜像字段（线格式/②c 窗口匹配仍依赖），list_apps 线格式只做增量扩展。
//! 手动添加语义：目录无自动扫描检测（与 Moonlight 应用目录一致）。
//!
//! 本模块不做缓存：每个操作都「读盘 → 改 → 原子写回」，避免两个实例各持
//! 一份内存副本互相覆盖。进程内并发 add/remove/update/clear 由 [`WRITE_LOCK`]
//! 串行化，保证 id 不冲突、写入不丢（跨进程并发不在本期范围）。

use std::path::Path;
use std::sync::Mutex;

use serde::Serialize;

use crate::{HermitixError, Result};

/// 应用名最大字符数（按 `chars()` 计，非字节）。
pub const APP_NAME_MAX: usize = 64;

/// 进程级写锁：add/remove/update/clear 都是「读→改→写」的 read-modify-write，
/// 单进程内并发操作必须串行，否则后写者会覆盖先写者的新增条目。
static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// 应用目录条目（apps.json 数组元素）。
///
/// P10-A 字段语义：[`command`] 是启动目标主字段（完整命令，可带参数/URI）；
/// [`exe_path`] 是**弃用兼容镜像**（与 command 同值写入，见字段注记）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AppEntry {
    /// 主机分配的唯一 id（`app-{n}` 形式；[`AppCatalog::add`] 自动生成并保证不冲突）。
    pub id: String,
    /// 显示名（非空，≤ [`APP_NAME_MAX`] 字符）。
    pub name: String,
    /// 完整启动命令（非空；可带参数/URI，不再要求绝对路径——与 Moonlight 应用目录
    /// 口径一致）。P10-A 主字段：[`AppCatalog::add`] / [`AppCatalog::update`] 与
    /// [`exe_path`] 镜像同值写入；旧条目加载时由 `exe_path` 迁移而来（见自定义
    /// Deserialize）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// 工作目录（可选；给了必须绝对路径）。P10-A 新增；B 启动语义已落地：主机
    /// 启动条目进程时作为工作目录（hostcmd launch.rs launch_and_wait）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_dir: Option<String>,
    /// **弃用兼容镜像**（P10-A）：与 [`command`] 同值（add/update 同步写入）。
    /// 保留原因：① 线格式兼容——旧客户端解析 list_apps payload 依赖本字段，
    /// 去掉即破线（增量兼容原则）；② ②c 窗口匹配（window_capture 按进程 exe
    /// 路径比对）仍读本字段。新代码一律读写 [`command`]，本字段不得单独修改。
    pub exe_path: String,
    /// 窗口标题匹配提示（串流端据此把已有窗口对应到本条目）。
    #[serde(default)]
    pub window_title_hint: Option<String>,
    /// 封面图路径（给了就必须是绝对路径；**文件可以暂不存在**，用户后补图）。
    #[serde(default)]
    pub artwork_path: Option<String>,
}

impl<'de> serde::Deserialize<'de> for AppEntry {
    /// 自定义反序列化（P10-A 向后兼容迁移）：
    /// - `command` 缺失（旧文件/手工旧条目）→ 取 `exe_path` 值（旧字段即唯一来源）；
    /// - `command` 为空白串（手工误填）→ 同样回落 `exe_path`；
    /// - `working_dir` / 未知新增字段缺省 None；旧文件多出的未知字段静默忽略
    ///   （serde 默认宽松）；`exe_path` 保持必填（新旧写入方都携带，缺失按损坏
    ///   处理 → [`AppCatalog::list`] 容错口径不变）。
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        struct RawEntry {
            id: String,
            name: String,
            exe_path: String,
            #[serde(default)]
            command: Option<String>,
            #[serde(default)]
            working_dir: Option<String>,
            #[serde(default)]
            window_title_hint: Option<String>,
            #[serde(default)]
            artwork_path: Option<String>,
        }
        let raw = RawEntry::deserialize(deserializer)?;
        Ok(AppEntry {
            id: raw.id,
            name: raw.name,
            command: Some(
                raw.command
                    .filter(|c| !c.trim().is_empty())
                    .unwrap_or_else(|| raw.exe_path.clone()),
            ),
            working_dir: raw.working_dir,
            exe_path: raw.exe_path,
            window_title_hint: raw.window_title_hint,
            artwork_path: raw.artwork_path,
        })
    }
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

/// add/update 入参校验：name 非空且 ≤ [`APP_NAME_MAX`] 字符；command 非空
/// （P10-A：完整启动命令，不再要求绝对路径——URI/带参命令/相对名均合法，
/// 与 Moonlight 应用目录口径一致）；working_dir 若给必须绝对路径；
/// artwork_path 若给必须绝对路径。校验失败一律 [`HermitixError::InvalidArgument`]。
fn validate_input(
    name: &str,
    command: &str,
    working_dir: Option<&str>,
    artwork_path: Option<&str>,
) -> Result<()> {
    if name.trim().is_empty() {
        return Err(HermitixError::InvalidArgument("应用名不能为空".into()));
    }
    if name.chars().count() > APP_NAME_MAX {
        return Err(HermitixError::InvalidArgument(format!(
            "应用名不能超过 {APP_NAME_MAX} 个字符"
        )));
    }
    if command.trim().is_empty() {
        return Err(HermitixError::InvalidArgument("启动命令不能为空".into()));
    }
    if let Some(wd) = working_dir {
        if !Path::new(wd).is_absolute() {
            return Err(HermitixError::InvalidArgument(format!(
                "工作目录必须是绝对路径：{wd}"
            )));
        }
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
    /// P10-A：旧格式条目在反序列化时把 `exe_path` 迁移进 `command`（见自定义
    /// Deserialize），调用方拿到的条目 `command` 恒有值。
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
    /// `command` 为完整启动命令（P10-A，可带参数/URI）；`exe_path` 兼容镜像与
    /// `command` 同值写入。`working_dir` / `artwork_path` 给了就必须是绝对路径，
    /// 但**文件可以不存在**（缺图只警告不拒绝，见 [`artwork_missing`]）。
    pub fn add(
        name: &str,
        command: &str,
        working_dir: Option<String>,
        window_title_hint: Option<String>,
        artwork_path: Option<String>,
    ) -> Result<AppEntry> {
        validate_input(
            name,
            command,
            working_dir.as_deref(),
            artwork_path.as_deref(),
        )?;
        let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut apps = Self::list()?;
        let entry = AppEntry {
            id: next_free_id(&apps),
            name: name.to_string(),
            command: Some(command.to_string()),
            working_dir,
            // P10-A 兼容镜像：与 command 同值（线格式/②c 窗口匹配仍读 exe_path）。
            exe_path: command.to_string(),
            window_title_hint,
            artwork_path,
        };
        apps.push(entry.clone());
        Self::save(&apps)?;
        Ok(entry)
    }

    /// 按 id 更新条目（P10-A 编辑）：校验同 [`add`]；命中则整字段替换并写回
    /// （true）；未命中静默返回 false（幂等口径，与 [`remove`](Self::remove) 一致）。
    /// id 不可变；`command`/`exe_path` 镜像同步更新。
    pub fn update(
        id: &str,
        name: &str,
        command: &str,
        working_dir: Option<String>,
        window_title_hint: Option<String>,
        artwork_path: Option<String>,
    ) -> Result<bool> {
        validate_input(
            name,
            command,
            working_dir.as_deref(),
            artwork_path.as_deref(),
        )?;
        let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut apps = Self::list()?;
        let Some(target) = apps.iter_mut().find(|a| a.id == id) else {
            return Ok(false);
        };
        target.name = name.to_string();
        target.command = Some(command.to_string());
        target.working_dir = working_dir;
        target.exe_path = command.to_string();
        target.window_title_hint = window_title_hint;
        target.artwork_path = artwork_path;
        Self::save(&apps)?;
        Ok(true)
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
    /// 锁本体与 paths.rs 测试共享（同一把锁才互斥）：paths 测试每用例
    /// 多次解析路径，不持同把锁会读到半切换态的 env。
    use crate::paths::DATA_DIR_ENV_LOCK as ENV_LOCK;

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
            let e = AppCatalog::add(
                "我的游戏",
                &exe,
                None,
                Some("Game Window".to_string()),
                None,
            )
            .unwrap();
            assert_eq!(e.id, "app-1");
            assert_eq!(e.name, "我的游戏");
            assert_eq!(e.exe_path, exe);
            assert_eq!(
                e.command.as_deref(),
                Some(exe.as_str()),
                "P10-A：command 与 exe_path 镜像恒同值"
            );
            assert_eq!(e.working_dir, None);
            assert_eq!(e.window_title_hint.as_deref(), Some("Game Window"));
            assert_eq!(e.artwork_path, None);
            assert_eq!(AppCatalog::list().unwrap(), vec![e]);
        });
    }

    #[test]
    fn remove_roundtrip_and_idempotent() {
        with_data_dir("remove", || {
            let a = AppCatalog::add("A", &abs_exe("a.exe"), None, None, None).unwrap();
            let b = AppCatalog::add("B", &abs_exe("b.exe"), None, None, None).unwrap();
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
            let e = AppCatalog::add(
                "持久化",
                &abs_exe("p.exe"),
                None,
                None,
                Some(abs_exe("art.png")),
            )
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
            let ok_cmd = abs_exe("game.exe");
            let too_long = "名".repeat(65);
            let ok_wd = abs_exe("workdir");
            // (name, command, working_dir, artwork) 四元组：前三个拒绝用例 + 路径拒绝用例。
            let cases: Vec<(String, String, Option<String>, Option<String>)> = vec![
                (String::new(), ok_cmd.clone(), None, None),
                ("   ".to_string(), ok_cmd.clone(), None, None),
                (too_long, ok_cmd.clone(), None, None),
                ("A".to_string(), String::new(), None, None),
                ("A".to_string(), "   ".to_string(), None, None),
                (
                    "A".to_string(),
                    ok_cmd.clone(),
                    Some("relative/wd".to_string()),
                    None,
                ),
                (
                    "A".to_string(),
                    ok_cmd.clone(),
                    None,
                    Some("art.png".to_string()),
                ),
            ];
            for (name, cmd, wd, art) in cases {
                let r = AppCatalog::add(&name, &cmd, wd, None, art.clone());
                assert!(
                    r.is_err(),
                    "必须拒绝: name={name:?} cmd={cmd:?} wd/art={art:?}"
                );
            }
            // 边界：64 字符名合法；绝对路径但文件不存在的封面图不拒绝（缺图只警告）。
            assert!(AppCatalog::add(&"名".repeat(64), &ok_cmd, None, None, None).is_ok());
            let e = AppCatalog::add("后补图", &ok_cmd, None, None, Some(abs_exe("not-yet.png")))
                .unwrap();
            assert!(artwork_missing(&e), "文件不存在的封面图 = 缺失（警告信号）");
            assert!(AppCatalog::list().unwrap().iter().any(|a| a.id == e.id));
            // P10-A：command 不再要求绝对路径——相对名/带参命令/URI 均合法。
            assert!(AppCatalog::add("记事本", "notepad", None, None, None).is_ok());
            assert!(
                AppCatalog::add("带参命令", "game.exe --args --full", None, None, None,).is_ok()
            );
            assert!(AppCatalog::add("URI", "steam://rungameid/123", None, None, None).is_ok());
            // 工作目录：绝对路径合法（文件不存在也不拒绝，启动语义属 B 范围）。
            assert!(AppCatalog::add("带工作目录", &ok_cmd, Some(ok_wd), None, None).is_ok());
        });
    }

    /// P10-A 迁移实证：旧格式 apps.json（只有 exe_path，无 command/working_dir，
    /// 且含未来未知字段）必须可加载，exe_path 值迁移进 command；后续写回把旧
    /// 条目升级为新格式（command 落盘），exe_path 镜像保留。
    #[test]
    fn legacy_exe_path_migrates_into_command() {
        with_data_dir("legacy-migration", || {
            // 先 add 一次保证目录存在（apps.json 父目录已建）。
            AppCatalog::add("种子", &abs_exe("seed.exe"), None, None, None).unwrap();
            let legacy = r#"[
  {
    "id": "app-9",
    "name": "旧条目",
    "exe_path": "C:\\games\\old.exe",
    "window_title_hint": "Old Window",
    "artwork_path": null,
    "unknown_future_field": 42
  }
]"#;
            std::fs::write(AppCatalog::path(), legacy).unwrap();
            let apps = AppCatalog::list().unwrap();
            assert_eq!(apps.len(), 1, "旧格式 + 未知字段必须可加载（未知字段忽略）");
            let e = &apps[0];
            assert_eq!(e.id, "app-9");
            assert_eq!(e.name, "旧条目");
            assert_eq!(e.exe_path, "C:\\games\\old.exe");
            assert_eq!(
                e.command.as_deref(),
                Some("C:\\games\\old.exe"),
                "P10-A 迁移：旧 exe_path 必须落进 command"
            );
            assert_eq!(e.working_dir, None);
            assert_eq!(e.window_title_hint.as_deref(), Some("Old Window"));
            assert_eq!(e.artwork_path, None);
            // 再 add 触发写回：旧条目升级新格式（command 落盘 + 镜像保留）。
            AppCatalog::add("新条目", &abs_exe("new.exe"), None, None, None).unwrap();
            let text = std::fs::read_to_string(AppCatalog::path()).unwrap();
            let saved: Vec<serde_json::Value> = serde_json::from_str(&text).unwrap();
            assert_eq!(saved.len(), 2);
            assert_eq!(
                saved[0]["command"],
                serde_json::json!("C:\\games\\old.exe"),
                "旧条目写回必须带 command"
            );
            assert_eq!(
                saved[0]["exe_path"],
                serde_json::json!("C:\\games\\old.exe"),
                "exe_path 镜像必须保留（线格式兼容）"
            );
            assert_eq!(saved[1]["command"], saved[1]["exe_path"]);
        });
    }

    /// P10-A 新格式：command（带参）+ working_dir 全字段往返；线格式必须同时
    /// 携带 command/working_dir/exe_path（增量兼容——旧对端仍读 exe_path）。
    #[test]
    fn new_format_roundtrip_and_wire_shape() {
        with_data_dir("new-format", || {
            let wd = abs_exe("workdir");
            let e = AppCatalog::add(
                "带参游戏",
                "game.exe --args --full",
                Some(wd.clone()),
                Some("Game Window".to_string()),
                None,
            )
            .unwrap();
            let text = std::fs::read_to_string(AppCatalog::path()).unwrap();
            assert!(text.contains("\"command\""), "线格式必须带 command：{text}");
            assert!(
                text.contains("\"working_dir\""),
                "线格式必须带 working_dir：{text}"
            );
            assert!(
                text.contains("\"exe_path\""),
                "线格式必须保留 exe_path（旧对端兼容）：{text}"
            );
            // exe_path 镜像 = 完整命令（B 后窗口匹配按 command 解析出的程序路径，
            // 带参条目不再自然失配——见 hostcmd launch.rs）。
            assert_eq!(e.exe_path, "game.exe --args --full");
            assert_eq!(AppCatalog::list().unwrap(), vec![e]);
        });
    }

    /// P10-A 编辑：update 整字段替换（command/exe_path 镜像同步）、未命中幂等
    /// false、校验错拒绝、id 不变。
    #[test]
    fn update_roundtrip_and_idempotent() {
        with_data_dir("update", || {
            let e = AppCatalog::add("旧名", &abs_exe("old.exe"), None, None, None).unwrap();
            let wd = abs_exe("workdir");
            let ok = AppCatalog::update(
                &e.id,
                "新名",
                "new.exe --arg",
                Some(wd.clone()),
                Some("New Window".to_string()),
                None,
            )
            .unwrap();
            assert!(ok, "命中必须返回 true");
            let apps = AppCatalog::list().unwrap();
            assert_eq!(apps.len(), 1);
            let u = &apps[0];
            assert_eq!(u.id, e.id, "id 不可变");
            assert_eq!(u.name, "新名");
            assert_eq!(u.command.as_deref(), Some("new.exe --arg"));
            assert_eq!(u.exe_path, "new.exe --arg", "镜像必须同步");
            assert_eq!(u.working_dir.as_deref(), Some(wd.as_str()));
            assert_eq!(u.window_title_hint.as_deref(), Some("New Window"));
            // 未命中：幂等 false（与 remove 同口径）。
            assert!(!AppCatalog::update("app-999", "x", "y", None, None, None).unwrap());
            // 校验：空 command / 相对 working_dir 拒绝，且不落盘。
            assert!(AppCatalog::update(&e.id, "名", "   ", None, None, None).is_err());
            assert!(
                AppCatalog::update(&e.id, "名", "cmd", Some("rel/wd".into()), None, None).is_err()
            );
            assert_eq!(AppCatalog::list().unwrap(), vec![u.clone()]);
        });
    }

    #[test]
    fn data_dir_switch_isolates_catalogs() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir_a = test_dir("iso-a");
        let dir_b = test_dir("iso-b");
        let prev = std::env::var_os(crate::paths::DATA_DIR_ENV);
        std::env::set_var(crate::paths::DATA_DIR_ENV, &dir_a);
        AppCatalog::add("A 盘条目", &abs_exe("a.exe"), None, None, None).unwrap();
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
