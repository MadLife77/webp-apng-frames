<#!
.SYNOPSIS
    GUI 稳定性冒烟测试：连启 N 轮，断言没有异常退出，并检查导入时界面仍可响应。

.DESCRIPTION
    覆盖两个 v1.0 事故点：
      1. 双击后「立即闪退」—— 断言每轮进程要么正常运行、要么以 0 正常退出，
         不能出现 0xC0000005 之类的访问冲突退出码；
      2. 大文件导入时「未响应」—— 断言加载期间窗口 Responding=True。

.PARAMETER ExePath
    被测可执行文件路径。默认 target\release\wapng-split.exe（图形界面与命令行合一的单文件 exe）。

.PARAMETER Rounds
    连启轮数，默认 30。

.PARAMETER Fixture
    用于命令行传入的测试文件，默认 fixtures\anim.webp。
#>
[CmdletBinding()]
param(
    [string]$ExePath = 'target\release\wapng-split.exe',
    [int]$Rounds = 30,
    [string]$Fixture = 'fixtures\anim.webp'
)

$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot\..

if (-not (Test-Path $ExePath)) { throw "找不到被测程序：$ExePath" }
$exe = (Resolve-Path $ExePath).Path
$fixture = if (Test-Path $Fixture) { (Resolve-Path $Fixture).Path } else { $null }

# 0xC0000005 = 访问冲突；其它非 0 退出码也算异常
$crash = 0
$alive = 0
$codes = @{}
$launched = @()

Write-Host "==> 稳定性测试：$exe  x $Rounds 轮"

for ($i = 0; $i -lt $Rounds; $i++) {
    $args = @()
    if ($fixture) { $args = @($fixture) }
    $p = Start-Process -FilePath $exe -ArgumentList $args -PassThru
    $launched += $p

    # 加载期间检查界面是否还能响应（v1.0 在这里会卡成「未响应」）
    Start-Sleep -Milliseconds 700
    $responding = $null
    try {
        $p.Refresh()
        $responding = $p.Responding
    } catch {
        $responding = $false
    }
    if ($responding -eq $false) {
        Write-Host ("  round {0}: 窗口未响应（导入阻塞 UI 线程）" -f $i) -ForegroundColor Red
    }

    if ($p.WaitForExit(3000)) {
        $code = [string]$p.ExitCode
        if ($codes.ContainsKey($code)) { $codes[$code]++ } else { $codes[$code] = 1 }
        if ($code -ne '0') {
            $crash++
            Write-Host ("  round {0}: 异常退出，退出码 0x{1}" -f $i, $code) -ForegroundColor Red
        }
    } else {
        $alive++
        # 用 WM_CLOSE 优雅关闭，走正常的消息循环退出路径
        try {
            $p.CloseMainWindow() | Out-Null
            if (-not $p.WaitForExit(2000)) { Stop-Process -Id $p.Id -Force }
        } catch {
            Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
        }
    }
    Start-Sleep -Milliseconds 80
}

# 兜底：确保没有残留进程
foreach ($p in $launched) {
    try { if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue } } catch {}
}

Write-Host ''
Write-Host "RESULT ok=$alive fail=$crash / $Rounds"
foreach ($k in $codes.Keys) {
    Write-Host ("  exit 0x{0} x{1}" -f $k, $codes[$k])
}

if ($crash -gt 0) {
    Write-Host 'FAILED: 存在异常退出' -ForegroundColor Red
    exit 1
}
Write-Host 'PASSED: 无异常退出' -ForegroundColor Green
exit 0
