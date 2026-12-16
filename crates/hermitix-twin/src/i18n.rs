//! 界面多语言（R2 P1，v0.6）：轻量词条表 + `tr!` 宏。
//!
//! 词条加载链（v0.6 方案 3.2，三层）：
//! 1. **应用目录 `locales/{code}.json` 按键覆盖**——存在即覆盖同键词条
//!    （社区翻译/用户自定义入口，零发布链改动；文件缺失 = 正常路径）；
//! 2. **内嵌当前语言表**（编译期 `include_str` 打进二进制，zh-CN 与 en 双表
//!    随包发布）——裸装/绿色环境无 locales 目录也能完整切换；
//! 3. 当前语言内嵌表缺键 → **回落 zh-CN 权威表**；再缺 → 返回键名原文并记
//!    warn（不 panic）。英文缺键回落中文是有意行为（P1 词条覆盖有限，
//!    见 v0.6 方案 3.2 分期）。
//!
//! 选型理由：词条量 P1 约 50 条（全量约 400 条内），JSON + 宏零外部工具链
//! （gettext 需 msgfmt/mo 编译链，不值得）；语言状态双层（P2）：线程显式覆盖
//! （thread_local `LANG`）优先，未显式设置的线程回落进程级 `PROCESS_LANG`
//! （`init()` 按配置写入）——后台线程（watch/io/runtime 等）的动态消息也按
//! 配置语言渲染，不再恒默认 zh。
//!
//! 术语豁免（不进词条表）：品牌名「Hermitix Twin」、协议键名（KeyA/F1/Numpad1）、
//! 厂商署名。

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

/// 支持的界面语言（P1 两档；后续语言 = 追加变体 + locales/{code}.json）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    /// 简体中文（默认；权威表语言）。
    ZhCn,
    /// English（P1 提供核心界面翻译）。
    En,
}

impl Lang {
    /// 设置页下拉的全集与顺序（简体中文在前 = 默认项）。
    pub const ALL: [Lang; 2] = [Lang::ZhCn, Lang::En];

    /// 语言代码（= 配置 `language` 字段值 = locales 文件名去扩展名）。
    pub fn code(self) -> &'static str {
        match self {
            Lang::ZhCn => "zh-CN",
            Lang::En => "en",
        }
    }

    /// 设置页下拉显示名（语言自称，不做翻译——语言选择器国际惯例）。
    pub fn label(self) -> &'static str {
        match self {
            Lang::ZhCn => "简体中文",
            Lang::En => "English",
        }
    }

    /// 未知/缺失代码一律回落 zh-CN（与 `default_language` 口径一致）。
    /// 刻意做前缀宽松匹配：`"en-US"`/`"en-GB"` 也归入英文，避免地区变体
    /// 代码让用户拿到中文界面。
    pub fn from_code(code: &str) -> Lang {
        let c = code.trim();
        if c == "en" || c.starts_with("en-") {
            Lang::En
        } else {
            Lang::ZhCn
        }
    }
}

thread_local! {
    /// 本线程显式设置的语言覆盖（UI 主线程/测试线程经 `set_lang` 写入；持久化由
    /// 设置页写 `config.language`）。None = 本线程从未显式设置 → 查词回落进程级
    /// `PROCESS_LANG`：后台线程（watch/io/runtime 等）不再恒默认 zh，动态消息按
    /// 进程语言渲染（P2 语言传播）。
    static LANG: Cell<Option<Lang>> = const { Cell::new(None) };
}

/// 进程级语言（`init()` 按配置写入；未 init 时默认 zh-CN，与历史行为一致）。
/// 编码 0=ZhCn / 1=En（`Lang` 无字段，`as u8` 即判别值）。跨线程共享故用原子量；
/// `set_lang` 刻意不写它——设置页切换只重设 UI 线程词条（并行测试隔离：多个
/// 测试线程各自 set_lang 互不干扰）；运行期切换向后台线程的传播不在本期。
static PROCESS_LANG: AtomicU8 = AtomicU8::new(0);

/// 进程级语言读取（未知值兜底 ZhCn，与 `Lang::from_code` 口径一致）。
fn process_lang() -> Lang {
    match PROCESS_LANG.load(Ordering::Relaxed) {
        1 => Lang::En,
        _ => Lang::ZhCn,
    }
}

/// 当前界面语言：本线程显式覆盖优先，未设置回落进程级语言。
pub fn lang() -> Lang {
    LANG.with(Cell::get).unwrap_or_else(process_lang)
}

/// 切换界面语言（设置页下拉回调调用；即时重设已登记控件文本见 ui.rs `apply_language`）。
pub fn set_lang(l: Lang) {
    LANG.with(|c| c.set(Some(l)));
}

/// 启动初始化（main.rs 在 UI 构建前调用）：按配置写进程级语言（后台线程动态
/// 消息随之按配置语言渲染，P2）+ 设当前线程语言 + 预加载应用目录覆盖表
/// （启动日志可预期，不在首个词条查询时才懒加载）。
pub fn init(default_code: &str) {
    let l = Lang::from_code(default_code);
    PROCESS_LANG.store(l as u8, Ordering::Relaxed);
    set_lang(l);
    let _ = overrides();
}

/// 内嵌词条表：语言代码 → JSON 文本（编译期打进二进制，随包发布）。
const EMBEDDED_JSON: &[(&str, &str)] = &[
    ("zh-CN", include_str!("../locales/zh-CN.json")),
    ("en", include_str!("../locales/en.json")),
];

/// 内嵌表（进程级惰性解析一次；解析失败=构建产物损坏，退化为键名直出）。
fn embedded() -> &'static HashMap<String, HashMap<String, String>> {
    static EMBEDDED: OnceLock<HashMap<String, HashMap<String, String>>> = OnceLock::new();
    EMBEDDED.get_or_init(|| {
        EMBEDDED_JSON
            .iter()
            .map(|(code, text)| {
                let table: HashMap<String, String> =
                    serde_json::from_str(text).unwrap_or_else(|e| {
                        tracing::error!("内嵌 {code} 词条表损坏（构建产物问题）：{e}");
                        HashMap::new()
                    });
                (code.to_string(), table)
            })
            .collect()
    })
}

/// 应用目录覆盖表：语言代码 → 键 → 文案（进程级加载一次）。
fn overrides() -> &'static HashMap<String, HashMap<String, String>> {
    static OVERRIDES: OnceLock<HashMap<String, HashMap<String, String>>> = OnceLock::new();
    OVERRIDES.get_or_init(|| {
        Lang::ALL
            .iter()
            .map(|l| (l.code().to_string(), load_override_file(l.code())))
            .collect()
    })
}

/// 读应用目录 `locales/{code}.json`。文件缺失 = 正常路径（静默）；
/// 存在但解析失败 = 记 warn 并整表忽略（绝不让坏文件打挂界面）。
fn load_override_file(code: &str) -> HashMap<String, String> {
    let path = hermitix_core::paths::app_data_dir()
        .join("locales")
        .join(format!("{code}.json"));
    let Ok(text) = std::fs::read_to_string(&path) else {
        return HashMap::new();
    };
    match serde_json::from_str::<HashMap<String, String>>(&text) {
        Ok(map) => {
            tracing::info!("已加载语言覆盖表 {}: {} 条词条", path.display(), map.len());
            map
        }
        Err(e) => {
            tracing::warn!(
                "语言覆盖表解析失败（整表忽略，使用内嵌表）: {} ({e})",
                path.display()
            );
            HashMap::new()
        }
    }
}

/// 词条查找：当前语言覆盖表 → 内嵌当前语言表 → 内嵌 zh-CN 权威表 → 键名原文。
/// 双表皆缺记 warn，不 panic。
pub fn tr(key: &str) -> String {
    let l = lang();
    if let Some(v) = overrides().get(l.code()).and_then(|m| m.get(key)) {
        return v.clone();
    }
    let tables = embedded();
    if let Some(v) = tables.get(l.code()).and_then(|m| m.get(key)) {
        return v.clone();
    }
    if let Some(v) = tables.get(Lang::ZhCn.code()).and_then(|m| m.get(key)) {
        return v.clone();
    }
    tracing::warn!("i18n 缺词条: {key}（语言 {}，回落键名原文）", l.code());
    key.to_string()
}

pub fn trf(key: &str, args: &[(&str, &str)]) -> String {
    let mut s = tr(key);
    for (k, v) in args {
        let ph = format!("{{{k}}}");
        if s.contains(&ph) {
            s = s.replace(&ph, v);
        }
    }
    s
}

/// 带参模板宏：`trf!("k", &[("a", "1")])`。
#[macro_export]
macro_rules! trf {
    ($key:expr, $args:expr) => {
        $crate::i18n::trf($key, $args)
    };
}

/// 词条查找宏：`tr!("btn.connect")` → 当前语言文案。
/// 键通常为字面量（语义 id 见 locales/zh-CN.json）；也接受 `&'static str`
/// 表达式——构建函数（nav_row/page_header/section_card）以键参数转发时用。
#[macro_export]
macro_rules! tr {
    ($key:expr) => {
        $crate::i18n::tr($key)
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lang_from_code_known_variants_and_unknown_fallback() {
        // 精确代码与地区变体都归入英文；未知/中文/空串一律回落 zh-CN。
        assert_eq!(Lang::from_code("en"), Lang::En);
        assert_eq!(Lang::from_code("en-US"), Lang::En);
        assert_eq!(Lang::from_code("zh-CN"), Lang::ZhCn);
        assert_eq!(Lang::from_code("zh-TW"), Lang::ZhCn);
        assert_eq!(Lang::from_code(""), Lang::ZhCn);
        assert_eq!(Lang::from_code("fr"), Lang::ZhCn);
    }

    #[test]
    fn embedded_tables_complete_and_lookup_fallback() {
        // 内嵌双表非空且可按语言索引（裸装无 locales 目录也能完整切换）。
        let tables = embedded();
        for l in Lang::ALL {
            let t = tables.get(l.code()).expect("内嵌表必须覆盖全部支持语言");
            assert!(!t.is_empty(), "{}/zh-CN 权威表必须随二进制携带", l.code());
            assert!(t.contains_key("nav.assist"));
        }
        // 双表皆缺 → 返回键名原文，不 panic。
        assert_eq!(tr!("__no_such_key__"), "__no_such_key__");
        // 已知键按当前语言返回（zh-CN 内嵌权威表）。
        assert_eq!(tr!("nav.assist"), "远程协助");
    }

    #[test]
    fn lang_switch_changes_lookup() {
        // thread_local 切换后查表跟随（UI 主线程语义；测试线程同样成立）。
        set_lang(Lang::En);
        assert_eq!(tr!("nav.assist"), "Remote Assist");
        set_lang(Lang::ZhCn);
        assert_eq!(tr!("nav.assist"), "远程协助");
    }

    #[test]
    fn background_thread_falls_back_to_process_lang() {
        // P2 语言传播：本测试线程显式设 En（线程级覆盖，不写进程级全局 →
        // 不干扰并行测试）；新起的后台线程未 set_lang，必须回落进程级语言
        // （测试无人调 init → 默认 zh-CN）：既非 P1 的硬编码 zh 默认，也不
        // 继承主线程覆盖。assert_ne 同时是测试隔离哨兵——若将来有测试调
        // init() 改了进程级语言，这里会立刻炸出来。
        set_lang(Lang::En);
        assert_eq!(lang(), Lang::En);
        let child = std::thread::spawn(lang).join().unwrap();
        assert_eq!(
            child,
            process_lang(),
            "后台线程未 set_lang 必须按进程级语言渲染（P2 语言传播）✓"
        );
        assert_ne!(
            child,
            Lang::En,
            "后台线程不得继承主线程的显式覆盖（P1 缺陷形态）✓"
        );
        // 后台线程显式 set_lang 时线程覆盖优先于进程级回落（与主线程语义一致）。
        let child2 = std::thread::spawn(|| {
            set_lang(Lang::En);
            lang()
        })
        .join()
        .unwrap();
        assert_eq!(child2, Lang::En, "后台线程显式覆盖必须优先于进程级回落 ✓");
    }

    #[test]
    fn en_missing_key_falls_back_to_zh() {
        // 方案 3.2「缺键回落中文」：英文表故意不含此键时回落中文而非英文残留。
        assert!(!embedded().get("en").unwrap().contains_key("test.only_zh"));
        set_lang(Lang::En);
        assert_eq!(tr!("test.only_zh"), "仅中文词条");
        set_lang(Lang::ZhCn);
    }
    #[test]
    fn trf_replaces_placeholders_and_falls_back() {
        set_lang(Lang::ZhCn);
        assert_eq!(trf("test.template", &[("name", "世界")]), "你好 世界");
        set_lang(Lang::En);
        assert_eq!(trf("test.template", &[("name", "world")]), "Hello world");
        assert_eq!(trf("test.template", &[]), "Hello {name}");
        assert_eq!(trf("__no_such_key__", &[]), "__no_such_key__");
        set_lang(Lang::ZhCn);
    }

    #[test]
    fn en_table_must_be_translated() {
        let en = embedded().get("en").unwrap();
        let bad: Vec<&String> = en
            .iter()
            .filter(|(k, v)| {
                !k.starts_with("test.") && v.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
            })
            .map(|(k, _)| k)
            .collect();
        assert!(
            bad.is_empty(),
            "en 表仍有未翻译的中文值 {bad:?}（R-168 P3 ✓）"
        );
    }

    #[test]
    fn locale_tables_must_have_same_keys() {
        let tables = embedded();
        let zh: std::collections::BTreeSet<&String> = tables.get("zh-CN").unwrap().keys().collect();
        let en: std::collections::BTreeSet<&String> = tables.get("en").unwrap().keys().collect();
        let only_zh: Vec<&String> = zh
            .difference(&en)
            .filter(|k| !k.starts_with("test."))
            .cloned()
            .collect();
        let only_en: Vec<&String> = en
            .difference(&zh)
            .filter(|k| !k.starts_with("test."))
            .cloned()
            .collect();
        assert!(
            only_zh.is_empty() && only_en.is_empty(),
            "i18n 双表键集合不一致 ✗ 仅 zh-CN 有 {only_zh:?} 仅 en 有 {only_en:?} —— 新词条须双表同时加 ✓（R-163 ✓）"
        );
    }
}
