//! 互信与**权限位**的管道友好 CLI（R-13，协议 §12）。
//!
//! ## 用法
//!
//! ```text
//! hermitix-twin.exe trust list
//! hermitix-twin.exe trust perms <fingerprint> <bits>
//! ```
//!
//! - `list`：列出互信设备与其权限位（`VIEW|INPUT|...`）；
//! - `perms <fingerprint> <bits>`：设置权限位。`bits` 支持 `view,input`、
//!   `0x03`、`3`、`none`（全部撤销）。
//!
//! ## 为什么要有 CLI
//!
//! 权限位是**主机侧**的授权数据（信任库），但设备页的「只读开关」属 UX，需用户定。
//! 没有设置入口的话，权限位就是**死配置**（写了没人能改）——本 CLI 提供最小可用的
//! 设置通道，让主机侧判定真正可被使用；UI 开关另立项。
//!
//! 退出码：0 成功；1 失败（记录不存在 / 参数非法）；2 用法错误。

use hermitix_session::{PermissionBits, TrustStore};

/// CLI 子命令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustCommand {
    /// 列出全部互信设备与权限位。
    List,
    /// 设置某条记录的权限位。
    SetPermissions { fingerprint: String, bits: u8 },
    /// 解除撤销（协议 §9 / R-26）：清掉墓碑位，让该设备可重新配对。
    Unrevoke { fingerprint: String },
    /// 设置控制授权到期（协议 §12）：小时数（>0）或 `never`（永不过期）。
    Expire {
        fingerprint: String,
        hours: Option<u64>,
    },
}

/// 解析命令行参数（纯函数，便于单测）。
pub fn parse_args(args: &[String]) -> Result<TrustCommand, String> {
    let Some(first) = args.first() else {
        return Err(usage());
    };
    match first.as_str() {
        "list" => Ok(TrustCommand::List),
        "expire" => {
            if args.len() != 3 {
                return Err(usage());
            }
            let hours = if args[2].eq_ignore_ascii_case("never") {
                None
            } else {
                Some(
                    args[2]
                        .parse::<u64>()
                        .map_err(|_| "到期小时数必须是正整数或 never".to_string())?,
                )
            };
            if hours == Some(0) {
                return Err("到期小时数必须 > 0（永不过期请写 never）".into());
            }
            Ok(TrustCommand::Expire {
                fingerprint: args[1].clone(),
                hours,
            })
        }
        "unrevoke" => {
            if args.len() != 2 {
                return Err(usage());
            }
            Ok(TrustCommand::Unrevoke {
                fingerprint: args[1].clone(),
            })
        }
        "perms" => {
            if args.len() != 3 {
                return Err(usage());
            }
            let bits = PermissionBits::parse(&args[2])?.bits();
            Ok(TrustCommand::SetPermissions {
                fingerprint: args[1].clone(),
                bits,
            })
        }
        _ => Err(usage()),
    }
}

/// 用法文案。
pub fn usage() -> String {
    [
        "用法：",
        "  hermitix-twin.exe trust list",
        "  hermitix-twin.exe trust perms <fingerprint> <bits>",
        "  hermitix-twin.exe trust unrevoke <fingerprint>",
        "  hermitix-twin.exe trust expire <fingerprint> <小时|never>",
        "",
        "  bits 可写：view,input / 0x03 / 3 / none（全部撤销）",
        "  权限位：VIEW=1 INPUT=2 AUDIO=4 CLIPBOARD=8 ADMIN=16",
    ]
    .join("\n")
}

/// 执行 CLI，返回进程退出码。
pub fn run_cli(args: &[String]) -> i32 {
    let command = match parse_args(args) {
        Ok(c) => c,
        Err(msg) => {
            eprintln!("{msg}");
            return 2;
        }
    };
    match command {
        TrustCommand::List => {
            let store = TrustStore::load();
            let entries = store.entries();
            if entries.is_empty() {
                println!("（信任库为空）");
                return 0;
            }
            println!("FINGERPRINT\tNAME\tLEVEL\tPERMISSIONS");
            for (fingerprint, device) in entries {
                println!(
                    "{}\t{}\t{:?}{}\t{}",
                    fingerprint,
                    device.name,
                    device.level,
                    // 墓碑（协议 §9）：已撤销的记录仍列出，但等级列标注出来。
                    if device.revoked {
                        "（已撤销）"
                    } else {
                        ""
                    },
                    device.permissions().describe()
                );
            }
            0
        }
        TrustCommand::Expire { fingerprint, hours } => {
            let mut store = TrustStore::load();
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let expires_at = hours.map(|h| now + h * 3600);
            match store.set_authorization_expiry(&fingerprint, expires_at) {
                Ok(true) => {
                    match hours {
                        Some(h) => println!("OK: {fingerprint} 控制授权将在 {h} 小时后到期"),
                        None => println!("OK: {fingerprint} 控制授权改为永不过期"),
                    }
                    0
                }
                Ok(false) => {
                    eprintln!("ERR: 信任库里没有该指纹，或到期时间未变化（未改动任何记录）：{fingerprint}");
                    1
                }
                Err(e) => {
                    eprintln!("ERR: 设置控制授权到期失败：{e}");
                    1
                }
            }
        }
        TrustCommand::Unrevoke { fingerprint } => {
            let mut store = TrustStore::load();
            match store.unrevoke(&fingerprint) {
                Ok(true) => {
                    println!("OK: {fingerprint} 已解除撤销（可重新配对连接）");
                    0
                }
                Ok(false) => {
                    eprintln!("ERR: 信任库里没有该指纹，或该记录本就未被撤销（未改动任何记录）：{fingerprint}");
                    1
                }
                Err(e) => {
                    eprintln!("ERR: 解除撤销失败：{e}");
                    1
                }
            }
        }
        TrustCommand::SetPermissions { fingerprint, bits } => {
            let mut store = TrustStore::load();
            match store.set_permissions(&fingerprint, bits) {
                Ok(true) => {
                    println!(
                        "OK: {fingerprint} 权限已设为 {}",
                        PermissionBits::new(bits).describe()
                    );
                    0
                }
                Ok(false) => {
                    eprintln!("ERR: 信任库里没有该指纹（未改动任何记录）：{fingerprint}");
                    1
                }
                Err(e) => {
                    eprintln!("ERR: 写入权限失败：{e}");
                    1
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// 正例：`trust expire <fingerprint> <小时|never>` 可解析（R-31 / 协议 §12）。
    #[test]
    fn parse_expire_command() {
        let cmd = parse_args(&["expire".to_string(), "fp1".to_string(), "24".to_string()])
            .expect("应解析成功");
        assert_eq!(
            cmd,
            TrustCommand::Expire {
                fingerprint: "fp1".to_string(),
                hours: Some(24)
            }
        );
        let never = parse_args(&["expire".to_string(), "fp1".to_string(), "never".to_string()])
            .expect("应解析成功");
        assert_eq!(
            never,
            TrustCommand::Expire {
                fingerprint: "fp1".to_string(),
                hours: None
            }
        );
        // 反例：0 小时非法（永不过期请写 never）。
        assert!(parse_args(&["expire".to_string(), "fp1".to_string(), "0".to_string()]).is_err());
    }

    /// 正例：`trust unrevoke <fingerprint>` 可解析（R-26 / 协议 §9）。
    #[test]
    fn parse_unrevoke_command() {
        let cmd = parse_args(&["unrevoke".to_string(), "fp123".to_string()]).expect("应解析成功");
        assert_eq!(
            cmd,
            TrustCommand::Unrevoke {
                fingerprint: "fp123".to_string()
            }
        );
    }

    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    /// 正例：两种子命令都能解析。
    #[test]
    fn parse_accepts_list_and_perms() {
        assert_eq!(parse_args(&args(&["list"])).unwrap(), TrustCommand::List);
        assert_eq!(
            parse_args(&args(&["perms", "fp-1", "view,input"])).unwrap(),
            TrustCommand::SetPermissions {
                fingerprint: "fp-1".into(),
                bits: 0b0000_0011,
            }
        );
    }

    /// 反例：缺参 / 未知子命令 / 非法权限位 → 用法错误（不猜、不静默当 0）。
    #[test]
    fn parse_rejects_bad_usage() {
        assert!(parse_args(&args(&[])).is_err());
        assert!(parse_args(&args(&["nope"])).is_err());
        assert!(parse_args(&args(&["perms", "fp-1"])).is_err());
        assert!(parse_args(&args(&["perms", "fp-1", "bogus"])).is_err());
    }
}
