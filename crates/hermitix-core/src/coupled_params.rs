//! 双端显示参数的耦合同步（R3）。
//!
//! 从 `display_profile.rs` 按规则 22（单代码文件 ≤800 行）拆出。

use serde::{Deserialize, Serialize};

use crate::{ClientDisplay, HostDisplay};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CoupledParam {
    /// 分辨率：两端必须一致，否则缩放/letterbox。
    Resolution,
    /// 帧率：两端必须一致，否则浪费带宽或卡顿。
    Fps,
    /// HDR：两端必须一致，否则色调映射错误。
    Hdr,
}

impl CoupledParam {
    /// 所有耦合参数。
    pub const ALL: [CoupledParam; 3] = [
        CoupledParam::Resolution,
        CoupledParam::Fps,
        CoupledParam::Hdr,
    ];

    /// 用户可读名称。
    pub fn label(self) -> &'static str {
        match self {
            CoupledParam::Resolution => "分辨率",
            CoupledParam::Fps => "帧率",
            CoupledParam::Hdr => "HDR",
        }
    }
}

/// 同步来源：用户在哪一侧改的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncSource {
    /// 在服务端设置页修改 → 同步到客户端配置。
    Host,
    /// 在客户端设置页修改 → 同步到服务端配置。
    Client,
}

/// 同步结果：记录实际改了什么，供 UI 提示「已同步 N 项」。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncReport {
    /// 被同步的参数（去重）。
    pub synced: Vec<CoupledParam>,
}

impl SyncReport {
    /// 是否发生了同步。
    pub fn any(&self) -> bool {
        !self.synced.is_empty()
    }
    /// 用户可读摘要。
    pub fn summary(&self) -> String {
        if self.synced.is_empty() {
            return String::new();
        }
        let names: Vec<&str> = self.synced.iter().map(|p| p.label()).collect();
        format!("已同步：{}", names.join("、"))
    }
}

/// 把耦合参数从一侧同步到另一侧。
///
/// `source` 决定方向；只同步 `CoupledParam::ALL` 里的参数，
/// 非耦合参数（`screens`、`blank_screen`）保持各自原值不动。
///
/// 返回实际同步了哪些参数。
pub fn sync_coupled_params(
    host: &mut HostDisplay,
    client: &mut ClientDisplay,
    source: SyncSource,
) -> SyncReport {
    let mut report = SyncReport::default();

    match source {
        SyncSource::Host => {
            // 服务端 → 客户端
            if client.profile.resolution != host.profile.resolution {
                client.profile.resolution = host.profile.resolution;
                report.synced.push(CoupledParam::Resolution);
            }
            if client.profile.fps != host.profile.fps {
                client.profile.fps = host.profile.fps;
                report.synced.push(CoupledParam::Fps);
            }
            if client.profile.hdr != host.profile.hdr {
                client.profile.hdr = host.profile.hdr;
                report.synced.push(CoupledParam::Hdr);
            }
        }
        SyncSource::Client => {
            // 客户端 → 服务端
            if host.profile.resolution != client.profile.resolution {
                host.profile.resolution = client.profile.resolution;
                report.synced.push(CoupledParam::Resolution);
            }
            if host.profile.fps != client.profile.fps {
                host.profile.fps = client.profile.fps;
                report.synced.push(CoupledParam::Fps);
            }
            if host.profile.hdr != client.profile.hdr {
                host.profile.hdr = client.profile.hdr;
                report.synced.push(CoupledParam::Hdr);
            }
        }
    }

    report
}

// ============================ 网络与加密配置 ============================

#[cfg(test)]
mod tests {
    use super::*;
    // 耦合测试要构造双端 display profile，类型在 display_profile（拆分后跨模块引用）。
    use crate::display_profile::{DisplayProfile, HdrMode, Resolution, ScreenSelection};

    #[test]
    fn sync_host_to_client_copies_coupled_params() {
        let mut host = HostDisplay::default();
        host.profile.resolution = Some(Resolution::new(1920, 1080));
        host.profile.fps = Some(60);
        host.profile.hdr = HdrMode::Sdr;

        let mut client = ClientDisplay::default();
        // 客户端原本不同
        client.profile.fps = Some(30);
        client.profile.hdr = HdrMode::Hdr;

        let report = sync_coupled_params(&mut host, &mut client, SyncSource::Host);

        assert_eq!(client.profile.resolution, Some(Resolution::new(1920, 1080)));
        assert_eq!(client.profile.fps, Some(60));
        assert_eq!(client.profile.hdr, HdrMode::Sdr);
        assert_eq!(report.synced.len(), 3);
        assert!(report.any());
    }

    #[test]
    fn sync_client_to_host_copies_coupled_params() {
        let mut host = HostDisplay::default();
        host.profile.fps = Some(60);

        let mut client = ClientDisplay::default();
        client.profile.resolution = Some(Resolution::new(2560, 1440));
        client.profile.fps = Some(30);
        client.profile.hdr = HdrMode::Hdr;

        let report = sync_coupled_params(&mut host, &mut client, SyncSource::Client);

        assert_eq!(host.profile.resolution, Some(Resolution::new(2560, 1440)));
        assert_eq!(host.profile.fps, Some(30), "客户端改的帧率必须同步到服务端");
        assert_eq!(host.profile.hdr, HdrMode::Hdr);
        assert_eq!(report.synced.len(), 3);
    }

    #[test]
    fn sync_does_not_touch_uncoupled_params() {
        // 显式构造而非 default()+赋值（clippy::field_reassign_with_default）
        let mut host = HostDisplay {
            profile: DisplayProfile {
                screens: ScreenSelection::Primary,
                ..DisplayProfile::default()
            },
            blank_screen: true,
        };

        let mut client = ClientDisplay::default();
        client.profile.screens = ScreenSelection::Multiple(vec![0, 1]);

        sync_coupled_params(&mut host, &mut client, SyncSource::Host);

        // 非耦合参数必须各保持原值
        assert!(host.blank_screen, "关屏是服务端专属，不能被同步覆盖");
        assert_eq!(host.profile.screens, ScreenSelection::Primary);
        assert_eq!(
            client.profile.screens,
            ScreenSelection::Multiple(vec![0, 1]),
            "客户端多屏选择不能被服务端覆盖"
        );
    }

    #[test]
    fn sync_reports_only_actual_changes() {
        let mut host = HostDisplay::default();
        let mut client = ClientDisplay::default();
        // 两侧默认完全一致 → 无变化
        let report = sync_coupled_params(&mut host, &mut client, SyncSource::Host);
        assert!(!report.any(), "两侧已一致时不应报告同步");
        assert_eq!(report.summary(), "");

        // 只改一项
        host.profile.fps = Some(60);
        let report = sync_coupled_params(&mut host, &mut client, SyncSource::Host);
        assert_eq!(report.synced, vec![CoupledParam::Fps]);
        assert_eq!(report.summary(), "已同步：帧率");
    }

    #[test]
    fn sync_is_idempotent() {
        let mut host = HostDisplay::default();
        host.profile.fps = Some(60);
        host.profile.hdr = HdrMode::Sdr;
        let mut client = ClientDisplay::default();

        let r1 = sync_coupled_params(&mut host, &mut client, SyncSource::Host);
        assert!(r1.any());
        // 再同步一次不应再有变化
        let r2 = sync_coupled_params(&mut host, &mut client, SyncSource::Host);
        assert!(!r2.any(), "重复同步必须幂等");
    }
}
