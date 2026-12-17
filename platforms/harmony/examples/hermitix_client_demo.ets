/**
 * Hermitix Twin — ArkTS 使用示例（M3-T01）。
 *
 * 演示最小可玩闭环的原生调用面：版本自检 → 发现主机 → 连接 → 显示会话信息。
 * 媒体/输入通道属后续里程碑（M3-T05），本示例止于会话建立。
 *
 * 接线方式：
 *   1. 按 platforms/harmony/napi/CMakeLists.txt 头注释把 cpp/ 与静态库入工程；
 *   2. 把本文件逻辑挂到 Index.ets 的 aboutToAppear / 按钮回调。
 */
import hermitix, { DeviceEntry, Session, HermitixError } from 'libhermitix_napi.so';
import { promptAction } from '@kit.ArkUI';
import { common } from '@kit.AbilityKit';

@Entry
@Component
struct HermitixClientDemo {
  @State version: string = '…';
  @State devices: DeviceEntry[] = [];
  @State sessionInfo: string = '';
  @State connecting: boolean = false;
  private pin: string = ''; // 由用户在 TextInput 输入主机展示的 6 位配对码

  aboutToAppear(): void {
    // 版本自检：库加载失败/合同版本不匹配会在此暴露。
    this.version = hermitix.coreVersion();
  }

  /**
   * connect 的 identity_dir（b1 契约）：应用沙箱 files 目录（common.Context.filesDir），
   * 持久设备身份存放于此；上下文不可用时回落空串 = Rust 侧使用默认身份目录。
   */
  private sandboxFilesDir(): string {
    try {
      const ctx = getContext(this) as common.Context;
      return ctx && ctx.filesDir ? ctx.filesDir : '';
    } catch (e) {
      return '';
    }
  }

  /** 刷新设备列表（绑定「刷新」按钮；建议每 3 秒定时调用）。 */
  refreshDevices(): void {
    try {
      this.devices = hermitix.listHosts(1500);
      if (this.devices.length === 0) {
        promptAction.showToast({ message: '未发现主机：确认对方已选择「我要投屏」' });
      }
    } catch (e) {
      const err = e as HermitixError;
      promptAction.showToast({ message: `发现失败：${err.variant ?? ''} ${err.message}` });
    }
  }

  /** 连接选中主机。 */
  connectTo(addr: string): void {
    if (this.connecting) {
      return;
    }
    if (!/^\d{6}$/.test(this.pin)) {
      promptAction.showToast({ message: '请输入主机界面展示的 6 位配对码' });
      return;
    }
    this.connecting = true;
    try {
      const session: Session = hermitix.connect(addr, this.pin, this.sandboxFilesDir());
      // 走到这里 = 配对校验往返已通过（PIN 错误会直接抛 Error.code 0x1003）。
      this.sessionInfo =
        `已连接 ${session.peerAddr()} · 会话 ${session.sessionIdHex()} · epoch ${session.epoch()}`;
      // TODO(M3-T05)：在此接入媒体/输入通道（解码渲染 + 键鼠回传）。
    } catch (e) {
      const err = e as HermitixError;
      if (err.code === 0x1003) {
        promptAction.showToast({ message: '配对码不一致：请核对主机大字展示的 6 位码' });
      } else if (err.variant === 'Network') {
        promptAction.showToast({ message: '连接超时：检查主机共享是否开启、防火墙是否放行' });
      } else {
        promptAction.showToast({ message: `连接失败：${err.message}` });
      }
    } finally {
      this.connecting = false;
    }
  }

  build() {
    Column({ space: 12 }) {
      Text(`Hermitix Twin · core ${this.version}`)
        .fontSize(16).fontWeight(FontWeight.Bold)

      Button('刷新设备').onClick(() => this.refreshDevices())
      List({ space: 8 }) {
        ForEach(this.devices, (d: DeviceEntry) => {
          ListItem() {
            Column({ space: 4 }) {
              Text(`🖥 ${d.name}`).fontSize(15)
              Text(`${d.addr}`).fontSize(12).opacity(0.6)
              Button('连接').onClick(() => this.connectTo(d.addr))
            }.alignItems(HorizontalAlign.Start)
          }
        }, (d: DeviceEntry) => d.id)
      }.layoutWeight(1)

      TextInput({ placeholder: '6 位配对码' })
        .type(InputType.Number).maxLength(6)
        .onChange((v: string) => { this.pin = v; })

      Text(this.sessionInfo).fontSize(13).opacity(0.8)
    }
    .padding(16)
    .width('100%')
    .height('100%')
  }
}
