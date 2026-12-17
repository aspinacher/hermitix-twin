/**
 * Hermitix Twin — 原生模块 ArkTS 类型声明（M3-T01）。
 *
 * 对应 platforms/harmony/napi/hermitix_napi.cpp 的导出面。
 * 用法：`import hermitix from 'libhermitix_napi.so';`
 *
 * 错误语义（2026-11-28 HXP1 升级）：PIN 不一致在握手期即被拒绝，
 * 抛出的 Error 携带 `code === 0x1003`（PinMismatch，DIS 域），ArkTS 据此分流提示。
 */

/** 发现的 Host 设备（设备列表最小展示面）。 */
export interface DeviceEntry {
  /** 稳定设备 ID（mDNS 实例名）。 */
  id: string;
  /** 展示名称。 */
  name: string;
  /** 连接地址 "ip:port"。 */
  addr: string;
  /** 配对状态（当前恒 false；TrustStore 接线后启用）。 */
  paired: boolean;
}

/** FFI 错误：在原生 Error 上附加 `code`（稳定 u16 码段）与 `variant`（变体名）。 */
export interface HermitixError extends Error {
  /** 稳定错误码：0x1003 = 配对码不一致（握手期拒绝）；0x1004 = 已锁定；0x9002 = 互信已撤销。 */
  code?: number;
  /** 错误变体名：InvalidArgument / Protocol / Network / ... */
  variant?: string;
}

/** 会话句柄：Client 侧握手产物（媒体/输入通道后续里程碑扩展）。 */
export class Session {
  /** 会话 ID（4 字节 hex）。 */
  sessionIdHex(): string;
  /** 对端地址 "ip:port"。 */
  peerAddr(): string;
  /** 协商代次（当前恒 1）。 */
  epoch(): number;
}

/**
 * 轮询局域网 Host：在 `timeoutMs` 毫秒内浏览 mDNS 并汇总应答。
 * 下限 250ms、上限 10000ms（越界自动钳位，与 Rust 侧一致）。
 */
export function listHosts(timeoutMs?: number): DeviceEntry[];

/**
 * 与指定 Host 建立会话（X25519 + PIN 派生 + 校验往返，端口默认 48010）。
 * @param addr        形如 "192.168.1.5:48010"
 * @param pin         主机界面展示的 6 位数字配对码（错误 → Error.code === 0x1003）
 * @param identityDir 可选；持久设备身份目录（b1 契约）：非空 = 从该目录加载/保存
 *                    设备身份；缺省/空串 = Rust 侧回落默认身份目录（应用数据目录）。
 *                    建议传应用沙箱 files 目录（见 demo：getContext(this).filesDir）。
 * @throws HermitixError
 */
export function connect(addr: string, pin: string, identityDir?: string): Session;

/** Rust core 版本（供原生壳展示与排障）。 */
export function coreVersion(): string;
