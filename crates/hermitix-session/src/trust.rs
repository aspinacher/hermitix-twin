//! 本地信任库（TOFU：Trust On First Use）。
//! 记录对端 X25519 公钥指纹；重连时比对，不一致则判定为潜在中间人。
//! 存于应用自身目录 `trust.json`（v0.3.2 起统一由 `hermitix_core::paths`
//! 解析——严禁 %TEMP% / 用户主目录；旧 ~/.config 由启动迁移接管），私钥永不入库。

use hermitix_core::{HermitixError, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::PathBuf;

/// 单条信任记录。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrustedDevice {
    /// 公钥 SHA256 指纹（前 16 字节 hex）。
    pub fingerprint: String,
    /// 设备展示名。
    pub name: String,
    /// 首次信任时间（Unix 秒）。
    pub first_seen: u64,
}

/// 信任校验结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustCheck {
    /// 首次见到的设备（可 TOFU 信任）。
    New,
    /// 已信任且指纹一致。
    Trusted,
    /// 设备 ID 已信任但公钥变了（疑似中间人）。
    Changed { expected: String, got: String },
}

/// 本地信任库。
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct TrustStore {
    /// key = 设备稳定 ID，value = 信任记录。
    devices: HashMap<String, TrustedDevice>,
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

    /// 计算公钥指纹。
    pub fn fingerprint(pubkey: &[u8; 32]) -> String {
        let digest = Sha256::digest(pubkey);
        digest[..16].iter().map(|b| format!("{b:02x}")).collect()
    }

    /// 校验设备公钥。
    pub fn check(&self, device_id: &str, pubkey: &[u8; 32]) -> TrustCheck {
        let fp = Self::fingerprint(pubkey);
        match self.devices.get(device_id) {
            None => TrustCheck::New,
            Some(entry) if entry.fingerprint == fp => TrustCheck::Trusted,
            Some(entry) => TrustCheck::Changed {
                expected: entry.fingerprint.clone(), got: fp,
            },
        }
    }

    /// 信任（TOFU）一个设备。
    pub fn trust(&mut self, device_id: &str, pubkey: &[u8; 32], name: &str) -> Result<()> {
        let fp = Self::fingerprint(pubkey);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
        self.devices.insert(device_id.to_string(), TrustedDevice {
            fingerprint: fp, name: name.to_string(), first_seen: now,
        });
        self.save()
    }

    /// 撤销（删除）一个设备的互信记录。返回是否确实删除了一条
/// （设备不存在时返回 false 且不写盘）。删除后下次连接重新走 TOFU
/// （需重新校验配对码）——用于设备页「删除」入口。
pub fn untrust(&mut self, device_id: &str) -> Result<bool> {
    let removed = self.devices.remove(device_id).is_some();
    if removed {
        self.save()?;
    }
    Ok(removed)
}

/// 保存。
    pub fn save(&self) -> Result<()> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| HermitixError::Config(format!("创建信任库目录失败: {e}")))?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| HermitixError::Config(format!("信任库序列化失败: {e}")))?;
        std::fs::write(&path, json)
            .map_err(|e| HermitixError::Config(format!("写入信任库失败: {e}")))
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

    // 2026-11-30 「客厅主机」预置数据事故修复：旧版状态机单测直接调
    // trust()/untrust()，save() 落到了**真实** trust.json（测试二进制
    // current_exe() 的父目录），dev-1/「客厅主机」被复制传播到
    // target/debug、target/release、dist bundle 与 ~/.config 旧版迁移源，
    // 最终出现在用户设备页。修复约定：
    // ① 状态机/枚举类断言一律内存构造（serde_json::from_str，同 IT-10 模式）；
    // ② 唯一需要落盘覆盖的持久化用例走 HERMITIX_DATA_DIR 隔离临时目录
    //    （paths 总闸文档钦定的测试逃生门），用完恢复环境变量。
    // 新增单测禁止再调用任何会写用户数据路径的 API。

    #[test]
    fn trust_check_new_then_trusted_then_changed() {
        // 纯内存：无记录 → New；指纹匹配 → Trusted；指纹变化 → Changed。
        let k = pubkey(7);
        assert_eq!(TrustStore::default().check("dev-1", &k), TrustCheck::New);
        let store: TrustStore = serde_json::from_str(&format!(
            r#"{{"devices":{{"dev-1":{{"fingerprint":"{}","name":"自测主机","first_seen":0}}}}}}"#,
            TrustStore::fingerprint(&k),
        ))
        .unwrap();
        assert_eq!(store.check("dev-1", &k), TrustCheck::Trusted);
        assert!(matches!(
            store.check("dev-1", &pubkey(9)),
            TrustCheck::Changed { .. }
        ));
    }

    #[test]
    fn fingerprint_stable_and_distinct() {
        assert_eq!(TrustStore::fingerprint(&pubkey(1)), TrustStore::fingerprint(&pubkey(1)));
        assert_ne!(TrustStore::fingerprint(&pubkey(1)), TrustStore::fingerprint(&pubkey(2)));
        assert_eq!(TrustStore::fingerprint(&pubkey(1)).len(), 32);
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
        // 临时目录，覆盖 trust→save→load 往返与 untrust 成功路径后恢复环境变量。
        // 本用例是 hermitix-session 测试二进制内唯一触碰路径的测试，无并发读者。
        let dir = std::env::temp_dir().join(format!(
            "hermitix-trust-ut-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var(DATA_DIR_ENV, &dir);

        let k = pubkey(7);
        let mut store = TrustStore::default();
        store.trust("dev-x", &k, "回环自测").unwrap();
        let path = TrustStore::path();
        assert!(path.starts_with(&dir), "必须写在隔离目录内: {path:?}");
        assert!(path.is_file(), "trust 后应落盘");
        let mut reloaded = TrustStore::load();
        assert_eq!(reloaded.check("dev-x", &k), TrustCheck::Trusted, "save→load 往返一致");
        assert!(reloaded.untrust("dev-x").unwrap(), "存在的设备应删除成功");
        assert!(!reloaded.untrust("dev-x").unwrap(), "二次删除返回 false");
        assert!(!reloaded.untrust("不存在").unwrap(), "未知设备返回 false");
        assert_eq!(TrustStore::load().entries().len(), 0, "untrust 后落盘生效");

        std::env::remove_var(DATA_DIR_ENV);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
