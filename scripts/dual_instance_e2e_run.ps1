# 同机双实例「远程玩游戏」全链路自动化（Host 开共享 → Client 回环连接）。
# v0.16.27 新增；R203 功能点测试（2026-12-16）重写阶段 3 并新增阶段 3b：
# 手势坐标全部经像素取证实证（见 docs/交付成果/功能点测试报告-R203-2026-12-16.md）。
#
# 开关契约：HT_ALLOW_MULTI / HERMITIX_DATA_DIR / HT_SHOW_LOOPBACK / HT_DUMP_PIN
# （后两者仅 cfg(debug_assertions) 编译，正式构建整体剔除，配对码绝不落盘）。
#
# 判成败一律看客观副作用：开共享看 pin.txt；连接看客户端 trust.json 落盘
# （配对成功 mark_mutual 原子写）；切页/chip 看像素差。不靠「我以为点到了」。
#
# R203 实证教训（改本脚本前必读）：
# 1. 环境变量用会话继承（Start-Process），不用 ProcessStartInfo.EnvironmentVariables
#    （后者实测有变量送达不到的先例）；起实例后 stdout/stderr 重定向到文件备查。
# 2. 配对码 60s 自动轮换、pin.txt 只在 start_host 时写一次——手势必须在取码后
#    60s 内完成（本脚本正常流程取码到手势 ~10s，安全）。
# 3. 文本输入用剪贴板粘贴（Set-Clipboard + Ctrl+V）：本机会话中文 IME 会吞
#    SendKeys 的字符键（导航键不受影响）——实证于 R203 测试。
# 4. PIN 输入框/连接按钮在「未选中主机」前是禁用的（设计如此）——手势顺序
#    必须是：点 combo → 点首个候选 → 点输入框 → 粘贴 → 回车。
# 5. GTK popup 是独立表面，PrintWindow 截不到——别拿窗口截图判 popup 状态。
# 6. 窗口默认焦点不在输入框；选中设备后焦点竞态也可能回 combo——点一下输入框
#    （坐标已实证）最稳。
# 7. .ps1 里的中文字符串偶发触发解析错（工具链代码页问题）——改动后先跑
#    [System.Management.Automation.Language.Parser]::ParseFile 验证再执行。

param(
    [string]$Exe = "D:\WorkSpace\hermitix-twin\target\debug\hermitix-twin.exe",
    [string]$WorkDir = (Join-Path $PSScriptRoot '..\.localdata\ht_dual_test'),
    [int]$BootWaitSec = 12,
    [switch]$KeepRunning
)
$ErrorActionPreference = "Stop"
$script:pass = 0
$script:fail = 0
$script:report = New-Object System.Collections.ArrayList

function Log([string]$msg, [string]$level) {
    $ts = Get-Date -Format "HH:mm:ss"
    $color = "Gray"
    if ($level -eq "PASS") { $color = "Green" }
    if ($level -eq "FAIL") { $color = "Red" }
    if ($level -eq "WARN") { $color = "Yellow" }
    Write-Host "[$ts][$level] $msg" -ForegroundColor $color
}

function Check([string]$name, [bool]$ok, [string]$detail) {
    if ($ok) { $script:pass = $script:pass + 1; Log ("$name : OK $detail") "PASS" }
    else { $script:fail = $script:fail + 1; Log ("$name : FAIL $detail") "FAIL" }
    [void]$script:report.Add(@{ Name = $name; Result = $ok; Detail = $detail })
}

$src = @'
using System;
using System.Runtime.InteropServices;
using System.Drawing;
using System.Drawing.Imaging;
public static class DW {
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int x, int y, uint d, int e);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  public static int lastCount;
  public static void Diff(string pa, string pb) {
    using (var ba = new Bitmap(pa)) using (var bb = new Bitmap(pb)) {
      int w = Math.Min(ba.Width, bb.Width); int h = Math.Min(ba.Height, bb.Height);
      var ra = new Rectangle(0, 0, w, h);
      BitmapData da = ba.LockBits(ra, ImageLockMode.ReadOnly, PixelFormat.Format32bppArgb);
      BitmapData db = bb.LockBits(ra, ImageLockMode.ReadOnly, PixelFormat.Format32bppArgb);
      int bytes = w * h * 4; byte[] va = new byte[bytes]; byte[] vb = new byte[bytes];
      Marshal.Copy(da.Scan0, va, 0, bytes); Marshal.Copy(db.Scan0, vb, 0, bytes);
      ba.UnlockBits(da); bb.UnlockBits(db);
      int count = 0;
      for (int y = 0; y < h; y += 3) { int rowOff = y * w * 4;
        for (int x = 0; x < w; x += 3) { int i = rowOff + x * 4;
          int d = Math.Abs(va[i]-vb[i]) + Math.Abs(va[i+1]-vb[i+1]) + Math.Abs(va[i+2]-vb[i+2]);
          if (d > 24) count++; } }
      lastCount = count;
    } }
  public static void Shot(IntPtr h, string path) {
    RECT r; GetWindowRect(h, out r); int w = r.R - r.L, hh = r.B - r.T;
    if (w <= 0 || hh <= 0) return;
    using (var bmp = new Bitmap(w, hh)) { using (var g = Graphics.FromImage(bmp)) {
      IntPtr hc = g.GetHdc(); PrintWindow(h, hc, 2); g.ReleaseHdc(hc); }
      bmp.Save(path, ImageFormat.Png); } }
}
'@
Add-Type -AssemblyName System.Drawing | Out-Null
Add-Type -TypeDefinition $src -ReferencedAssemblies ([System.Drawing.Bitmap].Assembly).Location | Out-Null
Add-Type -AssemblyName System.Windows.Forms | Out-Null

# 会话环境继承 + Start-Process（教训 #1：不用 ProcessStartInfo 的环境变量集合）。
function Start-Role([string]$dataDir, [bool]$isHost, [string]$outLog, [string]$errLog) {
    $env:HT_ALLOW_MULTI = "1"
    $env:HT_SHOW_LOOPBACK = "1"
    $env:HERMITIX_DATA_DIR = $dataDir
    if ($isHost) { $env:HT_DUMP_PIN = "1" } else { Remove-Item Env:HT_DUMP_PIN -ErrorAction SilentlyContinue }
    # 注意：Start-Process 调用必须单行——`-PassThru` 后换行会终结语句，
    # 后续 -RedirectStandardOutput 行变死代码（return 之后）或独立报错，
    # 重定向静默失效（2026-12-16 缺陷轮实证：out.log 永不生成）。
    $p = Start-Process -FilePath $Exe -WorkingDirectory $WorkDir -PassThru -RedirectStandardOutput $outLog -RedirectStandardError $errLog
    return $p
}

function Click-At([int]$x, [int]$y, [string]$label) {
    [System.Windows.Forms.Cursor]::Position = New-Object System.Drawing.Point($x, $y)
    Start-Sleep -Milliseconds 100
    [DW]::mouse_event(0x0002, $x, $y, 0, 0)
    [DW]::mouse_event(0x0004, $x, $y, 0, 0)
    Log "$label : clicked ($x,$y)" "INFO"
}

function Click-Rel([IntPtr]$h, [int]$dx, [int]$dy, [string]$label) {
    $r = New-Object DW+RECT
    [void][DW]::GetWindowRect($h, [ref]$r)
    Click-At ($r.L + $dx) ($r.T + $dy) $label
}

function Wait-Hwnd([System.Diagnostics.Process]$p) {
    for ($i = 0; $i -lt 30; $i++) {
        $q = Get-Process -Id $p.Id -ErrorAction SilentlyContinue
        if ($q -and $q.MainWindowHandle -ne [IntPtr]::Zero) { return $q.MainWindowHandle }
        Start-Sleep -Milliseconds 500
    }
    return [IntPtr]::Zero
}

Log "=== 阶段 0 环境准备 ===" "INFO"
if (-not (Test-Path $Exe)) {
    Log "调试版二进制不存在：$Exe" "FAIL"
    exit 1
}
$null = New-Item -ItemType Directory -Force -Path $WorkDir
$hostData = Join-Path $WorkDir "host"
$clientData = Join-Path $WorkDir "client"
foreach ($d in @($hostData, $clientData)) {
    if (Test-Path $d) { Remove-Item $d -Recurse -Force }
    $null = New-Item -ItemType Directory -Force -Path $d
}
Get-Process hermitix-twin -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 600
# 数组安全：($x -eq $null) 对数组实参返回空数组，Check 的 bool 参数会转换崩溃（缺陷轮实证）。
$alive = @(Get-Process hermitix-twin -ErrorAction SilentlyContinue)
Check "进程环境干净" ($alive.Count -eq 0) ""
# 先删旧 pin.txt（必须在起实例之前）：app 启动即自动开共享 1~2 秒落盘配对码。
$pinFile = Join-Path $hostData "pin.txt"
Remove-Item $pinFile -ErrorAction SilentlyContinue

Log "=== 阶段 1 双实例启动 ===" "INFO"
$hostProc = Start-Role $hostData $true (Join-Path $WorkDir "host.out.log") (Join-Path $WorkDir "host.err.log")
Start-Sleep -Seconds 4
$clientProc = Start-Role $clientData $false (Join-Path $WorkDir "client.out.log") (Join-Path $WorkDir "client.err.log")
$hostWin = Wait-Hwnd $hostProc
$clientWin = Wait-Hwnd $clientProc
Check "主机实例存活" (-not $hostProc.HasExited) ""
Check "客户端实例存活" (-not $clientProc.HasExited) ""
$procs = Get-Process hermitix-twin -ErrorAction SilentlyContinue
$cnt = 0
if ($procs) { $cnt = $procs.Count }
Check "双实例并存" ($cnt -eq 2) "进程数=$cnt"
Check "双主窗口句柄就绪" ([IntPtr]::Zero -ne $hostWin -and [IntPtr]::Zero -ne $clientWin) "host=$hostWin client=$clientWin"

Log "=== 阶段 2 Host 开共享（依 pin.txt 判成败）===" "INFO"
# app 启动即自动开共享（idle → ra_host_switch.set_active(true)），1~5 秒配对码落盘。
$sharedOn = $false
for ($i = 0; $i -lt 60; $i++) {
    Start-Sleep -Milliseconds 500
    if (Test-Path $pinFile) { $sharedOn = $true; break }
}
if (-not $sharedOn) {
    # 兜底（应对将来默认行为变化）：先切到分享本机页（nav 第 2 行，R203 实证 y≈160），
    # 再点共享开关（host 卡片头行右侧，估位）。兜底属尽力而为，主路径是自动开共享。
    Log "30 秒内未见 pin.txt——兜底：切分享本机页并点共享开关" "WARN"
    [void][DW]::SetForegroundWindow($hostWin)
    Start-Sleep -Milliseconds 600
    Click-Rel $hostWin 104 160 "nav_分享本机"
    Start-Sleep -Milliseconds 800
    Click-Rel $hostWin 1120 168 "共享开关兜底"
    for ($i = 0; $i -lt 20; $i++) {
        Start-Sleep -Milliseconds 500
        if (Test-Path $pinFile) { $sharedOn = $true; break }
    }
}
Log "=== 阶段 2b 读取配对码 ===" "INFO"
$pin = ""
if ($sharedOn) {
    $pin = [System.IO.File]::ReadAllText($pinFile).Trim()
    Check "Host 共享已开启（配对码已落盘）" $true "pin=$pin"
} else {
    Check "Host 共享已开启（配对码已落盘）" $false "pin.txt 30 秒内未出现"
}

Log "=== 阶段 3 Client 经本机回环连接（R203 实证手势）===" "INFO"
# 手势序列（坐标全部像素取证实证）：
#   点 combo(725,180) → popup 开 → 点首个候选(500,232)=本机回环（恒插首行）→ 选中
#   → 点 PIN 输入框(340,265)（未选中前禁用；选中后此处有焦点环，实证 bbox 302,254..508,294）
#   → 剪贴板粘贴 PIN（IME 会吞 SendKeys 字符键，粘贴绕开）→ 回车 → start_client。
# 判据：客户端 trust.json 落盘（配对成功 mark_mutual 原子写；隔离数据目录初始必空）。
$connected = $false
$clientTrust = Join-Path $clientData "trust.json"
if ($sharedOn -and [IntPtr]::Zero -ne $clientWin) {
    [void][DW]::SetForegroundWindow($clientWin)
    Start-Sleep -Milliseconds 900
    Click-Rel $clientWin 725 180 "设备下拉 combo"
    Start-Sleep -Milliseconds 1300
    Click-Rel $clientWin 500 232 "首个候选（本机回环）"
    Start-Sleep -Milliseconds 1000
    Click-Rel $clientWin 340 265 "PIN 输入框"
    Start-Sleep -Milliseconds 500
    Set-Clipboard -Value $pin
    [System.Windows.Forms.SendKeys]::SendWait("^v")
    Start-Sleep -Milliseconds 700
    [System.Windows.Forms.SendKeys]::SendWait("{ENTER}")
    for ($i = 0; $i -lt 60; $i++) {
        Start-Sleep -Milliseconds 500
        if (Test-Path $clientTrust) { $connected = $true; break }
    }
}
$connDetail = "30 秒内客户端 trust.json 未落盘"
if ($connected) {
    $hostTrust = Join-Path $hostData "trust.json"
    $connDetail = "配对码 $pin 已接入；client trust 落盘，host trust=$(Test-Path $hostTrust)"
}
Check "Client 经本机回环连接成功（trust.json 判据）" $connected $connDetail

Log "=== 阶段 3b 观看中切页 + 回到观看 chip（P1，像素判据）===" "INFO"
# 会话存活时：nav 第 3 行(104,200)=设备页 → 侧栏底部出现「回到观看」chip →
# 点 chip 回观看页（位置见下注）。切页/回观看像素差实证 1.6万~3.5万；设备页自身活动噪音 ~3.5千。
$chipOk = $false
$backOk = $false
if ($connected -and [IntPtr]::Zero -ne $clientWin) {
    $shotDir = Join-Path $WorkDir "shots"
    $null = New-Item -ItemType Directory -Force -Path $shotDir
    [DW]::Shot($clientWin, (Join-Path $shotDir "p0.png"))
    Click-Rel $clientWin 104 200 "nav_设备"
    Start-Sleep -Milliseconds 900
    [DW]::Shot($clientWin, (Join-Path $shotDir "p1.png"))
    [DW]::Diff((Join-Path $shotDir "p0.png"), (Join-Path $shotDir "p1.png"))
    $chipOk = [DW]::lastCount -gt 5000
    Log ("切页像素差=" + [DW]::lastCount) "INFO"
    # chip 位置鲁棒性：侧栏底部（chip 位置）随状态栏日志行数上下漂移（缺陷轮实证：
    # 单点 (104,680) 曾连续两轮未中，像素差 ~3550=设备页自身噪音）。多候选位依次试、
    # 取最大像素差；误点只产生噪音级差，不会误过（阈值 5000）。每候选 1100ms 也覆盖
    # chip 出现的时序竞态。
    $backDiff = 0
    foreach ($cy in @(680, 664, 696, 648)) {
        Click-Rel $clientWin 104 $cy "回到观看 chip($cy)"
        Start-Sleep -Milliseconds 1100
        $p2 = Join-Path $shotDir ("p2_" + $cy + ".png")
        [DW]::Shot($clientWin, $p2)
        [DW]::Diff((Join-Path $shotDir "p1.png"), $p2)
        if ([DW]::lastCount -gt $backDiff) { $backDiff = [DW]::lastCount }
    }
    $backOk = $backDiff -gt 5000
    Log ("回观看像素差(max)=" + $backDiff) "INFO"
}
Check "观看中切页生效（nav 设备页）" $chipOk ""
Check "回到观看 chip 生效" $backOk ""

Log "=== 阶段 4 驱动链路状态 ===" "INFO"
$vdd = & $Exe vdd list 2>&1 | Out-String
$zakoOk = $vdd -match "生效: zako"
Check "显示器后端生效(zako)" $zakoOk ""
$vp = & $Exe vmouse probe 2>&1 | Out-String
$mouseOk = $vp -match "虚拟鼠标设备在线"
Check "虚拟鼠标在线" $mouseOk ""
# selftest 用默认档（移动+滚轮相抵，零副作用）；--buttons 会真实点压五键
# （有桌面副作用），留给真人手测，自动化里不跑。
$vs = & $Exe vmouse selftest 2>&1 | Out-String
$stOk = $vs -match "selftest OK"
Check "键鼠回传自检通过（零副作用档）" $stOk ""

Log "=== 阶段 5 收尾 ===" "INFO"
if (-not $KeepRunning) {
    # 数组安全 + 重试：Stop-Process 异步，400ms 未必够所有线程退出；
    # 原 ($left -eq $null) 对数组实参返回空数组 → Check bool 转换崩溃（缺陷轮实证）。
    $left = @()
    for ($i = 0; $i -lt 15; $i++) {
        Get-Process hermitix-twin -ErrorAction SilentlyContinue | Stop-Process -Force
        Start-Sleep -Milliseconds 300
        $left = @(Get-Process hermitix-twin -ErrorAction SilentlyContinue)
        if ($left.Count -eq 0) { break }
    }
    Check "进程已清理" ($left.Count -eq 0) ""
} else {
    Log "KeepRunning：现场已保留" "WARN"
}

Log "=== 汇报 ===" "INFO"
Log "PASS=$($script:pass) FAIL=$($script:fail)" "INFO"
foreach ($r in $script:report) { Log "  $($r.Result) $($r.Name) $($r.Detail)" "INFO" }
if ($script:fail -gt 0) { exit 1 }