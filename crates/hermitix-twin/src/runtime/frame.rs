//! runtime 的 frame 段（按规则 22 拆出）。

use super::*;

/// Tier2 编码：GPU→CPU 读回（NV12 或 P010，按当前编码链）→ CPU 样本编码。
#[cfg(windows)]
pub(crate) fn tier2_encode(pipe: &mut HostGpu, tw: u32, th: u32) -> Result<Vec<u8>> {
    let (bytes, _pitch) = pipe
        .conv
        .as_mut()
        .ok_or_else(|| HermitixError::Capture("GPU 转换器缺失".into()))?
        .readback_nv12()?;
    if pipe.hdr {
        pipe.encoder.encode_p010(&bytes, tw, th)
    } else {
        pipe.encoder.encode_nv12(&bytes, tw, th)
    }
}

/// 流目标尺寸：宽=0 为原生；高=0 按宽度等比缩窄；宽和高均非 0 时精确输出。
/// 宽高始终取偶，满足 NV12/H.264；最小 2×2。
pub(crate) fn target_size_for(w: u32, h: u32, settings: &VideoSettings) -> (u32, u32) {
    let even = |value: u32| value.max(2) & !1;
    if settings.stream_width == 0 {
        return (even(w), even(h));
    }
    if settings.stream_height > 0 {
        return (even(settings.stream_width), even(settings.stream_height));
    }
    let max_width = settings.stream_width.max(2);
    let (w, h) = if w > max_width {
        (max_width, h.saturating_mul(max_width) / w.max(1))
    } else {
        (w, h)
    };
    (even(w), even(h))
}

/// 从 VDD 帧通道取一帧并按目标尺寸缩放。
///
///
/// `secure_desktop` 的锁屏回退只在**控制台会话**有效（它自带会话硬门，
/// RDP 会话直接拒绝）。而 VDD 通道是驱动侧共享纹理，与会话无关——
/// 锁屏、RDP、用户切换下都能读到画面。这是「RDP 下也要看到锁屏」
/// 这个核心需求唯一稳定的路径。
///
/// # 失败语义
///
/// 任何失败（通道未就绪/设备重建/格式不符）都返回 None 交给调用方落回
/// 既有路径，**不向上抛错**——VDD 是增强而非前提，不能因为它不可用
/// 就让整个采集失败。
#[cfg(windows)]
/// 把 VDD 取帧结果转成「有帧就用，任何失败都落回」。
///
///
/// 这是锁屏捕获链路的**核心安全属性**：VDD 是增强而非前提。
/// 四种结果——`Ok(Some)` / `Ok(None)` / `Err(Reinit)` / `Err(Fatal)`——
/// 前三者之后的三种都必须落回既有采集路径，**绝不向上抛错**。
///
/// 该属性此前只由返回类型 `Option` 隐式保证，没有测试锁定。
/// 若日后有人把 `Err(_) => None` 改成 `Err(e) => return Err(e)`（或用 `?` 传播），
/// 编译照样通过，但语义已变：一次通道抖动就会让**整个采集失败**，
/// 用户完全看不到画面——比没有 VDD 更糟。
///
pub(crate) fn vdd_frame_or_fallback(
    // 用全限定的 std::result::Result：本模块经 `use` 引入了 hermitix_core 的
    // 单参类型别名 `Result<T>`，直接用 `Result<A, B>` 会被解析成那个别名。
    r: std::result::Result<Option<crate::vdd_channel::VddFrame>, crate::vdd_channel::VddError>,
) -> Option<crate::vdd_channel::VddFrame> {
    match r {
        Ok(Some(frame)) => Some(frame),
        // 通道未就绪（Ok(None)）：本次没有新帧，落回常规采集。
        Ok(None) => None,
        // 设备重建 / 无驱动 / 格式不符：一律落回，不区分原因、不上抛。
        Err(_) => None,
    }
}
pub(crate) fn try_vdd_frame(
    vdd: &mut crate::vdd_channel::VddChannel,
    settings: &VideoSettings,
) -> Option<(Vec<u8>, u32, u32)> {
    use image::imageops::FilterType;
    // 等待上限取一个帧周期（并钳到 50ms 内）。
    //
    // 「恰好这一微秒事件已就绪」时拿到帧——采集循环每 16ms 迭代一次，
    // 绝大多数时候事件还没到，于是全部落回 GDI；锁屏下 GDI 抓的是黑屏，
    // 这条路等于没接。（第 17 轮接线时留的缺陷，本轮修正。）
    // 设 50ms 上限：驱动真掉链子时不把采集流水线卡死。
    let wait = std::time::Duration::from_millis(1000 / settings.fps.clamp(1, 240) as u64)
        .min(std::time::Duration::from_millis(50));
    let r = vdd.next_frame(wait);
    // 真实错误（Fatal）先记原因——日志留在调用侧，落回决策本身进纯函数。
    if let Err(crate::vdd_channel::VddError::Fatal(m)) = &r {
        tracing::debug!("VDD 帧通道不可用，落回常规采集：{m}");
    }
    let Some(frame) = vdd_frame_or_fallback(r) else {
        // 通道未就绪 / 设备重建 / 无驱动 / 格式不符：本次落回常规采集。
        return None;
    };
    // 驱动若反复给同一帧（卡住/重复 present），帧序号不会前进——
    // 此时即使色彩正常，远程看到的也是静止画面。记 debug 便于事后区分
    // 「真冻结」与「本就没新帧」（后者 next_frame 会返回 Ok(None) 落回 GDI）。
    tracing::debug!(
        frame_counter = frame.frame_counter,
        w = frame.width,
        h = frame.height,
        "VDD 帧已读取"
    );
    let target = target_size_for(frame.width, frame.height, settings);
    if (frame.width, frame.height) == target {
        return Some((frame.rgba, frame.width, frame.height));
    }
    let image = image::RgbaImage::from_raw(frame.width, frame.height, frame.rgba)?;
    let resized = image::imageops::resize(&image, target.0, target.1, FilterType::Triangle);
    Some((resized.into_raw(), target.0, target.1))
}
/// CPU 主动采集并按同一目标尺寸规则缩放；GPU 与 CPU 的设置语义一致。
pub(crate) fn capture_cpu_frame(
    capturer: &mut Capturer,
    settings: &VideoSettings,
    // 锁屏/RDP/用户切换下都读得到画面。None = 驱动不在或未启用，
    // 行为与本轮之前完全一致。
    #[cfg(windows)] vdd: Option<&mut crate::vdd_channel::VddChannel>,
    #[cfg(not(windows))]
    #[allow(unused_variables)]
    vdd: Option<()>,
) -> Result<(Vec<u8>, u32, u32)> {
    // 应用窗口采集源（AppTile 数据链路②c）：客户端指定了窗口 → PrintWindow 抓帧。
    // 每帧边界读原子（切换下一帧生效，不拆管线、不重建编码器——最小方案）；
    // 窗口已关/抓取失败 → 落回下方桌面链（与 capture_window 落回同口径），
    // 落回日志 1s 节流（窗口关闭时帧循环 30~60fps 不刷屏）。GPU(DXGI) 主管线
    // 不做逐窗采集（run_host_capture 裁决：窗口源激活时不起 GPU 管线）。
    #[cfg(windows)]
    if crate::window_capture::capture_target_is_window() {
        let target_w = target_size_for(capturer.size().0, capturer.size().1, settings);
        if let Some(fr) = crate::window_capture::capture_app_frame_scaled(target_w) {
            return Ok(fr);
        }
        if crate::window_capture::should_log_window_fallback() {
            tracing::warn!("应用窗口采集失败（窗口可能已关闭），本次落回桌面采集");
        }
    }
    // 而下面的 secure_desktop 回退只在控制台会话有效。任何失败都落回，
    // 不影响既有路径。
    #[cfg(windows)]
    if let Some(ch) = vdd {
        if let Some(f) = try_vdd_frame(ch, settings) {
            return Ok(f);
        }
    }

    // 普通 GDI（BitBlt 默认桌面）抓到的是黑屏/错屏；改抓**当前输入桌面**
    // （Winlogon = 主机本机锁屏画面）喂给编码器——远端因此看到锁屏。
    // 仅在控制台会话实例生效（secure_desktop 自带会话硬门，RDP 会话拒绝）。
    #[cfg(windows)]
    if crate::winsession::on_secure_desktop() {
        if let Ok((bytes, w, h)) = crate::secure_desktop::capture_to_rgba() {
            let target = target_size_for(w, h, settings);
            if (w, h) == target {
                return Ok((bytes, w, h));
            }
            let image = image::RgbaImage::from_raw(w, h, bytes)
                .ok_or_else(|| HermitixError::Capture("锁屏帧缓冲尺寸异常".into()))?;
            let resized = image::imageops::resize(
                &image,
                target.0,
                target.1,
                image::imageops::FilterType::Triangle,
            );
            return Ok((resized.into_raw(), target.0, target.1));
        }
        // 抓锁屏失败（未提权/会话隔离）→ 落回常规采集，如实推流。
    }
    let target = target_size_for(capturer.size().0, capturer.size().1, settings);
    // 采集来源可配置：配了窗口标题就只推那个窗口（找不到则落回整屏并告警）。
    #[cfg(windows)]
    if !settings.capture_window.is_empty() {
        let target_w = target_size_for(capturer.size().0, capturer.size().1, settings);
        if let Some(fr) =
            crate::window_capture::capture_window_frame_scaled(&settings.capture_window, target_w)
        {
            return Ok(fr);
        }
        tracing::warn!(
            needle = %settings.capture_window,
            "指定窗口未找到或抓取失败，本次落回整屏采集"
        );
    }
    let (bytes, w, h) = capturer.capture_rgba()?;
    if (w, h) == target {
        return Ok((bytes, w, h));
    }
    let image = image::RgbaImage::from_raw(w, h, bytes)
        .ok_or_else(|| HermitixError::Capture("捕获 RGBA 缓冲尺寸异常".into()))?;
    // 双线性开销在 30fps 预算内可忽略，文字锐度可感知提升。
    let resized = image::imageops::resize(
        &image,
        target.0,
        target.1,
        image::imageops::FilterType::Triangle,
    );
    Ok((resized.into_raw(), target.0, target.1))
}
