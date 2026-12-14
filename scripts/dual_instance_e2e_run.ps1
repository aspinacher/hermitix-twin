# 同机双实例「远程玩游戏」全链路自动化（Host 开共享 → Client 回环连接）
# v0.16.27 新增。替代早期骨架 dual_instance_e2e.ps1（那份 PowerShell 解析报
# 语法错、阶段 3 是 TODO 未落地）。同一套开关契约：HT_ALLOW_MULTI /
# HERMITIX_DATA_DIR / HT_SHOW_LOOPBACK，另用 HT_DUMP_PIN 让 host 把配对码
# 写 <dataDir>/pin.txt。
#
# **必须用 debug 二进制**：HT_SHOW_LOOPBACK 与 HT_DUMP_PIN 仅
# cfg(debug_assertions) 下编译（正式构建整体剔除，配对码绝不落盘）。
#
# 判成败一律看客观副作用：开共享成没成看 pin.txt 有没有出现；连接成没成看
# 客户端日志的连接成功关键字。不靠「我以为点到了」。
#
# UI 自动化部分（点开关/输码）尚未真机验证（本机当时锁屏，前台被 LockApp 占）。
# 已验证：脚本可解析、可起双实例、host 会写 pin.txt、probe/selftest 两侧驱动链路。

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
public static class DW {
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int x, int y, uint d, int e);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
}
'@
Add-Type -TypeDefinition $src | Out-Null
Add-Type -AssemblyName System.Windows.Forms | Out-Null
Add-Type -AssemblyName System.Drawing | Out-Null

function Start-Role([string]$role, [string]$dataDir) {
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $Exe
    $psi.WorkingDirectory = $WorkDir
    $psi.UseShellExecute = $false
    $psi.EnvironmentVariables["HERMITIX_DATA_DIR"] = $dataDir
    $psi.EnvironmentVariables["HT_ALLOW_MULTI"] = "1"
    $psi.EnvironmentVariables["HT_SHOW_LOOPBACK"] = "1"
    if ($role -eq "host") { $psi.EnvironmentVariables["HT_DUMP_PIN"] = "1" }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $proc = [System.Diagnostics.Process]::Start($psi)
    return $proc
}

function Click-At([int]$x, [int]$y, [string]$label) {
    [System.Windows.Forms.Cursor]::Position = New-Object System.Drawing.Point($x, $y)
    Start-Sleep -Milliseconds 80
    [DW]::mouse_event(0x0002, $x, $y, 0, 0)
    [DW]::mouse_event(0x0004, $x, $y, 0, 0)
    Log "$label : clicked ($x,$y)" "INFO"
}

function Click-Rel([IntPtr]$h, [int]$dx, [int]$dy, [string]$label) {
    $r = New-Object DW+RECT
    [void][DW]::GetWindowRect($h, [ref]$r)
    $x = $r.L + $dx
    $y = $r.T + $dy
    Click-At $x $y $label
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
Start-Sleep -Milliseconds 500
$alive = Get-Process hermitix-twin -ErrorAction SilentlyContinue
Check "进程环境干净" ($alive -eq $null) ""
# **先删旧 pin.txt**（必须在起实例**之前** ✓）：app 自 v0.5.0 起启动即自动开共享，
# 启动后 1~2 秒就把配对码写进 pin.txt —— 起完再删就等于把到手的码扔掉 ✗
# （v0.16.27 烟测三次 FAIL 的真凶就是这个顺序 ✗）。
$pinFile = Join-Path $hostData "pin.txt"
Remove-Item $pinFile -ErrorAction SilentlyContinue

Log "=== 阶段 1 双实例启动 ===" "INFO"
$hostProc = Start-Role "host" $hostData
Start-Sleep -Seconds 3
$clientProc = Start-Role "client" $clientData
Start-Sleep -Seconds ($BootWaitSec - 3)
$hostAlive = $hostProc -ne $null -and -not $hostProc.HasExited
$clientAlive = $clientProc -ne $null -and -not $clientProc.HasExited
Check "主机实例存活" $hostAlive ""
Check "客户端实例存活" $clientAlive ""
$procs = Get-Process hermitix-twin -ErrorAction SilentlyContinue
$cnt = 0
if ($procs) { $cnt = $procs.Count }
Check "双实例并存" ($cnt -eq 2) "进程数=$cnt"
$hostWin = $hostProc.MainWindowHandle
$clientWin = $clientProc.MainWindowHandle
Check "双主窗口句柄就绪" ([IntPtr]::Zero -ne $hostWin -and [IntPtr]::Zero -ne $clientWin) "host=$hostWin client=$clientWin"

Log "=== 阶段 2 Host 开共享（依 pin.txt 判成败）===" "INFO"
# app 自 v0.5.0 起「远程协助本机默认打开」——**启动即自动开共享**（见
# ui/app_build.rs 末尾的 idle_add_local → ra_host_switch.set_active(true) ✓），
# 1~2 秒内配对码即落盘 ✓ 故**不需要点任何控件** ✓（点开关反而可能把它关掉 ✗）。
# 这里只等客观副作用：pin.txt 出现。
$sharedOn = $false
for ($i = 0; $i -lt 30; $i++) {
    Start-Sleep -Milliseconds 500
    if (Test-Path $pinFile) { $sharedOn = $true; break }
}
if (-not $sharedOn) {
    Log "15 秒内未见 pin.txt——兜底点一次共享开关（应对将来默认行为变化）" "WARN"
    [void][DW]::SetForegroundWindow($hostWin)
    Start-Sleep -Milliseconds 500
    $swX = @(1082, 1040, 1124)
    $swY = @(596, 560, 640)
    foreach ($sx in $swX) {
        if ($sharedOn) { break }
        foreach ($sy in $swY) {
            if ($sharedOn) { break }
            Click-Rel $hostWin $sx $sy "共享开关兜底($sx,$sy)"
            for ($i = 0; $i -lt 6; $i++) {
                Start-Sleep -Milliseconds 500
                if (Test-Path $pinFile) { $sharedOn = $true; break }
            }
        }
    }
}
Log "=== 阶段 2b 读取配对码 ===" "INFO"
$pin = ""
if ($sharedOn) {
    $pin = [System.IO.File]::ReadAllText($pinFile).Trim()
    Check "Host 共享已开启（配对码已落盘）" $true "pin=$pin"
} else {
    Check "Host 共享已开启（配对码已落盘）" $false "pin.txt 40 秒内未出现"
}

Log "=== 阶段 3 Client 经本机回环连接 ===" "INFO"
$connected = $false
if ($sharedOn) {
    [void][DW]::SetForegroundWindow($clientWin)
    Start-Sleep -Milliseconds 600
    # 同样走坐标搜索 + 日志关键字判成败 ✓（点错位置时连接关键字不会出现 ✓
    #   会继续试下一个候选 ✓ 不假成功 ✓）。
    $lpX = @(300, 360, 240)
    $lpY = @(470, 430, 510)
    $clientLog = Join-Path $clientData "client.out.log"
    foreach ($lx in $lpX) {
        if ($connected) { break }
        foreach ($ly in $lpY) {
            if ($connected) { break }
            Click-Rel $clientWin $lx $ly "回环条目($lx,$ly)"
            Start-Sleep -Milliseconds 700
            [System.Windows.Forms.SendKeys]::SendWait($pin)
            Start-Sleep -Milliseconds 250
            [System.Windows.Forms.SendKeys]::SendWait("{ENTER}")
            for ($i = 0; $i -lt 10; $i++) {
                Start-Sleep -Milliseconds 500
                $c = Get-Content $clientLog -Raw -ErrorAction SilentlyContinue
                if ($c -match "连接成功|握手成功|会话已建立|connected|Client connected") { $connected = $true; break }
            }
        }
    }
}
$connDetail = "未观测到连接成功关键字"
if ($connected) { $connDetail = "配对码 $pin 已接入" }
Check "Client 经本机回环连接成功" $connected $connDetail

Log "=== 阶段 4 驱动链路状态 ===" "INFO"
$vdd = & $Exe vdd list 2>&1 | Out-String
$zakoOk = $vdd -match "生效: zako"
Check "显示器后端生效(zako)" $zakoOk ""
$vp = & $Exe vmouse probe 2>&1 | Out-String
$mouseOk = $vp -match "虚拟鼠标设备在线"
Check "虚拟鼠标在线" $mouseOk ""
$vs = & $Exe vmouse selftest --buttons 2>&1 | Out-String
$stOk = $vs -match "selftest OK"
Check "键鼠回传自检通过" $stOk ""

Log "=== 阶段 5 收尾 ===" "INFO"
if (-not $KeepRunning) {
    Get-Process hermitix-twin -ErrorAction SilentlyContinue | Stop-Process -Force
    Start-Sleep -Milliseconds 400
    $left = Get-Process hermitix-twin -ErrorAction SilentlyContinue
    Check "进程已清理" ($left -eq $null) ""
} else {
    Log "KeepRunning：现场已保留" "WARN"
}

Log "=== 汇报 ===" "INFO"
Log "PASS=$($script:pass) FAIL=$($script:fail)" "INFO"
foreach ($r in $script:report) { Log "  $($r.Result) $($r.Name) $($r.Detail)" "INFO" }
if ($script:fail -gt 0) { exit 1 }
