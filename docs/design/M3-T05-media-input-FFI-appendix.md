# M3-T05 媒体/输入 FFI 面设计 · 附录

主文档：`M3-T05-media-input-FFI.md`。本附录承载展开证据与实现明细；证据 file:line 相对仓库根，均经 2026-12-17 本机（Windows）实测核验。

## 附录 A：客户端管线全量事实

### A.1 视频包发送细节（Host）
- SecureFrameSender::send_frame（hermitix-transport/src/secure.rs:190-229）：frame_id wrapping_add(1)（191）；AAD=build_aad(session_id, epoch, STREAM_VIDEO, frame_id)（192-197）；total = ceil(密文长/1400)，>u16::MAX 拒绝（203-207）；每片包 = magic+stream+fid+idx+total+epoch+len+payload（212-220）；每 8 片 sleep 250µs（VIDEO_BURST_LEN/PAUSE，37-39、224-226）。
- 音频发送同构无 burst 让出（secure/audio.rs:59-95）。

### A.2 视频包接收细节（Client）
- SecureFrameReceiver::feed_packet（secure.rs:364-452）：magic/stream 校验（365-367）；头长校验（369-372）；BE 解析 fid/idx/total/epoch/len（373-377）；total==0 || idx>=total || 长度不符或 epoch 异常（EpochWindow.classify 仅放行 Current/PreviousInWindow）→ malformed（378-390）；frame_id ≤ last_emitted → stale（391-394、428-431）；重组窗 oldest_kept = newest-7（MAX_ASSEMBLING_FRAMES=8，41、396-403）；重复分片 → duplicates（416-419）；完整后拼密文 → AEAD 解密（432-444）；认证失败 → auth_failed 丢帧（446-450）；成功后清除更早帧（441-443）。
- 诊断计数 FrameReceiveStats（secure.rs:240-260）：packets/malformed/stale/duplicates/incomplete_dropped/completed/auth_failed/assembling/newest_frame；客户端每 2s 上报一次（client_frames.rs:202-212）。
- detached 模式：接收器由外部分发循环喂数据报（secure.rs:321-335 detached）。

### A.3 FrameMeta 尾随段细节
- 格式 `媒体 | meta JSON | HXFM(4) | json_len u16 BE`（hermitix-core/src/consts.rs:42-44）；append_frame_meta/strip_frame_meta（model.rs:572-604）；strip 幂等——无合法尾随段返回 None（client_frames.rs:470-487）；客户端仅 protocol_version >= 2 解析（475）；mirror 标志变化报 UiMessage::MirrorView（490-493）。
- 主机仅 HDR 或 mirror 时附加（pipe.rs:274-276 needs_frame_meta；host_cpu.rs:226-235 mirror 附加；host_gpu.rs:480、564 tag_payload）。

### A.4 H264 解码适配细节
- lp_to_annexb（client_frames.rs:495；hermitix-media annexb 模块）；sps::frame_size 测分辨率（496-509）；分辨率变化弃旧 MFT 创新（499-506）；解码器槽懒建跨帧复用（H.264 需维持参考帧/SPS 状态，client_frames.rs:122-126 注释 + 153-157 实现）。

### A.5 看门狗与停滞
- video_stall_reason（runtime/stream.rs:13-27）：last_decoded=None 且 elapsed ≥ first_frame_grace → 无首帧；last_decoded 有且 elapsed ≥ FRAME_GAP_TIMEOUT（12s，types.rs:61）→ 中断；宽限：常规 FIRST_FRAME_TIMEOUT 10s（types.rs:59）、主机引导卡 GUIDE_FIRST_FRAME_GRACE 120s（types.rs:136；client_start.rs:312 needs_guidance）。

### A.6 §10 密钥轮换（客户端侧）
- 触发：keepalive 线程评估 RotationTriggers{age,packets,manual,epoch_jump}（client_start.rs:426-449；should_rotate）。
- 收 RekeyAck：handle_rekey_ack → RotationStep::Switch{epoch,switch_at_seq} → initiated_matches 校验 → derive_rotation_keys → receiver/command/nack/display/audio 接收器 switch_to（client_frames.rs:252-320）；grace = hermitix_crypto::KEY_ROTATION_GRACE（286）。
- 主动发起：request_rotation → 命令通道发 Rekey（client_start.rs:439；client_frames.rs:322-416 应答主机 Rekey 请求）。

## 附录 B：主机侧管线与输入注入（上下文）

### B.1 收包泵与路由
- host-packet-pump 线程（runtime/router.rs:164-195）：recv_from 读超时 200ms（193）；pump_supervise 自恢复重启，退避 100ms→2s 封顶（197-220）；pump_read_loop → router.dispatch(from, pkt)（231-234）；Windows ICMP 端口不可达瞬时错误容忍（144-156、241-247）。
- SessionRouter.dispatch（router.rs:86）：按源地址路由到各会话 mpsc session_rx；drain_pending_for/clear_pending_for 处理会话建立前 pending 包（121-141）。

### B.2 输入注入链
- run_host_input（runtime/io.rs:9-25）：raise_thread_priority(Input)（23）；SecureInputReceiver::detached（25）；display/command 通道（27-37）；Injector::new（38）；VmouseBridge 虚拟鼠标优先、失败回退 SendInput 并告知一次（41-79）；set_capture_rect（80）。
- 主循环：recv_timeout(session_rx)（io.rs:107）；轮换触发评估（115-120）；feed_packet → event（491）；last_seen 刷新（492）；权限门 requires_input_permission + PermissionGate，拒收回 PERMISSION_DENIED 码 Nack（495-535，节流 1/s）；控制权仲裁 decide_control，Deny 回 Nack + TakeoverRequest（537-589）；vmouse 注入分支（590-603）；injector.apply（621）；失败记 io.inject_fail（621-624）。
- Injector（hermitix-input/src/lib.rs:9-39）：enigo 0.6；MouseMove/MouseButton(0-4)/Scroll/Key/Chord（mods press_sequence/release_sequence 逆序）/Touch/Keepalive 忽略；capture_rect=Some → Windows SendInput(ABS|VIRTUALDESK) 精确落点（lib.rs:14-16、32-36）。

### B.3 产帧与发送
- ProducerPool（runtime/producer_pool.rs:20-91）：按 HdrGates{peer_supports_hevc,protocol_v2,client_hdr_request} 能力分桶；同能力共享一 FrameBus + 一产帧线程（42-53）；末个会话离开停桶（59-80）。
- FrameBus（runtime/frame_bus.rs:29-94）：subscribers HashMap<u64, SyncSender>；subscribe 队列上限 SUBSCRIBER_QUEUE_LIMIT=8（12、47-53）；publish try_send 失败 dropped_frames++（84-93）；SharedFrame = Arc<Vec<u8>>（26）。
- run_host_capture（runtime/pipe.rs:530-620）：CPU/GPU 后端选择；JpegSw 全软链强制 CPU（559-565）；远程会话（RDP）强制 CPU（596-605）；GPU 失败后台自动重试（524-527 注释）。
- host_cpu 产帧循环（runtime/host_cpu.rs:199-244）：encoder.encode(rgba,w,h) → (kind,media)；空输出 2s → 降 JPEG 软编（200-219）；tag_payload + mirror→append_frame_meta（226-235）；bus.publish（236）；set_producer_info（239）。
- host-video-send（runtime/host_session.rs:205-228）：frame_rx.recv_timeout(200ms) → sender.send_frame(&frame, peer) → HostTicker 每秒（client_frames.rs:54-96）。

### B.4 主机音频采集
- run_host_audio（io.rs:652-751）：PermissionGate allows_audio 门（661-680）；AudioCapturer::new（684）；device_format 上报（685-692）；SecureAudioSender::shared（694）；循环：audio_admission → read_frame → frame_to_bytes → send_frame（700-735）；10ms 节拍（745-748）。
- WASAPI loopback：默认渲染设备 Direction::Capture + AUDCLNT_STREAMFLAGS_LOOPBACK（hermitix-audio/src/capture.rs:1-7）；目标 48k 立体声 f32 autoconvert，不支持回落 mix 格式 + 线性重采样（capture.rs:6-7、23-25）。

## 附录 C：音频路径展开
- 格式常量（format.rs:9-19）：AUDIO_SAMPLE_RATE 48000 / AUDIO_CHANNELS 2 / AUDIO_FRAME_MS 10 / AUDIO_FRAME_SAMPLES 960 / AUDIO_FRAME_BYTES 1920；理由：10ms 对齐 WASAPI 共享模式默认周期（format.rs:6-7）。
- 序列化：frame_to_bytes/frame_from_bytes i16 LE 交错（format.rs:30-44）；mono_to_stereo/stereo_to_mono（46-62）。
- 抖动缓冲策略（jitter.rs:1-11、35-120）：预填充 3 帧（30ms）起播；容量 40 帧（400ms）超出丢最早追实时；晚到（seq < next_seq）丢弃；重复忽略；乱序按 seq 有序插入；空洞补静音计 gaps；欠载调用方补静音计 underruns；set_prefill_frames 热调（70-82，clamp 1-10，容量=4×prefill）。
- 客户端播放循环（io.rs:752-797）：AudioPlayer::new（WASAPI 共享模式渲染，50ms 设备缓冲 player.rs:15-16）；audio_on 门控（773-777）；gain=volume 位（767）；欠载/关断写全零静音（763、779）；500ms AudioLevel 上报（786-790）。
- 客户端接收侧（client_frames.rs:438-459）：audio_rx.feed_packet → (seq, plain) → frame_from_bytes → gate 开则 jb.push；每 100 帧报 AudioLevel。
- 平台边界：player.rs:130-153 / capture.rs:206-229 非 Windows 返回 Media 错误；Cargo.toml wasapi 为 cfg(windows) target 依赖 → hermitix-client 不依赖这两个设备实现（只 jitter/format）。

## 附录 D：投递方式评分明细 + NAPI

### D.1 评分表（1-5，高优）
| 方案 | 延迟 | CPU | 壳复杂度 | NAPI 可行 | 演化 | 总分 |
|---|---|---|---|---|---|---|
| A 推式回调（推荐） | 5 | 5 | 4 | 4 | 5 | **23** |
| B 拉取 read_frame | 2 | 2 | 5 | 5 | 3 | 17 |
| C 裸字节流 | 4 | 4 | 1 | 3 | 1 | 13 |
评分注：延迟——A 按生产节奏投递（帧完成即推）；B 轮询间隔=延迟下限（30fps→≥33ms 均值）；C 需壳重组多一轮缓冲。CPU——A 无空转唤醒；B 需 ≥30Hz 轮询或睡眠引入迟滞；C 发送侧开销低但壳侧重组/解密成本全计入壳。壳复杂度——A 需 marshal 到渲染/音频线程（Swift DispatchQueue / Android Handler）；B 最简；C 需壳实现 AEAD+分片重组+编解码封装（不现实）。NAPI——A 需 napi_threadsafe_function 包装（成熟 API）；B 直调；C 符号多。演化——A 可在 callback interface 加方法不破坏既有壳代码；B 亦可扩展但轮询语义固定；C 泄漏协议，任何协议变更即破坏壳。

### D.2 背压与队列取舍
v1 同步回调（无队列）：壳回调慢会直接拖慢分发线程 = 天然背压，符合「低延迟优先」；视频看门狗 12s（stream.rs:24）防无限停滞；音频线程独立，音频回调迟滞不影响视频。若真机实测卡顿：引入有界队列（N=2-3 帧）+ 丢最旧，对齐 FrameBus 语义（frame_bus.rs:88-91），P2+ 决策点。

### D.3 NAPI（鸿蒙）细节
- 现状：hermitix_napi.cpp（13KB）手写 NAPI 模块，直调 uniffi C ABI；hermitix_ffi.h 声明 uniffi_hermitix_bindings_fn_func_list_hosts/connect/core_version + fn_method_session_* + clone/free_session（platforms/harmony/napi/hermitix_ffi.h:98-115）；文件头明确需逐符号核对（hermitix_ffi.h:8）。
- 新面影响：callback interface MediaSink 生成一套新符号（方法调用封装 + Arc clone/free + 回调注册）；Session 新方法按 fn_method_session_start_media/set_audio_enabled/stop_media/send_input 命名。P3 同步更新 hermitix_ffi.h + hermitix_napi.cpp + Index.d.ts。
- 回调方向：Rust 线程 → ArkTS 须经 napi_threadsafe_function（napi_create_threadsafe_function）；MediaSink 的 NAPI 实现 = threadsafe function 队列 + ArkTS 侧 dispatch。此为 P3 主要新增工作量。
- 验证：本机（Windows）无 OHOS NDK → P3 验收允许降级为「C 头语法检查 + 符号清单人工核对」；真机验证交 M3-T08 矩阵。

## 附录 E：抽取清单（twin → hermitix-client 映射）

| twin 源 | 落点 | 适配 |
|---|---|---|
| client_frames.rs:128-601 分发循环 | dispatch.rs | UiMessage::Frame → sink.on_video_frame；tr!/trf! → tracing；去 RevocationWatch（193-200）、UI 诊断（202-212）；保留 §10 密钥切换（252-404） |
| client_frames.rs:438-459 音频喂入 | dispatch.rs | jitter.push 不变 |
| io.rs:752-797 播放节拍 | audio.rs | AudioPlayer → sink.on_audio_frame；静音/电平语义不变 |
| client_start.rs:326-355 发送器接线 | input.rs/lib.rs | SecureInputSender::shared + Mutex<Option<>> 句柄（runtime.rs:127-149 模式不变） |
| client_start.rs:398-462 keepalive | lib.rs | 2s 心跳 + 轮换触发评估（426-449）不变 |
| client_start.rs:467-481 线程编排 | lib.rs | 线程名 client-* → media-*；stop/join 不变 |
| stream.rs:13-27 看门狗 | dispatch.rs | 原样（无 UI 耦合） |
原样复用（不搬运）：hermitix-transport secure::*（收发/重组/轮换/命令/显示/Nack）、hermitix-audio jitter+format、hermitix-media decoder/annexb/sps、hermitix-core model/consts/error_codes。
不抽取：UiMessage/types.rs UI 类型、tr!/i18n、Config、RevocationWatch、HostTicker UI 上报、vmouse/SendInput（主机侧）、FrameBus/ProducerPool（主机侧）。
落点论证：hermitix-session = 纯握手/密钥建立（hermitix-session/src/lib.rs:1-23），不含媒体帧，混入会把 UDP 收包线程拖进协议库；hermitix-bindings 须保持薄壳（现 493 行门面），twin 无法复用带 FFI 依赖的 crate。
分叉治理（R7）：hermitix-client 单测镜像 twin 管线测试（tests_b.rs 帧重组用例、tests_multi_client_e2e.rs）；twin 委派完成前两侧改动须互相参照（PR 触 client_frames.rs 须查 hermitix-client 是否需同步）；委派完成后删 twin 侧副本。

## 附录 F：设计备案与语法注记
- M3-T05 命名差异：里程碑表（docs/研发实施/里程碑-分1-1 里程碑总览.md:70-77）M3-T01=bindings 稳定面、M3-T04=iOS 壳、M3-T05=鸿蒙 ArkUI 壳 + NAPI；平台适配文档（docs/平台适配/大屏与鸿蒙-分2-2:9、16）记 NAPI 胶水已落地（M3-T01）、媒体通道接线属 M3-T05。本任务按 lead 指派 = 媒体/输入 FFI 面设计（两种读法兼容：媒体面是鸿蒙壳起流的前置）。建议主会话确认里程碑表口径。
- UniFFI 0.29 UDL 语法要点（本稿所用）：callback interface 支持（生成 Rust trait + Arc）；`bytes` = sequence<u8>；`float`/`double` = f32/f64；dictionary 可选字段用 `?`；[Error] interface 成员 = 变体；顶层 enum 支持；enum 成员规避 Rust 关键字（move → move_finger）。
- 错误码登记表唯一真相源：hermitix-core/src/error_codes.rs（hermitix.udl:32-33；hermitix-bindings/src/lib.rs:31-33）

## 验收裁决（主会话 · 2026-12-17）

验收通过：五部分齐全、尺寸达标；引用抽查三处（decoder.rs:90-128 H264/HEVC 仅 MF、secure.rs:44-63 流分流常量与 23B 头、client_frames.rs:128 run_client_frames）与代码一致；git 确认零既有文件改动、HEAD 未动。

命名裁决：本工作流**不占用**里程碑表 M3-T05 编号（里程碑-分1-1 总览:74 登记 M3-T05=鸿蒙 ArkUI 壳 + NAPI）；登记为「**M3-T01 扩展——媒体/输入 FFI 面**」，系 M3-T02/T04/T06「起流」验收的前置地基。文档标题与正文中的「M3-T05」字样按本裁决理解。；新面只复用现有码（0x4xxx Decode 域、0x5xxx Input 域、0x8xxx Network 域、0x9002 TrustRevoked 等）。
- 测试参照模式：hermitix-integration/examples/e2e_closed_loop.rs（HandshakeResponder 回环 + tag_payload 合成帧 + SecureFrameSender/Receiver 往返）；hermitix-bindings/src/lib.rs:350-358 spawn_host 测试助手。
- 核对声明：本设计为只读调研，零代码改动；所有引用 file:line 经 2026-12-17 本机（Windows）核验。