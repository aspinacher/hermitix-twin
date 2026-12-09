//! 权限位（协议 §12「家庭多人场景授权」，R-13）。
//!
//! ## 口径（与《配对与加密·信任与部署》§12 表格逐条一致）
//!
//! | 权限位 | 值 | 含义 |
//! |---|---|---|
//! | `VIEW` | 1 | 可观看画面 |
//! | `INPUT` | 2 | 可发送键鼠/手柄输入 |
//! | `AUDIO` | 4 | 可接收音频 |
//! | `CLIPBOARD` | 8 | 可双向剪贴板 |
//! | `ADMIN` | 16 | 可改配置、撤销设备 |
//!
//! **默认值 = 全位**（旧信任库无该字段时按全位处理，不破坏既有互信）。
//! 权限位存在**主机的信任库**里（谁被授权由主机决定），不是客户端自称。

/// 权限位掩码（u8）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PermissionBits(pub u8);

impl PermissionBits {
    /// 可观看画面。
    pub const VIEW: u8 = 1;
    /// 可发送键鼠/手柄输入。
    pub const INPUT: u8 = 2;
    /// 可接收音频。
    pub const AUDIO: u8 = 4;
    /// 可双向剪贴板。
    pub const CLIPBOARD: u8 = 8;
    /// 可改配置、撤销设备。
    pub const ADMIN: u8 = 16;
    /// 全位（默认值）。
    pub const ALL: u8 = 0b0001_1111;

    /// 构造。
    pub const fn new(bits: u8) -> Self {
        Self(bits)
    }

    /// 原始掩码。
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// 是否拥有某个权限位。
    pub const fn allows(self, bit: u8) -> bool {
        self.0 & bit == bit
    }

    /// 是否可发送键鼠输入（§12 的 INPUT 位）。
    pub const fn allows_input(self) -> bool {
        self.allows(Self::INPUT)
    }

    /// 是否可观看画面（§12 的 VIEW 位）。
    pub const fn allows_view(self) -> bool {
        self.allows(Self::VIEW)
    }

    /// 是否可接收音频（§12 的 AUDIO 位）。
    pub const fn allows_audio(self) -> bool {
        self.allows(Self::AUDIO)
    }
    /// 是否可改主机配置 / 执行主机管理动作（§12 的 ADMIN 位）。
    pub const fn allows_admin(self) -> bool {
        self.allows(Self::ADMIN)
    }

    /// 解析权限位写法：
    ///
    /// - 逗号/加号分隔的英文位名：`view,input`、`VIEW|INPUT`（`|` 也当分隔符）；
    /// - 十六进制/十进制数字：`0x1f`、`31`；
    /// - `none` / `0` = 无任何权限。
    pub fn parse(text: &str) -> Result<Self, String> {
        let raw = text.trim();
        if raw.is_empty() {
            return Err("权限位不能为空（用 none 表示全部撤销）".into());
        }
        if raw.eq_ignore_ascii_case("none") || raw.eq_ignore_ascii_case("all") && raw.len() == 3 {
            return if raw.eq_ignore_ascii_case("none") {
                Ok(Self::new(0))
            } else {
                Err("all 不是有效权限位（请逐项列出或用数字）".into())
            };
        }
        if let Some(hex) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
            return u8::from_str_radix(hex, 16)
                .map(Self::new)
                .map_err(|_| format!("无法解析十六进制权限位：{raw}"));
        }
        if raw.chars().all(|c| c.is_ascii_digit()) {
            return raw
                .parse::<u8>()
                .map(Self::new)
                .map_err(|_| format!("权限位超出 u8 范围：{raw}"));
        }
        let mut bits = 0u8;
        for part in raw.split(|c: char| c == ',' || c == '+' || c == '|' || c.is_whitespace()) {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let bit = match part.to_ascii_uppercase().as_str() {
                "VIEW" => Self::VIEW,
                "INPUT" => Self::INPUT,
                "AUDIO" => Self::AUDIO,
                "CLIPBOARD" => Self::CLIPBOARD,
                "ADMIN" => Self::ADMIN,
                other => {
                    return Err(format!(
                        "未知权限位：{other}（可用 VIEW/INPUT/AUDIO/CLIPBOARD/ADMIN）"
                    ))
                }
            };
            bits |= bit;
        }
        if bits == 0 {
            return Err("没有解析出任何权限位（用 none 表示全部撤销）".into());
        }
        Ok(Self::new(bits))
    }

    /// 展示：英文位名（`VIEW|INPUT`）；空 = 「无」。
    pub fn describe(self) -> String {
        let labels = self.labels();
        if labels.is_empty() {
            "无".to_string()
        } else {
            labels.join("|")
        }
    }

    /// 英文位名列表（按 VIEW→INPUT→AUDIO→CLIPBOARD→ADMIN 顺序）。
    pub fn labels(self) -> Vec<&'static str> {
        let mut out = Vec::new();
        for (bit, name) in [
            (Self::VIEW, "VIEW"),
            (Self::INPUT, "INPUT"),
            (Self::AUDIO, "AUDIO"),
            (Self::CLIPBOARD, "CLIPBOARD"),
            (Self::ADMIN, "ADMIN"),
        ] {
            if self.allows(bit) {
                out.push(name);
            }
        }
        out
    }

    /// 中文标签列表（UI/CLI 文案单点映射，避免各界面各写一份）。
    pub fn labels_zh(self) -> Vec<&'static str> {
        let mut out = Vec::new();
        for (bit, name) in [
            (Self::VIEW, "观看"),
            (Self::INPUT, "键鼠输入"),
            (Self::AUDIO, "音频"),
            (Self::CLIPBOARD, "剪贴板"),
            (Self::ADMIN, "管理"),
        ] {
            if self.allows(bit) {
                out.push(name);
            }
        }
        out
    }

    /// 只保留 VIEW（协议 §12：授权到期 → 还能看画面，不能控制）。
    pub fn view_only(self) -> Self {
        Self::new(Self::VIEW & self.bits())
    }

    /// 中文展示（顿号分隔；空 = 「无」）。
    pub fn describe_zh(self) -> String {
        let labels = self.labels_zh();
        if labels.is_empty() {
            "无".to_string()
        } else {
            labels.join("、")
        }
    }
}

/// 默认权限（全位）：旧信任库无 permissions 字段时按全位处理。
pub const DEFAULT_PERMISSIONS: u8 = PermissionBits::ALL;

/// serde 缺省值函数（旧库兼容入口）。
pub fn default_permissions() -> u8 {
    DEFAULT_PERMISSIONS
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 正例：位名与数字两种写法解析到同一掩码。
    #[test]
    fn parse_accepts_names_and_numbers() {
        assert_eq!(
            PermissionBits::parse("view,input").unwrap().bits(),
            0b0000_0011
        );
        assert_eq!(
            PermissionBits::parse("VIEW|INPUT").unwrap().bits(),
            0b0000_0011
        );
        assert_eq!(PermissionBits::parse("0x03").unwrap().bits(), 0b0000_0011);
        assert_eq!(PermissionBits::parse("3").unwrap().bits(), 0b0000_0011);
        assert_eq!(PermissionBits::parse("none").unwrap().bits(), 0);
        assert_eq!(
            PermissionBits::parse("all").unwrap_err(),
            "all 不是有效权限位（请逐项列出或用数字）"
        );
    }

    /// 反例：未知位名必须报错（不静默当成 0 = 全撤销）。
    #[test]
    fn parse_rejects_unknown_bit() {
        let err = PermissionBits::parse("view,bogus").unwrap_err();
        assert!(err.contains("未知权限位"), "错误文案要说清：{err}");
        assert!(PermissionBits::parse("").is_err());
        assert!(PermissionBits::parse("256").is_err());
    }

    /// 正例：展示与解析往返。
    #[test]
    fn describe_roundtrips() {
        let bits = PermissionBits::parse("view,audio,admin").unwrap();
        assert_eq!(bits.describe(), "VIEW|AUDIO|ADMIN");
        assert_eq!(bits.describe_zh(), "观看、音频、管理");
        assert_eq!(PermissionBits::parse(&bits.describe()).unwrap(), bits);
        assert_eq!(PermissionBits::new(0).describe(), "无");
    }

    /// 正例：权限判定按位。
    #[test]
    fn allows_checks_single_bit() {
        let read_only = PermissionBits::parse("view").unwrap();
        assert!(read_only.allows_view());
        assert!(!read_only.allows_input());
        assert!(!read_only.allows_audio());
        assert!(PermissionBits::new(PermissionBits::ALL).allows_input());
    }
}
