# M3-T05 媒体/输入 FFI 面设计

状态：设计稿（只读调研，零代码改动）· 2026-12-17 · 结论均经本机代码实测核验，证据 file:line 相对仓库根；注释只作线索。展开证据与明细见 `M3-T05-media-input-FFI-appendix.md`（附录 A-F）。
备案：仓库无 docs/design/ 惯例（既有设计文档在 docs/研发实施/），按任务书新建；M3-T05 命名与里程碑表登记（鸿蒙 ArkUI 壳，docs/研发实施/里程碑-分1-1:74）有差异，已报主会话裁决。

## 0. 结论摘要（推荐）

| # | 决策点 | 推荐 | 被否方案 |
|---|---|---|---|
| 1 | 视频/音频帧投递 | **推式回调接口 MediaSink**（Rust 线程 → 壳） | 拉取轮询（延迟/CPU 劣）；裸字节流（协议泄漏） |
| 2 | 输入事件 | **UDL dictionary InputDto 直传**（kind 判别 + 平铺字段，Rust 映射 InputEvent） | serde JSON 字节流（壳耦合内部线格式） |
| 3 | 抽取落点 | **新 crate hermitix-client**（平台无关客户端管线）；bindings 薄壳；session 不动 | 扩 session（关注点错配）；放 bindings（twin 无法复用） |
| 4 | twin 存续 | **第一期零改动**；twin 委派重构列后续任务 | 立即委派（已发布应用回归风险） |
| 5 | 错误面 | **复用 HermitixFfiError，不新增变体** | 新增变体（UDL [Error] 变更 = 破坏性） |
| 6 | 分期 | **3 期 + 1 后续**，每期独立可验证 | — |

## 1. 管线事实（要点；全量展开与穷尽引用见附录 A-C）

- **单端口分流**：UDP 48010 唯一入口（hermitix-core/src/consts.rs:6-8）；握手魔数 HXP1 / 加密流 HXS1（consts.rs:12、14）；按 magic + 第 5 字节 stream 号分流：0 视频/1 输入/2 音频/3 显示/4 显示回执/5 Nack/6 指令/7 指令回执（hermitix-transport/src/secure.rs:44-63、112-137）。
- **视频帧线格式**：`HXS1|stream=0|fid u64|idx u16|total u16|epoch u32|len u16|密文`（头 23B）（secure.rs:2、208-227）；≤1400B/片（consts.rs:16）；AEAD av_key 域，AAD=session|epoch|stream|seq（secure.rs:9、436）；重组窗 8 帧、stale 判定、认证失败丢帧（secure.rs:41、364-452）。帧明文 = kind(1B)+媒体字节（hermitix-core/src/model.rs:490-506）；kind 0=JPEG 1=H264 2=H265（model.rs:454-462）；v2 尾随 FrameMeta HXFM（consts.rs:42-44；剥离 client_frames.rs:475-487）。
- **客户端分发（抽取核心）**：run_client_frames 单线程（hermitix-twin/src/runtime/client_frames.rs:128-601）：recv → 分流（234）→ 重组解密 feed_packet（461）→ unpack（463）→ H264 SPS 测尺寸/重建解码器（494-510）→ decode → (w,h,BGRA8)（530）→ UiMessage::Frame 发 UI（585）；frame_id 跳变计丢帧（539-545）；看门狗：无首帧 10s/引导 120s、中断 12s 拆会话（runtime/stream.rs:13-27）；§10 轮换 RekeyAck→switch_to（client_frames.rs:252-404）。
- **解码平台边界**：JPEG 跨平台软解（hermitix-media/src/decoder.rs:17-35）；H264/HEVC 仅 Windows MF（decoder.rs:90-128；media/src/lib.rs:20-21）；非 Windows 显式报错（decoder.rs:125-128）。
- **音频**：48k 立体声 i16 10ms 帧 = 960 样本 = 1920B（hermitix-audio/src/format.rs:1-19）；stream=2 与视频同构（secure/audio.rs:8、59-95）；分发线程喂 jitter.push（client_frames.rs:438-459）；client-audio 线程 10ms 节拍 pop→play、欠载写静音（runtime/io.rs:752-797）；抖动缓冲纯逻辑平台无关（jitter.rs:35-108）；播放 WASAPI 仅 Windows（player.rs:130-153）。
- **输入发送（客户端）**：InputEvent 8 变体（model.rs:139-181；Chord/Touch/Nack=v2；Mods=u8 位掩码 46-56）；UI → rt.send_input（twin/src/ui/input.rs:28-34）→ Mutex<Option<SecureInputSender>>.send（twin/src/runtime.rs:127-136）；serde_json → AEAD(input_key) → `HXS1|stream=1|epoch|seq u64|len u16|密文`（secure.rs:543-576），v2 门（548-555），send_tracked 回 seq（581-584）；keepalive 2s 线程（client_start.rs:410-462），主机 8s 无认证包判死（io.rs:492）。
- **线程模型**：客户端每连接 3 线程（分发/音频/keepalive，client_start.rs:374-481）+ 重连循环；主机每会话 5 线程（router.rs:168；host_session.rs:100-228）；细节见附录 B-C。

## 2. FFI 面设计

### 2.1 投递方式：推荐推式回调（评分明细见附录 D）
视频/音频 = **推式回调接口 MediaSink**。理由：与现有推送语义同构（UiMessage::Frame，client_frames.rs:585；FrameBus 慢者丢帧 frame_bus.rs:84-93）；UniFFI 0.29 callback interface 一等公民（Swift/Kotlin 生成代码成熟）；拉取式轮询间隔即延迟下限且浪费 CPU；裸字节流把 AEAD/重组/解码推给壳、违反分层（否决）。背压契约：回调在 Rust 线程同步执行，壳阻塞会拖慢分发线程（天然背压），12s 看门狗兜底（stream.rs:24）。音频：播放设备归壳（AVAudioEngine/AAudio/WASAPI），Rust 侧只留抖动缓冲+10ms 节拍，欠载投递全零静音帧（同 io.rs:779）；音量壳侧自管，v1 不上 FFI。输入：dictionary 直传（UDL 无和类型 → 平铺 + kind 判别）；JSON 字节流否决：壳耦合内部 serde 格式（secure.rs:556）且 v2 门须 Rust 侧判定（548-555）；Keepalive 不暴露（Rust 核心自送，client_start.rs:450-459）。重连：v1 壳驱动（on_session_lost → 壳重连）。

### 2.2 UDL 草案（扩展现有 hermitix.udl，风格一致）
```udl
namespace hermitix {
    // 现有面不变：list_hosts / connect / core_version（hermitix.udl:4-16）

    /// 会话事件汇：核心层线程（分发/音频）经此接口推送。
    /// 所有回调在 Rust 线程触发；壳须自行 marshal 到其渲染/音频线程，且不得阻塞。
    callback interface MediaSink {
        /// 一帧已解码视频：BGRA8 行主序（w*h*4 字节）；frame_id 单调递增（跳变 = 丢帧）。
        on_video_frame(u64 frame_id, u32 width, u32 height, bytes data);
        /// 非致命视频错误（丢帧不拆会话）；code = HermitixFfiError 码。
        on_video_error(u16 code, string message);
        /// 一帧 10ms 音频：48kHz 立体声 i16 LE（1920 字节）；seq 连续，欠载 = 全零静音帧。
        on_audio_frame(u64 seq, bytes pcm);
        /// 主机输入回执失败（Nack）：壳弹非模态提示。
        on_input_nack(u32 seq, string reason, u16 code);
        /// 会话终断（网络中断/撤销/主机断开）：壳决定是否重连。
        on_session_lost(u16 code, string message);
    };

    interface Session {
        string session_id_hex();
        string peer_addr();
        /// 当前纪元（§10 轮换后的活值，非握手快照）。
        u64 epoch();
        /// 启动媒体接收与输入通道（重复 start = InvalidArgument）；
        /// audio = 是否启动音频线程（等价 twin audio_on，可热切）。
        [Throws=HermitixFfiError]
        void start_media(MediaSink sink, boolean audio);
        /// 音频热开关（Runtime::set_audio_enabled 语义，runtime.rs:83-85）。
        [Throws=HermitixFfiError]
        void set_audio_enabled(boolean on);
        /// 停止媒体（幂等）：停分发/音频/keepalive 线程并 join。
        [Throws=HermitixFfiError]
        void stop_media();
        /// 发送输入事件，返回线 seq（Nack 关联用）；Keepalive 由核心层自动发送。
        [Throws=HermitixFfiError]
        u64 send_input(InputDto event);
    };

    enum InputKind { mouse_move, mouse_button, scroll, key, chord, touch };
    enum InputPhaseDto { down, up, tap };
    /// move_finger 规避 Rust 关键字 move；线语义 = TouchPhase::Move（model.rs:131）。
    enum InputTouchPhaseDto { down, move_finger, up };

    /// 输入事件 DTO（平铺 + kind 判别；字段语义 = InputEvent 对应字段，model.rs:139-181）。
    dictionary InputDto {
        InputKind kind;
        float nx;                      // mouse_move/touch 归一化坐标 0.0-1.0
        float ny;
        u8 button;                     // mouse_button：0=左 1=右 2=中
        boolean down;                  // mouse_button/key
        i32 dx;                        // scroll 格数
        i32 dy;
        string? key;                   // key/chord 键名；chord null=裸修饰
        u8 mods;                       // chord 修饰位掩码（model.rs:53-56）
        InputPhaseDto? phase;          // key/chord
        u32 touch_id;
        InputTouchPhaseDto? touch_phase;
        float pressure;                // touch 0.0-1.0
    };
};
```
Rust 侧约定：UniFFI 0.29 为 callback interface 生成 Rust trait（名 MediaSink），hermitix-client 持有其 Arc；Session 实现放 hermitix-bindings（薄壳），管线逻辑在 hermitix-client。**epoch() 修正**：现返握手快照恒 1（hermitix-bindings/src/lib.rs:276-279），媒体启动后须读接收器活纪元（client_frames.rs:287）。

### 2.3 生命周期与错误映射
connect（现有握手）→ start_media（spawn 分发/音频/keepalive 三线程）→ 运行中（MediaSink 回调）→ stop_media（幂等 join）或 on_session_lost（终态）。错误映射复用 HermitixFfiError（hermitix.udl:35-63；lib.rs:136-199）：start_media 失败 → Network/InvalidArgument；解码失败 → on_video_error（Decode 域 0x4xxx，非致命）；send_input → Input/InvalidArgument/Protocol（v2 门）；socket IO → Network；停滞/撤销 → on_session_lost（Network/TrustRevoked 码）。**不新增变体**（UDL [Error] 变更 = 破坏性）。

### 2.4 鸿蒙 NAPI 兼容
鸿蒙不走 UniFFI 生成器（platforms/harmony/napi/hermitix_napi.cpp 直调 C ABI，scripts/gen-bindings.sh:13-14）；新增面必须可经 C ABI 调用，P3 同步手写符号清单 + threadsafe 回调包装（细节见附录 D.3）。

## 3. 平台无关抽取方案

- **落点**：新 crate `crates/hermitix-client`（workspace 第 15 成员）。依赖仅 hermitix-core/crypto/session/transport/media/audio；**无** egui/gdk/i18n/async-channel/WASAPI。模块：lib.rs（MediaSession 门面）/ dispatch.rs（收包-分流-解密-解码，改自 client_frames.rs:128-601）/ audio.rs（10ms 节拍，改自 io.rs:752-797，AudioPlayer→sink）/ input.rs（sender 管理 + InputDto→InputEvent 映射）/ sink.rs（事件汇 trait + 统计）。落点论证见附录 E。
- **平台无关红线**：核心路径不得出现 cfg(windows) 代码；MF 解码器留 hermitix-media（lib.rs:20-21）；非 Windows 自动落 JPEG 软解/UnsupportedDecoder（decoder.rs:90-128）——绑定层无感知，满足四 target 交叉检查。
- **不抽取（留 twin）**：UiMessage/tr!/Config/RevocationWatch/UI 诊断（client_frames.rs:193-200、209-212 等）；主机侧全管线——FFI 仅 Client（hermitix-bindings/src/lib.rs:10 约束）。
- **twin 存续**：第一期 twin 零改动（bindings 直接依赖 hermitix-client）→ 已发布管线不动、回归风险零。代价：dispatch 双份共存（R7），缓解 = 镜像测试（runtime/tests_b.rs、tests_multi_client_e2e.rs）+ API 最小化；twin 委派重构 = 后续任务（验收：twin 全测试 + 人工 e2e）。
- **迁移步骤**：① 建 crate + workspace 成员 → ② dispatch.rs + 回环测试（参照 crates/hermitix-integration/examples/e2e_closed_loop.rs:196 tag_payload 合成帧模式）→ ③ UDL 扩展 + bindings 实现 → ④ gen-bindings.sh 再生 + diff 评审 → ⑤ 四 target 交叉检查。

## 4. 分期实施计划（每期独立可验证）

通用验收门（每期必过）：`cargo test -p hermitix-client -p hermitix-bindings` 全绿；`cargo check --target` 四 target（x86_64-unknown-linux-gnu / aarch64-linux-android / aarch64-apple-darwin / x86_64-pc-windows-msvc）全绿；`bash scripts/gen-bindings.sh` 再生后 bindings/ diff 人工评审。

| 期 | 内容 | 专属验收 |
|---|---|---|
| P1 视频+输入 | hermitix-client 骨架（dispatch/input/lib）+ §2.2 UDL 视频/输入面 + bindings 实现 | 回环测试：合成 Host（HandshakeResponder + SecureFrameSender）发 JPEG 帧 → sink 收到 (w,h,BGRA) 且尺寸与源帧一致；send_input 往返：假 Host 端 SecureInputReceiver 收到并反序列化为 MouseMove/Chord |
| P2 音频+回执+终态 | audio.rs 节拍 + on_audio_frame + on_input_nack + on_session_lost（看门狗/主机断开）+ set_audio_enabled | 回环音频：合成 Host SecureAudioSender 发 1920B 帧 ×N → sink 收 seq 连续 i16（含空洞补静音断言，jitter.rs:268-279 语义）；Nack 回环；主机关闭 socket → ≤12s 内 on_session_lost |
| P3 鸿蒙胶水+文档 | hermitix_ffi.h/Index.d.ts 新符号同步 + NAPI threadsafe 回调包装 + 壳接入文档 | NAPI 模块以 OHOS NDK 编译通过（本机无 NDK 则至少 C 头语法检查 + 符号清单核对）；HARM-01 冒烟脚本（发现+连接+收帧）；三语言 bindings 产物再生无漂移 |
| 后续（不在此验收） | twin 委派重构；平台解码器（VideoToolbox/MediaCodec）；共享内存帧优化；内建自动重连 | 另立项验收 |

## 5. 风险与开放问题

- R1 FFI 帧带宽：1080p BGRA8 ≈ 250MB/s 拷贝，移动端压力大。缓解：主机 stream_width/height 降档已有（stream.rs:70-71）；共享内存环列后续；Android 先实测。
- R2 回调线程契约：回调在 Rust 线程触发，壳阻塞拖停分发线程（client_frames.rs:188）。缓解：契约入 UDL 注释 + 12s 看门狗兜底（stream.rs:24）。
- R3 非 Windows 解码缺口：H264/HEVC 仅 MF（decoder.rs:90-128）；macOS/Android 壳首轮 JPEG 软解（decoder.rs:17-35）或显式报错；VideoToolbox/MediaCodec 为独立后续任务。
- R4 epoch 可见性：bindings Session.epoch() 现返握手快照恒 1（lib.rs:276-279），§10 轮换后活纪元漂移（client_frames.rs:287-308）——P1 必须接接收器活值。
- R5 错误面稳定：HermitixFfiError 新增变体 = UDL [Error] 破坏性变更——本设计零新增；需新域另立项。
- R6 NAPI ABI 漂移：hermitix_ffi.h 手写（文件头自注需逐一核对符号，hermitix_ffi.h:8），callback interface 新增符号族；P3 同步 + 后续加「生成 .h vs 手写 .h」diff 脚本。
- R7 双管线分叉：twin 委派前 dispatch 逻辑双份共存。缓解：镜像测试 + API 最小化；委派重构列后续必做。
- R8 v1 不监视撤销：twin 有 RevocationWatch（client_frames.rs:193-200），hermitix-client v1 不含——主机撤销后停发 → 客户端看门狗拆会话 → on_session_lost，延迟最长 12s，可接受。

开放问题（前 3 位）：
- O1 macOS 首个壳的编解码策略：VideoToolbox H.264 解码（独立任务）vs 先 JPEG-only 跑通？影响 R3 与 P1 验收口径。
- O2 重连归属：v1 壳驱动（on_session_lost → 壳重连，推荐）vs 核心层内建自动重连（twin 语义，client_start.rs:492-509）？壳驱动则需明确「start_media 中重连」语义（stop → connect → start）。
- O3 多显示/HDR 面：FrameMeta.display_slot（model.rs:536-537）与 HDR 链（HEVC Main10）v1 不上 FFI 面——移动壳是否需多屏选择？HDR 依赖 HEVC 解码（R3）。