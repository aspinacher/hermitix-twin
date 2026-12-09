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

use crate::permissions::{default_permissions, PermissionBits, DEFAULT_PERMISSIONS};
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
    fn default() -> Self {
        TrustLevel::Legacy
    }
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
    /// 权限位（协议 §12：VIEW=1 INPUT=2 AUDIO=4 CLIPBOARD=8 ADMIN=16）。
    ///
    /// **旧库无此字段 → 默认全位**：既有互信不受影响（R-13 的向后兼容底线）。
    /// 已存在的记录在重新配对（`mark_mutual`）时**不会被重置**——用户的授权
    /// 不能被一次重连悄悄抹掉。
    #[serde(default = "default_permissions")]
    pub permissions: u8,
    /// 撤销墓碑（协议 §9）：用户「一键撤销」后置位，**记录保留不删**。
    ///
    /// 为什么留墓碑而不是删记录：① 「这台设备被撤销过」要可持久、可展示、可审计；
    /// ② 墓碑让撤销在**重启后依然有效**（撤销语义不再只活在内存的撤销集合里）；
    /// ③ 重新配对（`mark_mutual`）才清除墓碑——用户显式重新授权才算恢复。
    #[serde(default)]
    pub revoked: bool,
    /// 撤销时间（Unix 秒；0 = 未撤销）。墓碑的审计字段。
    #[serde(default)]
    pub revoked_at: u64,
    /// 控制授权到期时间（Unix 秒；0 = 不过期）。协议 §12 访客授权过期。
    ///
    /// 口径：到期后该设备的控制类权限（INPUT/AUDIO/CLIPBOARD/ADMIN）失效，
    /// 只剩 VIEW（还能看画面）——互信与快速通道不受影响（信任 ≠ 授权）。
    /// 旧库无此字段 → 0 = 不过期（既有互信不受影响）。
    #[serde(default)]
    pub expires_at: u64,
}

impl TrustedDevice {
    /// 展示用「最近验证时间」：旧记录无 last_verified（=0）时回落 first_seen。
    pub fn verified_at(&self) -> u64 {
        if self.last_verified == 0 {
            self.first_seen
        } else {
            self.last_verified
        }
    }

    /// 是否互信等级（快速通道资格）。
    pub fn is_mutual(&self) -> bool {
        // 撤销墓碑（协议 §9）：被撤销的记录**不再**算互信 → 免 PIN 快速通道资格失效。
        matches!(self.level, TrustLevel::Mutual) && !self.revoked
    }

    /// 该记录的控制授权是否已到期（协议 §12）：到期 → 只剩 VIEW。
    pub fn authorization_expired(&self, now: u64) -> bool {
        self.expires_at != 0 && now >= self.expires_at
    }

    /// 该设备的权限位（协议 §12）。
    pub fn permissions(&self) -> PermissionBits {
        PermissionBits::new(self.permissions)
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
        // 被撤销的记录按「未知设备」处理：握手必须重新走完整 PIN 配对
        // （协议 §9：撤销后该设备不再享有互信快速通道）。
        match self.devices.get(&Self::fingerprint(pubkey)) {
            Some(entry) if !entry.revoked => TrustCheck::Trusted,
            _ => TrustCheck::New,
        }
    }

    /// 该公钥是否**互信**（Mutual）——快速通道的资格判定（客户端请求依据 +
    /// 主机放行依据，两侧同一把尺）。
    pub fn is_mutually_trusted(&self, pubkey: &[u8; 32]) -> bool {
        self.devices
            .get(&Self::fingerprint(pubkey))
            .is_some_and(TrustedDevice::is_mutual)
    }

    /// 换密钥信号（v0.31.0；方案文档场景 6 / 实施阶段 6）。
    ///
    /// # 为什么需要
    ///
    /// 设备真的换了（重装系统 / 换硬件都会换密钥）时，[`Self::check`] 返回 `New`，
    /// 于是走「完整 PIN 配对」。**行为是安全的**，但用户看不到任何异常——
    /// 可能在不知情的情况下与一个「名字一样、密钥却变了」的设备重新配对。
    ///
    /// # 为什么只做提示、不做安全判定
    ///
    /// 设备名**可仿冒**：攻击者报同一个名字毫无成本。所以与
    /// [`Self::has_mutual_named`] 同一性质——本函数只产生**给人看的提示**，
    /// 权威判定永远按公钥走 [`Self::check`]，名称不参与安全决策。
    ///
    /// # 返回
    ///
    /// `None` = 无异常；`Some(说明)` = 建议展示给用户的提示语。
    pub fn key_changed_signal(&self, name: &str, pubkey: &[u8; 32]) -> Option<String> {
        // 空名字不匹配：否则会与「未命名设备」记录产生假信号。
        if name.trim().is_empty() {
            return None;
        }
        let fp = Self::fingerprint(pubkey);
        // 指纹已在库内 → 同一把钥匙，不是换密钥。
        if self.devices.contains_key(&fp) {
            return None;
        }
        // 墓碑记录不算「此前互信过」：被撤销的设备重新出现时不报换密钥。
        let prev = self
            .devices
            .values()
            .find(|d| d.name == name && !d.revoked)?;
        Some(format!(
            "设备名「{}」此前已互信过，但本次公钥与库内记录不同（可能是该设备重装/换了硬件，也可能是有人冒用同名）——请确认后再谨慎配对"
            ,
            prev.name
        ))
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
                    // R-26 / 协议 §9：**撤销是黏性的**——重新配对**不**清除墓碑。
                    // 设备可能已丢失、PIN 可能被旁人看到；只有主机侧显式「解除撤销」
                    // 才恢复（见 [`Self::unrevoke`]）。                    // 权限位**不重置**：重连/重新配对不得把用户的只读授权悄悄恢复成全位
                    // （R-13：授权变更后立即生效，且必须扛得住一次重连）。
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
                            permissions: DEFAULT_PERMISSIONS,
                            revoked: false,
                            revoked_at: 0,
                            expires_at: 0,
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

    /// 该公钥对应的权限位（协议 §12）。
    ///
    /// **未知指纹 → 无任何权限**（fail closed）：主机信任库里没有这条记录，
    /// 就等于没授权过——此时拒绝输入，而不是默认放行。
    pub fn permissions_for(&self, pubkey: &[u8; 32]) -> PermissionBits {
        self.permissions_for_fingerprint(&Self::fingerprint(pubkey))
    }

    /// 信任库里**是否已有该设备**的记录 ✓。
    ///
    /// 与 `permissions_for` 的区别 ✓：那个问「有哪些权限」✓（未知 → 0 ✓），
    /// 这个问「**是不是已授权过的设备**」✓（未知 → false ✓）。
    /// 接入门用它区分「新客户端」与「已授权的只读观看者」✓（协议 §12 ✓）。
    pub fn has_record(&self, pubkey: &[u8; 32]) -> bool {
        self.devices.contains_key(&Self::fingerprint(pubkey))
    }

    /// 按**指纹**判断信任库里是否已有该设备 ✓（未知 → false ✓）。
    pub fn has_record_by_fingerprint(&self, fingerprint: &str) -> bool {
        self.devices.contains_key(fingerprint)
    }

    /// 按指纹取权限位（未知指纹 → 无权限，fail closed）。
    pub fn permissions_for_fingerprint(&self, fingerprint: &str) -> PermissionBits {
        self.devices
            .get(fingerprint)
            .map(|d| {
                let bits = d.permissions();
                if d.authorization_expired(now_secs()) {
                    // 授权到期 → 只剩 VIEW（还能看画面，不能控制）。
                    bits.view_only()
                } else {
                    bits
                }
            })
            .unwrap_or_else(|| PermissionBits::new(0))
    }

    /// 设置某条互信记录的权限位（协议 §12）。
    ///
    /// 返回是否真的改动了：
    /// - 记录不存在 → false（**不假装改成功**，也不新建半条记录）；
    /// - 权限位与现值相同 → false（无改动不写盘）。
    ///
    /// 锁内重读合并 + 原子落盘（与 `mark_mutual`/`untrust` 同一纪律）。
    pub fn set_permissions(&mut self, fingerprint: &str, permissions: u8) -> Result<bool> {
        let fp = fingerprint.to_string();
        self.mutate_locked(|devices| {
            let Some(entry) = devices.get_mut(&fp) else {
                return false;
            };
            if entry.permissions == permissions {
                return false;
            }
            entry.permissions = permissions;
            true
        })
    }

    /// 撤销一条互信记录（协议 §9）：置墓碑位，**保留记录**（不删）。
    ///
    /// 返回是否真的改动了：
    /// - 记录不存在 → false（**不新建半条记录**）；
    /// - 已经是墓碑 → false（无改动不写盘）。
    ///
    /// 撤销后的效果：
    /// - 免 PIN 快速通道资格失效（`is_mutual` 排除墓碑 → 快速通道被拒）；
    /// - 握手按「未知设备」处理 → 必须重新走完整 PIN 配对；
    /// - 记录与撤销时间**持久化**（重启后墓碑仍有效）；
    /// - 用户重新配对成功后由 [`Self::mark_mutual`] 清除墓碑。
    ///
    /// 锁内重读合并 + 原子落盘（与 `mark_mutual`/`untrust` 同一纪律）。
    pub fn revoke(&mut self, fingerprint: &str) -> Result<bool> {
        let fp = fingerprint.to_string();
        self.mutate_locked(|devices| {
            let Some(entry) = devices.get_mut(&fp) else {
                return false;
            };
            if entry.revoked {
                return false;
            }
            entry.revoked = true;
            entry.revoked_at = now_secs();
            true
        })
    }

    /// 撤销（删除）一条互信记录（按指纹 = 设备页条目的 key）。返回是否确实    /// 删除了一条。删除后下次连接按 New 重新走完整 PIN 配对；对端连本机时
    /// 其快速通道请求不再被确认（双向失效）。锁内重读后落盘。
    pub fn untrust(&mut self, fingerprint: &str) -> Result<bool> {
        let fp = fingerprint.to_string();
        self.mutate_locked(|devices| devices.remove(&fp).is_some())
    }

    /// 设置某条记录的控制授权到期时间（Some(secs) = 到期；None = 永不过期）。
    ///
    /// 返回是否真的改动了：记录不存在 → false；值相同 → false（无改动不写盘）。
    ///
    /// 设置入口：`hermitix-twin.exe trust expire <指纹> <小时|never>`（具体时长由用户决定）。
    pub fn set_authorization_expiry(
        &mut self,
        fingerprint: &str,
        expires_at: Option<u64>,
    ) -> Result<bool> {
        let fp = fingerprint.to_string();
        let target = expires_at.unwrap_or(0);
        self.mutate_locked(|devices| {
            let Some(entry) = devices.get_mut(&fp) else {
                return false;
            };
            if entry.expires_at == target {
                return false;
            }
            entry.expires_at = target;
            true
        })
    }

    /// 某条记录的控制授权到期时间（None = 不过期 / 记录不存在）。
    pub fn authorization_expiry(&self, fingerprint: &str) -> Option<u64> {
        self.devices
            .get(fingerprint)
            .map(|d| d.expires_at)
            .filter(|v| *v != 0)
    }

    /// 显式**解除撤销**（R-26 / 协议 §9）：清掉墓碑位，让该设备可以重新配对。
    ///
    /// 这是撤销的**唯一**恢复入口（重新配对不会自动清除墓碑）——设备丢失场景下，
    /// 「谁能连回来」必须由主机主人显式决定。
    /// 返回是否真的改动了：记录不存在 → false；本就未撤销 → false（无改动不写盘）。
    pub fn unrevoke(&mut self, fingerprint: &str) -> Result<bool> {
        let fp = fingerprint.to_string();
        self.mutate_locked(|devices| {
            let Some(entry) = devices.get_mut(&fp) else {
                return false;
            };
            if !entry.revoked {
                return false;
            }
            entry.revoked = false;
            entry.revoked_at = 0;
            true
        })
    }

    /// 该公钥是否**已被撤销**（墓碑）。主机握手用它做前置拒绝（R-26）。
    pub fn is_revoked(&self, pubkey: &[u8; 32]) -> bool {
        self.devices
            .get(&Self::fingerprint(pubkey))
            .is_some_and(|d| d.revoked)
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
    pub fn len(&self) -> usize {
        self.devices.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.devices.is_empty()
    }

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

    fn pubkey(seed: u8) -> [u8; 32] {
        [seed; 32]
    }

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
        assert_eq!(
            TrustStore::fingerprint(&pubkey(1)),
            TrustStore::fingerprint(&pubkey(1))
        );
        assert_ne!(
            TrustStore::fingerprint(&pubkey(1)),
            TrustStore::fingerprint(&pubkey(2))
        );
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
        assert_eq!(
            entry.verified_at(),
            1700000000,
            "旧记录 verified_at = first_seen"
        );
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
        let dir = std::env::temp_dir().join(format!("hermitix-mark-ut-{}", std::process::id()));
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
        assert!(
            after.last_verified >= before.last_verified,
            "last_verified 只进不退"
        );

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
        let dir = std::env::temp_dir().join(format!("hermitix-trust-ut-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var(DATA_DIR_ENV, &dir);

        let k = pubkey(7);
        let mut store = TrustStore::default();
        store.mark_mutual(&k, "回环自测").unwrap();
        let path = TrustStore::path();
        assert!(path.starts_with(&dir), "必须写在隔离目录内: {path:?}");
        assert!(path.is_file(), "mark_mutual 后应落盘");
        assert!(
            !path.with_extension("json.tmp").exists(),
            "原子保存不得残留 tmp"
        );

        let mut reloaded = TrustStore::load();
        assert_eq!(
            reloaded.check(&k),
            TrustCheck::Trusted,
            "save→load 往返一致"
        );
        assert!(reloaded.is_mutually_trusted(&k), "等级应为 Mutual");
        assert!(reloaded.touch_verified(&k).unwrap(), "存在条应刷新成功");
        assert!(
            !reloaded.touch_verified(&pubkey(8)).unwrap(),
            "未知公钥返回 false 且不写盘"
        );
        assert!(
            reloaded.untrust(&TrustStore::fingerprint(&k)).unwrap(),
            "存在的设备应删除成功"
        );
        assert!(
            !reloaded.untrust(&TrustStore::fingerprint(&k)).unwrap(),
            "二次删除返回 false"
        );
        assert!(!reloaded.untrust("不存在").unwrap(), "未知设备返回 false");
        assert_eq!(TrustStore::load().entries().len(), 0, "untrust 后落盘生效");

        std::env::remove_var(DATA_DIR_ENV);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 换密钥信号的三条边界：同名换钥要报、同钥不报、空名不匹配。
    ///
    /// 第三条（空名不匹配）专门防「与未命名设备产生假信号」——
    /// 那会让用户每次都看到莫名的换密钥警告。
    #[test]
    fn key_changed_signal_boundaries() {
        // mark_mutual 会落盘：必须复用项目既有的隔离模式（与
        // persist_and_untrust_roundtrip_in_isolated_data_dir 同一把锁 + 临时目录），
        // 否则并发跑全量测试时，其他用例改/删 HERMITIX_DATA_DIR 会让这里的
        // mark_mutual 落盘失败而 panic（单跑通过、全量失败的典型干扰）。
        let _guard = crate::TEST_DATA_DIR_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("hermitix-trust-keyut-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var(DATA_DIR_ENV, &dir);
        use super::TrustStore;
        fn pubkey(n: u8) -> [u8; 32] {
            let mut k = [0u8; 32];
            k[0] = n;
            k
        }
        fn store_with(name: &str, key: [u8; 32]) -> TrustStore {
            let mut st = TrustStore::default();
            st.mark_mutual(&key, name).unwrap();
            st
        }

        let st = store_with("办公室主机", pubkey(1));

        // 1) 同名但换了钥匙 → 必须给出提示。
        let sig = st.key_changed_signal("办公室主机", &pubkey(2));
        assert!(sig.is_some(), "同名换钥必须提示");
        let text = sig.unwrap();
        assert!(text.contains("办公室主机"), "提示要点名设备：{text}");
        assert!(
            text.contains("重装") && text.contains("冒用"),
            "两种可能都要说（换硬件 vs 冒用），不让用户自己猜：{text}"
        );

        // 2) 同一把钥匙 → 不提示。
        assert!(
            st.key_changed_signal("办公室主机", &pubkey(1)).is_none(),
            "同一指纹不该报换密钥"
        );

        // 3) 空名字 → 不提示（防与未命名记录的假信号）。
        assert!(st.key_changed_signal("", &pubkey(2)).is_none());
        assert!(st.key_changed_signal("   ", &pubkey(2)).is_none());

        // 4) 不同名 → 不提示。
        assert!(st.key_changed_signal("别的设备", &pubkey(2)).is_none());

        // 5) 库里同一个名字有多把钥匙时，任一新钥匙都报（不限定第一把）。
        let mut multi = TrustStore::default();
        multi.mark_mutual(&pubkey(3), "双钥匙设备").unwrap();
        multi.mark_mutual(&pubkey(4), "双钥匙设备").unwrap();
        assert!(multi.key_changed_signal("双钥匙设备", &pubkey(5)).is_some());
        assert!(multi.key_changed_signal("双钥匙设备", &pubkey(3)).is_none());
        assert!(multi.key_changed_signal("双钥匙设备", &pubkey(4)).is_none());

        std::env::remove_var(DATA_DIR_ENV);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
