//! 本地互信库（TOFU：Trust On First Use + v0.4.3 三级信任等级）。
//! 记录对端 X25519 **长期**公钥指纹；库键 = 指纹本身（跨连接稳定）。
//! 存于应用自身目录 `trust.json`（v0.3.2 起统一由 `hermitix_core::paths`
//! 解析——严禁 %TEMP% / 用户主目录；旧 ~/.config 由启动迁移接管），私钥永不入库。
//!
//! v0.4.3 互信机制修订（相对旧版的行为变化，均有意为之）：
//! - **库键统一为指纹**：旧版 `check(device_id, pubkey)` 的「设备 ID」在实践中
//!   就是指纹，双钥匙归一消除语义分裂。
//! - **`TrustCheck::Changed` 结构性不可达而被移除**：不同指纹 = 不同条目 = New。
//!   旧版「恒 New」的根因是握手用临时密钥（G-1/G-2），非键制问题；长期身份落地后
//!   指纹稳定， Trusted 可达、快速通道可行。指纹变化的设备按 New 处理——必须
//!   重新走完整 PIN 配对（30s 轮换，冒充者无当前 PIN，MITM 仍被阻断）；
//!   设计文档 v1.0 §4.4/§5.4/§6.2-3 的「Changed 硬失败」相应改写（见 v1.1 修订）。
//! - **原子写盘**（tmp + rename）：UI 删除线程与主机 accept 线程并发落账。

use hermitix_core::{HermitixError, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::PathBuf;

/// 信任等级（v0.4.3）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrustLevel {
    /// 互信：PIN 配对通过后双方各自落盘；可走免 PIN 快速通道（v0.4.3）。
    Mutual,
    /// 凭证登录授权（Phase 2 并入信任库；Phase 1 仅 UI 与授权记录合并展示）。
    Credential,
    /// v0.4.2 及更早的旧记录：仅展示，不参与免验判定（重连需配对码）。
    Legacy,
}

/// serde 缺省 = Legacy：旧 `trust.json`（无 level 字段）直接反序列化不报错。
impl Default for TrustLevel {
    fn default() -> Self { TrustLevel::Legacy }
}

impl TrustLevel {
    /// 设备页徽标文案（UI 单点映射）。
    pub fn label(self) -> &'static str {
        match self {
            TrustLevel::Mutual => "互信",
            TrustLevel::Credential => "凭证",
            TrustLevel::Legacy => "旧版记录",
        }
    }

    /// 是否非互信等级（重连需要配对码）——Legacy/凭证均不走快速通道。
    pub fn needs_pin_on_reconnect(self) -> bool {
        !matches!(self, TrustLevel::Mutual)
    }
}

/// 单条信任记录（key = 指纹）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrustedDevice {
    /// 公钥 SHA256 指纹（前 16 字节 hex）= 库键。
    pub fingerprint: String,
    /// 设备展示名（仅展示；对端改名不改变信任判定）。
    pub name: String,
    /// 首次 PIN 配对成功的 Unix 秒。
    pub first_seen: u64,
    /// 最近一次成功认证（PIN 或快速通道）Unix 秒；旧库缺省 0 → 取 first_seen。
    #[serde(default)]
    pub last_verified: u64,
    /// 信任等级；旧库缺省 Legacy。
    #[serde(default)]
    pub level: TrustLevel,
    /// 凭证登录账号（永不存密码）。
    #[serde(default)]
    pub user: Option<String>,
}

impl TrustedDevice {
    /// 展示用「最近验证时间」：旧记录无 last_verified（=0）时回落 first_seen。
    pub fn verified_at(&self) -> u64 {
        if self.last_verified == 0 { self.first_seen } else { self.last_verified }
    }

    /// 是否互信等级（快速通道资格）。
    pub fn is_mutual(&self) -> bool {
        matches!(self.level, TrustLevel::Mutual)
    }
}

/// 信任校验结果（库键 = 指纹）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustCheck {
    /// 首次见到的公钥（必须完整 PIN 配对）。
    New,
    /// 已有该指纹记录（等级另看 [`TrustStore::is_mutually_trusted`]）。
    Trusted,
}

/// 本地互信库。
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct TrustStore {
    /// key = 公钥指纹，value = 信任记录。
    devices: HashMap<String, TrustedDevice>,
}

/// 信任库写入进程锁（v0.4.3）：同一安装可能同时以 host 与 client 双角色
/// 运行（本应用二者合一），两侧 accept/connect 会并发落账**同一个**
/// trust.json——「读-改-写」无原子性，后写者的整文件替换会丢先写者的
/// 条目（集成测试实证：两条 Mutual 只剩一条）。锁内重读合并再原子替换，
/// 杜绝丢更新；读路径不受影响（原子 rename 保证读者不见半文件）。
static WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl TrustStore {
    /// 信任库文件路径：应用自身目录 `trust.json`。
    pub fn path() -> PathBuf {
        hermitix_core::paths::trust_path()
    }

    /// 加载；损坏或不存在时返回空库（安全默认）。
    pub fn load() -> Self {
        std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// 计算公钥指纹（SHA256 前 16 字节 hex，32 字符）。
    pub fn fingerprint(pubkey: &[u8; 32]) -> String {
        let digest = Sha256::digest(pubkey);
        digest[..16].iter().map(|b| format!("{b:02x}")).collect()
    }

    /// 校验设备公钥：命中记录 → Trusted；否则 New。
    pub fn check(&self, pubkey: &[u8; 32]) -> TrustCheck {
        if self.devices.contains_key(&Self::fingerprint(pubkey)) {
            TrustCheck::Trusted
        } else {
            TrustCheck::New
        }
    }

    /// 该公钥是否**互信**（Mutual）——快速通道的资格判定（客户端请求依据 +
    /// 主机放行依据，两侧同一把尺）。
    pub fn is_mutually_trusted(&self, pubkey: &[u8; 32]) -> bool {
        self.devices
            .get(&Self::fingerprint(pubkey))
            .is_some_and(TrustedDevice::is_mutual)
    }

    /// 本机是否有与该**设备名**匹配的 Mutual 记录。仅作客户端「是否申请快速
    /// 通道」的 UX 判据（名称不参与安全决策——权威判定在主机侧按公钥查库）。
    pub fn has_mutual_named(&self, name: &str) -> bool {
        self.devices
            .values()
            .any(|d| d.is_mutual() && d.name == name)
    }

    /// 配对成功后的双向落账（幂等，替代旧 `trust()`）：
    /// - 不存在：插入 Mutual（first_seen = last_verified = now）；
    /// - 已存在：保持 first_seen，刷新 name/last_verified，等级升为 Mutual。
    ///
    /// 锁内重读合并（见 [`WRITE_LOCK`]）：调用方手里这份可能是旧快照，
    /// 直接存会覆盖其他线程的落账。
    pub fn mark_mutual(&mut self, pubkey: &[u8; 32], name: &str) -> Result<()> {
        let fp = Self::fingerprint(pubkey);
        let now = now_secs();
        let record_name = name.to_string();
        self.mutate_locked(|devices| {
            match devices.get_mut(&fp) {
                Some(entry) => {
                    entry.name = record_name.clone();
                    entry.last_verified = now;
                    entry.level = TrustLevel::Mutual;
                }
                None => {
                    devices.insert(
                        fp.clone(),
                        TrustedDevice {
                            fingerprint: fp.clone(),
                            name: record_name.clone(),
                            first_seen: now,
                            last_verified: now,
                            level: TrustLevel::Mutual,
                            user: None,
                        },
                    );
                }
            }
            true
        })?;
        Ok(())
    }

    /// 快速通道成功后刷新「最近验证时间」（不动等级与首见时间）。
    /// 返回记录是否存在；命中才写盘（锁内重读合并并发落账）。
    pub fn touch_verified(&mut self, pubkey: &[u8; 32]) -> Result<bool> {
        let fp = Self::fingerprint(pubkey);
        self.mutate_locked(|devices| {
            if let Some(entry) = devices.get_mut(&fp) {
                entry.last_verified = now_secs();
                true
            } else {
                false
            }
        })
    }

    /// 撤销（删除）一条互信记录（按指纹 = 设备页条目的 key）。返回是否确实
    /// 删除了一条。删除后下次连接按 New 重新走完整 PIN 配对；对端连本机时
    /// 其快速通道请求不再被确认（双向失效）。锁内重读后落盘。
    pub fn untrust(&mut self, fingerprint: &str) -> Result<bool> {
        let fp = fingerprint.to_string();
        self.mutate_locked(|devices| devices.remove(&fp).is_some())
    }

    /// 锁内「重读 → 改 → 原子替换」：改动发生才写盘，并把落盘结果同步回
    /// `self`（保持 `&mut self` 契约：调用方之后看到的即盘上最新）；
    /// 无改动（如撤销未知设备）不写盘——纯内存快照的调用方视图原样保留。
    /// 返回是否有改动。
    fn mutate_locked(
        &mut self,
        f: impl Fn(&mut HashMap<String, TrustedDevice>) -> bool,
    ) -> Result<bool> {
        let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut fresh: TrustStore = Self::load();
        let changed = f(&mut fresh.devices);
        if changed {
            fresh.save()?;
            self.devices = fresh.devices;
        }
        Ok(changed)
    }

    /// 原子保存：先写 `trust.json.tmp` 再 rename 覆盖——修并发/崩溃半文件
    /// （UI 删除线程与主机 accept 线程并发落账，v0.4.3）。
    pub fn save(&self) -> Result<()> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| HermitixError::Config(format!("创建信任库目录失败: {e}")))?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| HermitixError::Config(format!("信任库序列化失败: {e}")))?;
        let mut tmp = path.clone().into_os_string();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        std::fs::write(&tmp, &json)
            .map_err(|e| HermitixError::Config(format!("写入信任库临时文件失败: {e}")))?;
        if let Err(e) = std::fs::rename(&tmp, &path) {
            let _ = std::fs::remove_file(&tmp); // 不留半成品临时文件
            return Err(HermitixError::Config(format!("信任库原子替换失败: {e}")));
        }
        Ok(())
    }

    /// 已知设备数量。
    pub fn len(&self) -> usize { self.devices.len() }

    /// 是否为空。
    pub fn is_empty(&self) -> bool { self.devices.is_empty() }

    /// 枚举全部互信设备（v0.4.0 设备页数据源）：(设备 ID = 公钥指纹, 记录)。
    /// 按首次信任时间升序（老设备在前）；UI 列表展示与「直接连接」据此构建。
    /// 同一毫秒内连续信任（同一批次测试/快速重连）时间戳相同，
    /// 用指纹（key）做稳定的次级排序——否则枚举顺序不确定，UI 会随机跳动。
    pub fn entries(&self) -> Vec<(String, TrustedDevice)> {
        let mut out: Vec<_> = self
            .devices
            .iter()
            .map(|(id, t)| (id.clone(), t.clone()))
            .collect();
        out.sort_by(|a, b| {
            a.1.first_seen
                .cmp(&b.1.first_seen)
                .then_with(|| a.0.cmp(&b.0))
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hermitix_core::paths::DATA_DIR_ENV;

    fn pubkey(seed: u8) -> [u8; 32] { [seed; 32] }

    // 2026-11-30 「客厅主机」预置数据事故修复后纪律：状态机/枚举类断言一律
    // 内存构造（serde_json::from_str，同 IT-10/config.rs 模式）；唯一需要落盘
    // 覆盖的持久化用例走 HERMITIX_DATA_DIR 隔离临时目录（paths 总闸文档钦定的
    // 测试逃生门），与 identity.rs 的落盘用例共用 crate::TEST_DATA_DIR_LOCK
    // 串行（进程级环境变量禁并行）。新增单测禁止再调用任何会写用户数据路径的 API。

    #[test]
    fn trust_check_new_then_trusted() {
        // 纯内存：无记录 → New；指纹命中 → Trusted（库键=指纹，双钥匙归一）。
        let k = pubkey(7);
        assert_eq!(TrustStore::default().check(&k), TrustCheck::New);
        let store: TrustStore = serde_json::from_str(&format!(
            r#"{{"devices":{{"{}":{{"fingerprint":"{}","name":"自测主机","first_seen":0}}}}}}"#,
            TrustStore::fingerprint(&k),
            TrustStore::fingerprint(&k),
        ))
        .unwrap();
        assert_eq!(store.check(&k), TrustCheck::Trusted);
        assert_eq!(store.check(&pubkey(9)), TrustCheck::New, "不同指纹即新设备");
    }

    #[test]
    fn fingerprint_stable_and_distinct() {
        assert_eq!(TrustStore::fingerprint(&pubkey(1)), TrustStore::fingerprint(&pubkey(1)));
        assert_ne!(TrustStore::fingerprint(&pubkey(1)), TrustStore::fingerprint(&pubkey(2)));
        assert_eq!(TrustStore::fingerprint(&pubkey(1)).len(), 32);
    }

    #[test]
    fn legacy_json_defaults_to_legacy_level() {
        // 旧库 JSON（无 level / last_verified / user 字段）必须直接反序列化：
        // level=Legacy（不参与免验）、verified_at 回落 first_seen。
        let k = pubkey(3);
        let store: TrustStore = serde_json::from_str(&format!(
            r#"{{"devices":{{"{}":{{"fingerprint":"{}","name":"旧主机","first_seen":1700000000}}}}}}"#,
            TrustStore::fingerprint(&k),
            TrustStore::fingerprint(&k),
        ))
        .unwrap();
        let entry = &store.entries()[0].1;
        assert_eq!(entry.level, TrustLevel::Legacy);
        assert_eq!(entry.verified_at(), 1700000000, "旧记录 verified_at = first_seen");
        assert!(!store.is_mutually_trusted(&k), "Legacy 不得免验");
        assert!(TrustLevel::Legacy.needs_pin_on_reconnect());
    }

    #[test]
    fn entries_returns_all_trusted_devices_sorted_by_first_seen() {
        // 内存构造（不落盘）；时间戳取同值——同秒批量信任也按设备 ID tiebreak 稳定。
        let store: TrustStore = serde_json::from_str(&format!(
            r#"{{"devices":{{
                "dev-b":{{"fingerprint":"{}","name":"主机B","first_seen":100}},
                "dev-a":{{"fingerprint":"{}","name":"主机A","first_seen":100}}
            }}}}"#,
            TrustStore::fingerprint(&pubkey(2)),
            TrustStore::fingerprint(&pubkey(1)),
        ))
        .unwrap();
        let entries = store.entries();
        assert_eq!(entries.len(), 2, "枚举应覆盖全部互信设备");
        assert_eq!(entries[0].0, "dev-a", "时间相同按设备 ID tiebreak 稳定排序");
        assert_eq!(entries[1].1.name, "主机B");
    }

    #[test]
    fn mark_mutual_upgrades_legacy_and_is_idempotent_in_isolated_dir() {
        // 隔离目录内实测 mark_mutual 本体：预置一份**旧版** trust.json
        // （Legacy、无 level 字段）→ load → mark_mutual → 断言保持 first_seen、
        // 升级 Mutual、刷新 name；二次调用幂等（first_seen 不变）。
        let _guard = crate::TEST_DATA_DIR_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!(
            "hermitix-mark-ut-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var(DATA_DIR_ENV, &dir);

        let k = pubkey(5);
        let fp = TrustStore::fingerprint(&k);
        std::fs::write(
            TrustStore::path(),
            format!(
                r#"{{"devices":{{"{fp}":{{"fingerprint":"{fp}","name":"老名字","first_seen":100}}}}}}"#
            ),
        )
        .unwrap();

        let mut store = TrustStore::load();
        assert!(!store.is_mutually_trusted(&k), "旧记录默认 Legacy 不免验");
        store.mark_mutual(&k, "新名字").unwrap();
        let entry = TrustStore::load().entries()[0].1.clone();
        assert_eq!(entry.first_seen, 100, "mark_mutual 保持 first_seen");
        assert_eq!(entry.level, TrustLevel::Mutual, "Legacy → Mutual 升级");
        assert_eq!(entry.name, "新名字", "设备名随配对刷新");

        // 幂等：二次 mark_mutual 不动 first_seen，等级保持 Mutual。
        let before = entry;
        TrustStore::load().mark_mutual(&k, "新名字").unwrap();
        let after = TrustStore::load().entries()[0].1.clone();
        assert_eq!(after.first_seen, before.first_seen, "幂等：first_seen 不变");
        assert_eq!(after.level, TrustLevel::Mutual);
        assert!(after.last_verified >= before.last_verified, "last_verified 只进不退");

        std::env::remove_var(DATA_DIR_ENV);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn has_mutual_named_matches_only_mutual_entries() {
        let store: TrustStore = serde_json::from_str(
            r#"{"devices":{"fp-a":{"fingerprint":"fp-a","name":"主机甲","first_seen":1,"level":"Mutual"},"fp-b":{"fingerprint":"fp-b","name":"主机乙","first_seen":2}}}"#,
        )
        .unwrap();
        assert!(store.has_mutual_named("主机甲"), "Mutual 同名命中");
        assert!(!store.has_mutual_named("主机乙"), "Legacy 不命中");
        assert!(!store.has_mutual_named("不存在"), "无记录不命中");
    }

    #[test]
    fn untrust_unknown_device_is_noop() {
        // 未知设备：返回 false 且不写盘（成功路径的 save 由持久化用例覆盖）。
        let mut store: TrustStore = serde_json::from_str(
            r#"{"devices":{"dev-a":{"fingerprint":"aa","name":"主机A","first_seen":1}}}"#,
        )
        .unwrap();
        assert!(!store.untrust("不存在").unwrap(), "不存在的设备返回 false");
        assert_eq!(store.entries().len(), 1, "未命中不得改动信任库");
    }

    #[test]
    fn persist_and_untrust_roundtrip_in_isolated_data_dir() {
        // 唯一落盘用例：HERMITIX_DATA_DIR（paths 总闸钦定的测试逃生门）指到
        // 临时目录，覆盖 mark_mutual→save→load 往返、原子保存无残留 tmp、
        // touch_verified 与 untrust 成功路径，结束后恢复环境变量。
        // 与 identity.rs 落盘用例共用 TEST_DATA_DIR_LOCK 串行（防环境变量竞态）。
        let _guard = crate::TEST_DATA_DIR_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!(
            "hermitix-trust-ut-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var(DATA_DIR_ENV, &dir);

        let k = pubkey(7);
        let mut store = TrustStore::default();
        store.mark_mutual(&k, "回环自测").unwrap();
        let path = TrustStore::path();
        assert!(path.starts_with(&dir), "必须写在隔离目录内: {path:?}");
        assert!(path.is_file(), "mark_mutual 后应落盘");
        assert!(!path.with_extension("json.tmp").exists(), "原子保存不得残留 tmp");

        let mut reloaded = TrustStore::load();
        assert_eq!(reloaded.check(&k), TrustCheck::Trusted, "save→load 往返一致");
        assert!(reloaded.is_mutually_trusted(&k), "等级应为 Mutual");
        assert!(reloaded.touch_verified(&k).unwrap(), "存在条应刷新成功");
        assert!(!reloaded.touch_verified(&pubkey(8)).unwrap(), "未知公钥返回 false 且不写盘");
        assert!(reloaded.untrust(&TrustStore::fingerprint(&k)).unwrap(), "存在的设备应删除成功");
        assert!(!reloaded.untrust(&TrustStore::fingerprint(&k)).unwrap(), "二次删除返回 false");
        assert!(!reloaded.untrust("不存在").unwrap(), "未知设备返回 false");
        assert_eq!(TrustStore::load().entries().len(), 0, "untrust 后落盘生效");

        std::env::remove_var(DATA_DIR_ENV);
        let _ = std::fs::remove_dir_all(&dir);
    }
}