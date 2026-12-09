//! 互信记录的**撤销**动作（协议 §9；R-24）。
//!
//! ## 背景
//!
//! 设备页每行有一个「撤销」按钮（两步确认：首次点击变「确认撤销」，3s 后复位）。
//! 协议 §9 要求撤销语义是「置 revoked=1 并广播撤销列表」——**保留记录**而不是
//! 删除记录：墓碑让「这台设备被撤销过」可持久、可展示、可审计，也让撤销在
//! **重启后依然有效**（不再只活在内存的撤销集合里）。
//!
//! 本模块只改**可单测的动作逻辑**，UI 只负责调用与展示。
//!
//! ## 撤销语义（R-24）
//! 1. **墓碑落盘**：TrustStore::revoke 置 revoked=1 并记录撤销时间；
//! 2. **快速通道失效**：墓碑记录不再算互信 → 免 PIN 快速通道被拒；
//! 3. **握手按未知设备**：必须重新走完整 PIN 配对；
//! 4. **在途会话立即断开**：同时登记运行时撤销集合 → 不自动重连；
//! 5. **显式重新配对可恢复**：配对成功后清除墓碑。
use hermitix_session::TrustStore;

/// 修改某条互信记录的**授权位**（协议 §12；R-52 ✓）。
///
/// - 写入信任库 `trusted_devices.permissions` ✓（与 CLI `trust perms` **同源** ✓）；
/// - 落库走 `TrustStore::set_permissions` ✓（锁内重读合并 + 原子落盘 ✓）；
/// - 返回是否真的改动 ✓（无改动不写盘 ✓）；记录不存在 → `Ok(false)` ✓（不假装改成功 ✓）；
/// - **生效不必重连** ✓：主机侧权限闸门 TTL 250ms + 强制重读 ✓（R-13/R-16 ✓）。
pub fn set_trust_permissions(fingerprint: &str, permissions: u8) -> Result<bool, String> {
    let mut store = TrustStore::load();
    let fp = fingerprint.to_string();
    // **已撤销的记录拒绝改授权** ✓：撤销是主人的显式决定 ✓，授权编辑不应
    // 顺带把它「复活」✓（复活路径只有「解除撤销」✓）。
    let revoked = store
        .entries()
        .into_iter()
        .any(|(f, d)| f == fp && d.revoked);
    if revoked {
        return Err("该设备已撤销——请先「解除撤销」再调整授权".into());
    }
    store
        .set_permissions(fingerprint, permissions)
        .map_err(|e| e.to_string())
}

/// 撤销动作的结果（三态：UI 文案不能把「已是墓碑」说成「没有记录」）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevokeOutcome {
    /// 本次调用确实置了墓碑。
    Revoked,
    /// 记录已是墓碑（无改动 → 不写盘，也不重复登记运行时撤销）。
    AlreadyRevoked,
    /// 信任库里没有这条记录。
    NotFound,
}

/// 撤销一条互信记录（按指纹）并登记撤销。
///
/// - `runtime`：运行时（用于登记撤销 → 在途会话立即断开）；None = 只写墓碑；
/// - 返回三态结果（供 UI 给出准确文案）。
pub fn revoke_trust_entry(
    runtime: Option<&crate::runtime::Runtime>,
    fingerprint: &str,
) -> RevokeOutcome {
    let mut store = TrustStore::load();
    let fp = fingerprint.to_string();
    let already = store
        .entries()
        .into_iter()
        .any(|(f, d)| f == fp && d.revoked);
    if already {
        return RevokeOutcome::AlreadyRevoked;
    }
    let known = store.entries().into_iter().any(|(f, _)| f == fp);
    if !known {
        return RevokeOutcome::NotFound;
    }
    match store.revoke(&fp) {
        Ok(true) => {
            if let Some(rt) = runtime {
                rt.revoke_peer(&fp);
            }
            RevokeOutcome::Revoked
        }
        _ => RevokeOutcome::NotFound,
    }
}
/// 显式**解除撤销**（R-26）：清掉墓碑位，让该设备可以重新配对。
///
/// 这是撤销的**唯一**恢复入口（重新配对不会自动清除墓碑）。
/// 返回是否确实解除了（记录不存在或本就未撤销 → false）。
pub fn unrevoke_trust_entry(fingerprint: &str) -> bool {
    let mut store = TrustStore::load();
    store.unrevoke(fingerprint).unwrap_or(false)
}
