//! 媒体/输入 FFI 接线（M3-T05 设计 P1b）：UniFFI callback interface ↔ hermitix-client 适配器
//! + InputDto→InputEvent 逐变体映射。lib.rs 保持薄壳，实体都在这里。
//!
//! 生命周期（设计 §2.3）：connect（握手）→ start_media（SinkForwarder 包壳回调对象交给
//! MediaSession 三线程）→ 运行中（Rust 线程同步回调）→ stop_media（join 后适配器随最后
//! 一个 Arc 引用释放）或 on_session_lost（终态，壳决定重连）。

use hermitix_core::{HermitixError, InputEvent, Mods, Phase, TouchPhase};

/// hermitix-client 事件汇 trait（P1a sink.rs 定义，Send+Sync）。
use hermitix_client::sink::MediaSink as ClientMediaSink;

/// 会话事件汇（UDL `callback interface MediaSink` 的 Rust 实体）。
///
/// UniFFI 0.29 UDL 约定：scaffolding 按**名字**绑定本 trait（生成 VTable 接收器 +
/// UniFFICallbackHandlerMediaSink 实现 + Box<dyn MediaSink> 的 Lift——壳对象句柄
/// lifted 成经 VTable 回调壳实现的 handler）。方法签名必须与 UDL 声明一致
/// （&self + 扁平参数；bytes/string 为拥有型 Vec<u8>/String，UDL 未加 [ByRef]）。
/// Send+Sync 超 trait：handler 跨管线线程共享（适配器 Arc 被三线程持有）。
pub trait MediaSink: Send + Sync {
    /// 一帧已解码视频：BGRA8 行主序（w*h*4 字节）；frame_id 单调递增（跳变 = 丢帧）。
    fn on_video_frame(&self, frame_id: u64, width: u32, height: u32, data: Vec<u8>);
    /// 非致命视频错误（丢帧不拆会话）；code = 稳定错误码（解码域 0x4xxx）。
    fn on_video_error(&self, code: u16, message: String);
    /// 一帧 10ms 音频：48kHz 立体声 i16 LE（1920 字节）；seq 连续，欠载 = 全零静音帧。
    fn on_audio_frame(&self, seq: u64, pcm: Vec<u8>);
    /// 主机输入回执失败（Nack）：seq = 被拒输入包的线序号。
    fn on_input_nack(&self, seq: u32, reason: String, code: u16);
    /// 会话终断（网络中断/撤销/主机断开）：壳决定是否重连（v1 重连归壳，设计 O2）。
    fn on_session_lost(&self, code: u16, message: String);
}

// ---------------------------------------------------------------------------
// 输入 DTO 类型（UDL dictionary/enum 的 Rust 实体；scaffolding 生成的 FfiConverter
// 按名字绑定到这里定义的类型，字段名/类型必须与 UDL 一致）。
// ---------------------------------------------------------------------------

/// 输入事件种类（UDL enum InputKind；成员名 = 线名，小写照 UDL）。
/// Nack/Keepalive 不在壳发送面：Nack 是主机→客户端方向、Keepalive 核心层自送。
///
/// 变体名小写 = UDL 成员名原样（scaffolding 生成的 FfiConverter 按名字绑定变体，
/// 改名即断绑定）；设计 §2.2 口径。
#[allow(non_camel_case_types)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKind {
    mouse_move,
    mouse_button,
    scroll,
    key,
    chord,
    touch,
}

/// 按键相位（InputEvent::Phase，model.rs:121-125）。变体名 = UDL 成员名（同 InputKind 注）。
#[allow(non_camel_case_types)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputPhaseDto {
    down,
    up,
    tap,
}

/// 触摸相位（InputEvent::TouchPhase，model.rs:131-135）；move_finger = TouchPhase::Move
/// （move 是 Rust 关键字，UDL 成员名规避）。变体名 = UDL 成员名（同 InputKind 注）。
#[allow(non_camel_case_types)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputTouchPhaseDto {
    down,
    move_finger,
    up,
}

/// 输入事件 DTO（平铺 + kind 判别，设计 §2.2）。字段语义 = InputEvent 对应字段
/// （model.rs:139-181）；各 kind 只读自己相关的字段（见 input_dto_to_event）。
#[derive(Debug, Clone, PartialEq)]
pub struct InputDto {
    pub kind: InputKind,
    /// mouse_move/touch 归一化坐标 0.0-1.0
    pub nx: f32,
    pub ny: f32,
    /// mouse_button：0=左 1=右 2=中
    pub button: u8,
    /// mouse_button/key
    pub down: bool,
    /// scroll 格数
    pub dx: i32,
    pub dy: i32,
    /// key/chord 键名；chord null=裸修饰
    pub key: Option<String>,
    /// chord 修饰位掩码（model.rs:53-56）
    pub mods: u8,
    /// key/chord
    pub phase: Option<InputPhaseDto>,
    pub touch_id: u32,
    pub touch_phase: Option<InputTouchPhaseDto>,
    /// touch 0.0-1.0
    pub pressure: f32,
}

// ---------------------------------------------------------------------------
// 适配器：hermitix-client 事件汇 → UniFFI callback interface 对象（壳实现）。
// ---------------------------------------------------------------------------

/// Arc 生命周期（uniffi 0.29 callback interface 约定）：壳回调对象的 Box 由本适配器
/// 持有，适配器以 Arc 被 MediaSession 三条管线线程共享；stop_media join 完成（或分发
/// 线程终断后其余线程随退）→ 最后一个 Arc 引用释放 → Box drop → uniffi 释放壳对象
/// 句柄。管线线程存活期间适配器必在场，壳回调对象不悬空。
pub struct SinkForwarder {
    inner: Box<dyn MediaSink>,
}

impl SinkForwarder {
    /// 包壳传入的 UniFFI 回调对象（start_media 参数 lifted 而来）。
    pub fn new(inner: Box<dyn MediaSink>) -> Self {
        Self { inner }
    }
}

impl ClientMediaSink for SinkForwarder {
    fn on_video_frame(&self, frame_id: u64, width: u32, height: u32, bgra: &[u8]) {
        self.inner
            .on_video_frame(frame_id, width, height, bgra.to_vec());
    }

    fn on_video_error(&self, code: u16, message: &str) {
        self.inner.on_video_error(code, message.to_string());
    }

    fn on_audio_frame(&self, seq: u64, pcm: &[u8]) {
        self.inner.on_audio_frame(seq, pcm.to_vec());
    }

    fn on_input_nack(&self, seq: u32, reason: &str, code: u16) {
        self.inner.on_input_nack(seq, reason.to_string(), code);
    }

    fn on_session_lost(&self, code: u16, message: &str) {
        self.inner.on_session_lost(code, message.to_string());
    }
}

// ---------------------------------------------------------------------------
// InputDto → InputEvent 映射（逐变体对照 model.rs:139-181）。
// ---------------------------------------------------------------------------

/// Mods 位掩码构造：Mods 的元组字段私有（core 无公开 from(u8)），用公开常量 union 组装；
/// 未登记位（0x0F 之外）= 壳传了未知修饰 → InvalidArgument（不静默丢位改变语义）。
fn mods_from_bits(bits: u8) -> Result<Mods, HermitixError> {
    let known = Mods::CTRL.bits() | Mods::ALT.bits() | Mods::SHIFT.bits() | Mods::WIN.bits();
    if bits & !known != 0 {
        return Err(HermitixError::InvalidArgument(format!(
            "mods 含未登记修饰位 0x{bits:02X}（已登记 0x01-0x08）",
        )));
    }
    let mut mods = Mods::NONE;
    if bits & Mods::CTRL.bits() != 0 {
        mods = mods.union(Mods::CTRL);
    }
    if bits & Mods::ALT.bits() != 0 {
        mods = mods.union(Mods::ALT);
    }
    if bits & Mods::SHIFT.bits() != 0 {
        mods = mods.union(Mods::SHIFT);
    }
    if bits & Mods::WIN.bits() != 0 {
        mods = mods.union(Mods::WIN);
    }
    Ok(mods)
}

/// 按键相位映射（InputPhaseDto → Phase）。
fn phase_from_dto(phase: InputPhaseDto) -> Phase {
    match phase {
        InputPhaseDto::down => Phase::Down,
        InputPhaseDto::up => Phase::Up,
        InputPhaseDto::tap => Phase::Tap,
    }
}

/// 触摸相位映射（InputTouchPhaseDto → TouchPhase；move_finger = Move）。
fn touch_phase_from_dto(phase: InputTouchPhaseDto) -> TouchPhase {
    match phase {
        InputTouchPhaseDto::down => TouchPhase::Down,
        InputTouchPhaseDto::move_finger => TouchPhase::Move,
        InputTouchPhaseDto::up => TouchPhase::Up,
    }
}

/// InputDto → InputEvent 逐变体映射。各 kind 读取的字段：
/// - mouse_move → MouseMove{nx, ny}
/// - mouse_button → MouseButton{button, down}
/// - scroll → Scroll{dx, dy}
/// - key → Key{key, down}（key 缺失 = InvalidArgument）
/// - chord → Chord{mods, key, phase}（phase 缺失 = InvalidArgument；key 可 None=裸修饰；
///   mods 未登记位 = InvalidArgument）
/// - touch → Touch{id, phase, nx, ny, pressure}（touch_phase 缺失 = InvalidArgument）
///
/// v2 门不在本层：Chord/Touch 对协议 < 2 的旧对端由 transport secure.rs:548-555 拒绝
/// （Protocol 码），映射层不重复判定。
pub fn input_dto_to_event(dto: &InputDto) -> Result<InputEvent, HermitixError> {
    match dto.kind {
        InputKind::mouse_move => Ok(InputEvent::MouseMove {
            nx: dto.nx,
            ny: dto.ny,
        }),
        InputKind::mouse_button => Ok(InputEvent::MouseButton {
            button: dto.button,
            down: dto.down,
        }),
        InputKind::scroll => Ok(InputEvent::Scroll {
            dx: dto.dx,
            dy: dto.dy,
        }),
        InputKind::key => {
            let key = dto.key.as_deref().ok_or_else(|| {
                HermitixError::InvalidArgument("key 事件缺少 key 键名字段".into())
            })?;
            Ok(InputEvent::Key {
                key: key.to_string(),
                down: dto.down,
            })
        }
        InputKind::chord => {
            let phase = dto.phase.ok_or_else(|| {
                HermitixError::InvalidArgument("chord 事件缺少 phase 字段".into())
            })?;
            Ok(InputEvent::Chord {
                mods: mods_from_bits(dto.mods)?,
                key: dto.key.clone(),
                phase: phase_from_dto(phase),
            })
        }
        InputKind::touch => {
            let phase = dto.touch_phase.ok_or_else(|| {
                HermitixError::InvalidArgument("touch 事件缺少 touch_phase 字段".into())
            })?;
            Ok(InputEvent::Touch {
                id: dto.touch_id,
                phase: touch_phase_from_dto(phase),
                nx: dto.nx,
                ny: dto.ny,
                pressure: dto.pressure,
            })
        }
    }
}
