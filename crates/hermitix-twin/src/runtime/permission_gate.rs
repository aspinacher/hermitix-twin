//! 主机侧**权限闸门**（R-13，协议 §12「家庭多人场景授权」）。
//!
//! ## 为什么需要它
//!
//! 重构前：任何**已配对**设备都能向主机注入键鼠——信任库里没有「权限」这个概念，
//! 「只读观看」无法表达（台账 §12 记为「目标态未立项」）。
//!
//! ## 口径
//!
//! - 权限位存在**主机的信任库**里（谁被授权由主机决定，不是客户端自称）；
//! - 主机收到输入事件时按**对端公钥指纹**查权限位：无 INPUT 位 → **不注入系统**，
//!   并回 Nack 告知客户端（权威反馈走 Nack 通道，设计 §4.7）；
//! - 主机推送音频前同样按位判定：无 AUDIO 位 → **连采集都不开**（不外发系统混音）；
//! - 授权变更**不必重连**：闸门带短 TTL 缓存（默认 250ms），到期自动重读信任库；
//! - 未知指纹 → **无任何权限**（fail closed）：信任库里没有记录 = 从未授权过。

use hermitix_core::InputEvent;
use hermitix_session::{PermissionBits, TrustStore};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// 权限缓存有效期：输入事件是高频路径，不能每个事件都读盘；
/// 250ms 足以让「授权变更立即生效」，又不给磁盘造成压力。
pub(crate) const PERMISSION_TTL: Duration = Duration::from_millis(250);

/// 权限缓存（None = 尚未加载过）。
#[derive(Default)]
struct Cache {
    bits: Option<u8>,
    loaded_at: Option<Instant>,
}

/// 主机侧权限闸门：按对端指纹查信任库权限位。
pub(crate) struct PermissionGate {
    fingerprint: String,
    cache: Mutex<Cache>,
    ttl: Duration,
}

impl PermissionGate {
    /// 按对端长期公钥建闸门（指纹 = 公钥 SHA256 前 16 字节 hex）。
    pub fn new(peer_pubkey: &[u8; 32]) -> Self {
        Self::from_fingerprint(TrustStore::fingerprint(peer_pubkey))
    }

    /// 按指纹建闸门（测试与已持指纹的调用方用）。
    pub fn from_fingerprint(fingerprint: String) -> Self {
        Self {
            fingerprint,
            cache: Mutex::new(Cache::default()),
            ttl: PERMISSION_TTL,
        }
    }

    /// 对端指纹（排查用）。
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// 当前权限位（TTL 内复用缓存，过期重读信任库）。
    pub fn current(&self) -> PermissionBits {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        let fresh = cache
            .loaded_at
            .map(|t| t.elapsed() < self.ttl)
            .unwrap_or(false);
        if fresh {
            return PermissionBits::new(cache.bits.unwrap_or(0));
        }
        let bits = self.load_bits();
        cache.bits = Some(bits);
        cache.loaded_at = Some(Instant::now());
        PermissionBits::new(bits)
    }

    /// 强制重读信任库（授权刚变更时调用；测试也用它绕开 TTL）。
    pub fn refresh(&self) -> PermissionBits {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        let bits = self.load_bits();
        cache.bits = Some(bits);
        cache.loaded_at = Some(Instant::now());
        PermissionBits::new(bits)
    }

    /// 是否允许键鼠输入（§12 的 INPUT 位）。
    pub fn allows_input(&self) -> bool {
        self.current().allows_input()
    }

    /// 是否允许接收音频（§12 的 AUDIO 位）。
    pub fn allows_audio(&self) -> bool {
        self.current().allows_audio()
    }
    /// 是否允许改主机配置 / 执行主机管理动作（§12 的 ADMIN 位）。
    pub fn allows_admin(&self) -> bool {
        self.current().allows_admin()
    }

    fn load_bits(&self) -> u8 {
        TrustStore::load()
            .permissions_for_fingerprint(&self.fingerprint)
            .bits()
    }
}

/// 该输入事件是否受 INPUT 权限约束。
///
/// `Keepalive` 是**会话存活信号**（主机靠它刷新对端存活时钟），不是键鼠输入——
/// 只读设备仍需保活，否则会被误判超时踢掉（只读 ≠ 断线）。
/// `Nack` 是主机→客户端的回执载荷，不会走到注入路径。
pub(crate) fn requires_input_permission(event: &InputEvent) -> bool {
    !matches!(event, InputEvent::Keepalive | InputEvent::Nack { .. })
}

/// 是否应当**采集并发送**音频（R-15 / §12 AUDIO 位）。
///
/// 两个条件都要满足：
/// - `user_audio_on`：本机用户的音频开关（本地设置）；
/// - `bits`：对端在主机信任库里的权限位必须含 AUDIO（主机侧授权）。
///
/// 没有 AUDIO 位时主机**连采集都不开**——不外发系统混音，也省下采集开销。
pub(crate) fn audio_admission(user_audio_on: bool, bits: PermissionBits) -> bool {
    user_audio_on && bits.allows_audio()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hermitix_core::InputEvent;

    /// 正例：保活与回执不受 INPUT 权限约束（否则只读设备会被踢下线）。
    #[test]
    fn keepalive_and_nack_are_not_input() {
        assert!(!requires_input_permission(&InputEvent::Keepalive));
        assert!(!requires_input_permission(&InputEvent::Nack {
            seq: 1,
            reason: "x".into(),
            code: 0,
        }));
        assert!(requires_input_permission(&InputEvent::MouseMove {
            nx: 0.5,
            ny: 0.5,
        }));
        assert!(requires_input_permission(&InputEvent::Key {
            key: "A".into(),
            down: true,
        }));
    }

    /// 正例 + 反例：音频放行 = 本机开关 ∧ 对端 AUDIO 位。
    #[test]
    fn audio_admission_requires_both_switch_and_permission() {
        let with_audio = PermissionBits::parse("view,audio").unwrap();
        let no_audio = PermissionBits::parse("view").unwrap();
        assert!(
            audio_admission(true, with_audio),
            "开关开 + 有 AUDIO 位 → 放行"
        );
        assert!(!audio_admission(false, with_audio), "本机开关关 → 不发");
        assert!(
            !audio_admission(true, no_audio),
            "无 AUDIO 位 → 不发（不外发系统混音）"
        );
        assert!(!audio_admission(false, no_audio));
    }
}
