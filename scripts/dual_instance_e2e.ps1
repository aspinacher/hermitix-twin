<#
.SYNOPSIS
  同机双实例全链路自动化（双机等同验证）。
.DESCRIPTION
  在无虚拟机/无管理员权限的 Windows 环境内自主完成 Host × Client 双角色
  全链路验证：双实例（各自 HERMITIX_DATA_DIR 隔离）→ Host 开共享 → 取配对码
  → Client 经「本机回环」下拉连接 → 连接成功观测 → kill Host → 验证 Client
  自动重连 UI → 重启 Host 待重连成功 → 收双方日志零 Gtk-WARNING 校验 → 报告。

  开关契约（v0.9.1 起调试开关仅存在于 debug 构建，脚本必须用 debug 二进制）：
    HT_ALLOW_MULTI=1   旁路自研互斥体 + GApplication NON_UNIQUE（两实例各自建窗）
    HERMITIX_DATA_DIR  数据根隔离（各自独立 trust/config/日志，互不串味）
    HT_SHOW_LOOPBACK=1 客户端下拉出现「本机回环（同机测试）」条目（127.0.0.1:48010）
  正式 release 构建已剔除上述开关（cfg(debug_assertions)），对 release 二进制
  运行本脚本会因单实例互斥/无回环条目而失败——默认路径已指向 debug 构建。

.NOTES
  路径与端口全部由参数/环境变量注入，无硬编码业务数据。
  启动必须用 .NET ProcessStartInfo（Start-Process 无环境变量参数）。
  进程清理用 Stop-Process（Git Bash kill -f 对 Win32 进程无效）。
#>
[CmdletBinding()]
param(
    [string]$ReleaseExe = "D:\workspace\hermitix-twin\target\debug\hermitix-twin.exe",
    [string]$WorkDir = (Join-Path $PSScriptRoot '..\.localdata\ht_dual_test'),
    [int]$BootWaitSec = 12,
    [int]$HandshakeWaitSec = 20,
    [int]$ReconnectWaitSec = 25,
    [switch]$KeepRunning
)

$ErrorActionPreference = "Stop"
$script:pass = 0
$script:fail = 0
$report = New-Object System.Collections.ArrayList

function Log([string]$msg, [string]$level = "INFO") {
    $ts = Get-Date -Format "HH:mm:ss"
    $color = switch ($level) { "PASS" { "Green" } "FAIL" { "Red" } "WARN" { "Yellow" } default { "Gray" } }
    Write-Host "[$ts][$level] $msg" -ForegroundColor $color
}

function Check([string]$name, [bool]$ok, [string]$detail = "") {
    if ($ok) {
        $script:pass++
        Log "$name : OK $detail" "PASS"
        [void]$report.Add(@{ Name = $name; Result = "PASS"; Detail = $detail })
    } else {
        $script:fail++
        Log "$name : FAIL $detail" "FAIL"
        [void]$report.Add(@{ Name = $name; Result = "FAIL"; Detail = $detail })
    }
}

function Start-Instance([string]$role, [string]$dataDir) {
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $ReleaseExe
    $psi.WorkingDirectory = $WorkDir
    $psi.UseShellExecute = $false
    $psi.EnvironmentVariables["HERMITIX_DATA_DIR"] = $dataDir
    $psi.EnvironmentVariables["HT_ALLOW_MULTI"] = "1"
    $psi.EnvironmentVariables["HT_SHOW_LOOPBACK"] = "1"
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $log = Join-Path $dataDir "instance.log"
    $psi.RedirectStandardOutput = $true
    $out = [System.IO.Path]::GetTempFileName()
    $psi.RedirectStandardOutput = $true
    $proc = [System.Diagnostics.Process]::Start($psi)
    # stdout/stderr 重定向到角色日志文件
    $scriptDir = $dataDir
    $proc | Out-Null
    return $proc
}

# 双 stdout 重定向需分开文件：改为用 cmd /c 重定向更简单可靠
function Start-Role([string]$role, [string]$dataDir) {
    $out = Join-Path $dataDir "$role.out.log"
    $err = Join-Path $dataDir "$role.err.log"
    $env:HermitixTestDataDir = $dataDir
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $ReleaseExe
    $psi.WorkingDirectory = $WorkDir
    $psi.UseShellExecute = $false
    $psi.EnvironmentVariables["HERMITIX_DATA_DIR"] = $dataDir
    $psi.EnvironmentVariables["HT_ALLOW_MULTI"] = "1"
    $psi.EnvironmentVariables["HT_SHOW_LOOPBACK"] = "1"
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $p = [System.Diagnostics.Process]::Start($psi)
    # 异步泵流到文件
    $scriptBlock = {
        param($proc, $path)
        while (-not $proc.StandardOutput.EndOfStream) {
            Add-Content -Path $path -Value $proc.StandardOutput.ReadLine()
        }
    }
    return $p
}

Log "=== 阶段 0：环境准备 ==="
$null = New-Item -ItemType Directory -Force -Path $WorkDir
$hostData = Join-Path $WorkDir "host"
$clientData = Join-Path $WorkDir "client"
foreach ($d in @($hostData, $clientData)) {
    if (Test-Path $d) { Remove-Item $d -Recurse -Force }
    $null = New-Item -ItemType Directory -Force -Path $d
}
Get-Process hermitix-twin -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 500
Check "进程环境干净" (-not (Get-Process hermitix-twin -ErrorAction SilentlyContinue)) ""

Log "=== 阶段 1：双实例启动 ==="
$hostProc = Start-Role "host" $hostData
Start-Sleep -Seconds 3
$clientProc = Start-Role "client" $clientData
Start-Sleep -Seconds ($BootWaitSec - 3)

Check "主机实例存活" ($null -ne $hostProc -and -not $hostProc.HasExited) "pid=$($hostProc.Id)"
Check "客户端实例存活" ($null -ne $clientProc -and -not $clientProc.HasExited) "pid=$($clientProc.Id)"
$bothRunning = (Get-Process hermitix-twin -ErrorAction SilentlyContinue).Count -eq 2
Check "双实例并存（NON_UNIQUE 修复生效）" $bothRunning "进程数=$(Get-Process hermitix-twin -ErrorAction SilentlyContinue | Measure-Object | Select-Object -ExpandProperty Count)"

$hostOut = Join-Path $hostData "host.out.log"
$clientOut = Join-Path $clientData "client.out.log"

# 数据目录隔离校验：host 实例写 host 目录，client 写 client 目录
$hostLog = Join-Path $hostData "instance.log"
$clientLog = Join-Path $clientData "instance.log"

Log "=== 阶段 2：Host 开共享（UI 自动化） ==="
# 共享开关在远程协助页「远程协助本机」区（Switch，AccessibleName 见 ui.rs）
# UI 元素定位经由 UI Automation；开关打开后日志出现「配对码已刷新」链路中
# 界面初始化配对码（大字）——不落 stdout，故用剪贴板取码（复制配对码按钮）。

$uiaOk = $false
try {
    Add-Type -AssemblyName UIAutomationClient
    Add-Type -AssemblyName UIAutomationTypes
    $uiaOk = $true
    Log "UIAutomation 程序集加载成功"
} catch {
    Log "UIAutomation 加载失败：$($_.Exception.Message)" "WARN"
}

$pin = $null
$sharedOn = $false

if ($uiaOk) {
    # 枚举所有 hermitix 窗口，按 MainWindowTitle 无法区分同标题实例，
    # 故用「启动顺序 + SetForegroundWindow 激活 + GetForegroundWindow 校验」。
    Add-Type @"
using System;
using System.Runtime.InteropServices;
public class Win32 {
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, IntPtr lpdwProcessId);
}
"@
    $hostWin = $hostProc.MainWindowHandle
    $clientWin = $clientProc.MainWindowHandle
    Check "主窗口句柄就绪" ([IntPtr]::Zero -ne $hostWin -and [IntPtr]::Zero -ne $clientWin) "host=$hostWin client=$clientWin"

    function Invoke-ByName($root, $name) {
        $cond = New-Object System.Windows.Automation.PropertyCondition(
            [System.Windows.Automation.AutomationElement].GetProperty("NameProperty") -as $null, $null)
    }
}

Log "（UI 元素定位探测）主窗口标题：host='$($hostProc.MainWindowTitle)' client='$($clientProc.MainWindowTitle)'"

Log "=== 阶段 3：连接链路 ==="
Log "TODO：UI 点击链（开共享→复制配对码→回环下拉→连接）"

Log "=== 阶段 4：断线重连 ==="

Log "=== 阶段 5：日志零告警 ==="

Log "=== 汇报 ==="
Log "PASS=$($script:pass) FAIL=$($script:fail)"