//! 协议 §10「密钥轮换」的 **REKEY 载荷线格式**。
//!
//! ## 口径（协议原文）
//!
//! 「发起方生成新 ephemeral，经 C0 发 `Rekey{epoch+1, new_pub, switch_at_seq}`；
//! 对方确认后双方在 `switch_at_seq` 处同时切换并重置计数器」。
//!
//! 本模块只负责**载荷的编解码**（线格式最易出错的一环 → 先用纯函数锁死 ✓）；
//! 密钥派生与开关窗由上层（轮换流程）负责。
//!
//! ## 线格式
//!
//! ```text
//! epoch(4, 大端) | new_pub(32) | switch_at_seq(8, 大端)   共 44 字节
//! ```
//!
//! 载荷走既有 AEAD 通道（指令流 ✓）→ 完整性与防重放由通道保证 ✓，
//! 因此这里**不再**额外加魔数（避免两处真相 ✓）。

/// REKEY 载荷长度（字节）。
pub const REKEY_PAYLOAD_LEN: usize = 4 + 32 + 8;

/// REKEY 载荷（协议 §10）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RekeyPayload {
    /// 目标纪元（当前纪元 + 1）。
    pub epoch: u32,
    /// 发起方新生成的 ephemeral 公钥（X25519，32 字节）。
    pub new_pub: [u8; 32],
    /// 切换点：该序号及之后的包用**新密钥**；之前的包仍用旧密钥（乱序容忍 ✓）。
    pub switch_at_seq: u64,
}

impl RekeyPayload {
    /// 编码为线格式（44 字节）。
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(REKEY_PAYLOAD_LEN);
        out.extend_from_slice(&self.epoch.to_be_bytes());
        out.extend_from_slice(&self.new_pub);
        out.extend_from_slice(&self.switch_at_seq.to_be_bytes());
        out
    }

    /// 解码线格式；长度不对 → None（不做「尽量解析」✗：半截载荷必须当无效 ✓）。
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != REKEY_PAYLOAD_LEN {
            return None;
        }
        let mut epoch = [0u8; 4];
        epoch.copy_from_slice(&bytes[0..4]);
        let mut new_pub = [0u8; 32];
        new_pub.copy_from_slice(&bytes[4..36]);
        let mut seq = [0u8; 8];
        seq.copy_from_slice(&bytes[36..44]);
        Some(RekeyPayload {
            epoch: u32::from_be_bytes(epoch),
            new_pub,
            switch_at_seq: u64::from_be_bytes(seq),
        })
    }

    /// 载荷的十六进制形式（**控制通道是 JSON 通道 ✓**，二进制规范用十六进制承载 ✓
    /// ——规范字节形式仍以本类型为准 ✓，十六进制只是 JSON 侧的搬运形态 ✓）。
    pub fn to_hex(&self) -> String {
        self.encode()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    }

    /// 从十六进制还原载荷；长度/字符不合法 → None（半截载荷当无效 ✓）。
    pub fn from_hex(hex: &str) -> Option<Self> {
        if hex.len() != REKEY_PAYLOAD_LEN * 2 {
            return None;
        }
        let mut bytes = Vec::with_capacity(REKEY_PAYLOAD_LEN);
        let raw = hex.as_bytes();
        let mut i = 0;
        while i < raw.len() {
            let hi = (raw[i] as char).to_digit(16)?;
            let lo = (raw[i + 1] as char).to_digit(16)?;
            bytes.push((hi * 16 + lo) as u8);
            i += 2;
        }
        Self::decode(&bytes)
    }

    /// 纪元是否合法（必须**递增** ✓：纪元倒退会让旧包被误当作新钥包 ✗）。
    pub fn epoch_is_forward(&self, current_epoch: u32) -> bool {
        self.epoch > current_epoch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> RekeyPayload {
        RekeyPayload {
            epoch: 2,
            new_pub: [7u8; 32],
            switch_at_seq: 123_456,
        }
    }

    /// 正例：编解码往返一致（含边界值 ✓）。
    #[test]
    fn rekey_payload_roundtrips() {
        let p = sample();
        let bytes = p.encode();
        assert_eq!(bytes.len(), REKEY_PAYLOAD_LEN, "线格式长度必须是 44 字节");
        assert_eq!(RekeyPayload::decode(&bytes), Some(p), "往返必须逐字段相等");

        // 边界：switch_at_seq = 0 与 u64::MAX 都要能原样往返 ✓。
        for seq in [0u64, u64::MAX] {
            let edge = RekeyPayload {
                epoch: 2,
                new_pub: [9u8; 32],
                switch_at_seq: seq,
            };
            assert_eq!(RekeyPayload::decode(&edge.encode()), Some(edge));
        }
    }

    /// 反例：长度不对（截断 / 多余）→ None（半截载荷必须当无效 ✓）。
    #[test]
    fn rekey_payload_rejects_bad_length() {
        let bytes = sample().encode();
        assert_eq!(RekeyPayload::decode(&bytes[..REKEY_PAYLOAD_LEN - 1]), None);
        let mut longer = bytes.clone();
        longer.push(0);
        assert_eq!(RekeyPayload::decode(&longer), None);
        assert_eq!(RekeyPayload::decode(&[]), None);
    }

    /// 正例：十六进制桥与二进制规范一致（控制通道用 JSON 承载二进制载荷 ✓）。
    #[test]
    fn rekey_hex_bridge_matches_binary_form() {
        let p = sample();
        assert_eq!(
            RekeyPayload::from_hex(&p.to_hex()),
            Some(p),
            "hex 往返必须一致"
        );
        // 反例：长度不对 / 非十六进制字符 → None（半截载荷当无效 ✓）。
        assert_eq!(RekeyPayload::from_hex("00"), None);
        assert_eq!(RekeyPayload::from_hex(&"z".repeat(88)), None);
    }

    /// 反例：纪元必须**递增**（倒退会让旧包被误当作新钥包 ✗）。
    #[test]
    fn rekey_epoch_must_move_forward() {
        let p = sample();
        assert!(p.epoch_is_forward(1), "2 > 1 应允许");
        assert!(!p.epoch_is_forward(2), "2 == 2 应拒绝（同纪元轮换无意义）");
        assert!(!p.epoch_is_forward(3), "2 < 3 应拒绝（纪元倒退）");
    }
}
