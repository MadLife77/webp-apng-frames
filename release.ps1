<#!
.SYNOPSIS
    从**同一次**构建产出发行包：dist\wapng-split-vX.Y.Z\ 与 dist\wapng-split-vX.Y.Z.zip。

.DESCRIPTION
    这个脚本存在的唯一理由：v1.0 的事故是「dist 里的 exe 与源码不同步」——
    打包时用的是旧构建（12-03 05:44），而源码在 07:04 / 07:49 已经修过两轮。

    现在脚本强制：
      1. 先跑 cargo build --release --offline；
      2. 校验产物比所有 src/ 文件都新（新鲜度闸门）；
      3. 只把这一次构建出来的 exe 复制进 dist；
      4. dist\ 与 dist\*.zip 来自**同一批文件**；
      5. 打印每个文件的 SHA256，供 RELEASE_NOTES 引用。

    用法：
      pwsh -File release.ps1            # 构建 + 打包
      pwsh -File release.ps1 -SkipBuild # 只重新打包（不重新构建）
#>
[CmdletBinding()]
param(
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

function Get-CrateVersion {
    $line = Select-String -Path 'Cargo.toml' -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1
    if (-not $line) { throw 'Cargo.toml 里找不到 version' }
    return $line.Matches[0].Groups[1].Value
}

$version = Get-CrateVersion
$tag = "v$version"
$stageName = "wapng-split-$tag"

# ---- 1. 构建 ----
if (-not $SkipBuild) {
    Write-Host '==> cargo build --release --offline' -ForegroundColor Cyan
    cargo build --release --offline
    if ($LASTEXITCODE -ne 0) { throw "构建失败（exit=$LASTEXITCODE）" }
}

# ---- 2. 新鲜度闸门：产物必须比所有源码新 ----
$gui = 'target\release\wapng-gui.exe'
$cli = 'target\release\wapng-split.exe'
foreach ($exe in @($gui, $cli)) {
    if (-not (Test-Path $exe)) { throw "缺少产物：$exe" }
}
$exeTime = (Get-Item $gui).LastWriteTime
$newestSrc = Get-ChildItem 'src' -Recurse -File | Sort-Object LastWriteTime -Descending | Select-Object -First 1
if ($newestSrc -and $exeTime -lt $newestSrc.LastWriteTime) {
    throw ("产物比源码旧：{0} ({1}) < {2} ({3})。请先重新构建。" -f `
        $gui, $exeTime, $newestSrc.Name, $newestSrc.LastWriteTime)
}
Write-Host ("==> 新鲜度检查通过（产物 {0} >= 最新源码 {1} {2}）" -f $exeTime, $newestSrc.Name, $newestSrc.LastWriteTime) -ForegroundColor Green

# ---- 3. 打包：dist 目录与 zip 用同一批文件 ----
$stage = Join-Path 'dist' $stageName
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory -Path $stage -Force | Out-Null

Copy-Item $gui (Join-Path $stage 'wapng-gui.exe')
Copy-Item $cli (Join-Path $stage 'wapng-split.exe')
Copy-Item 'LICENSE' $stage
Copy-Item 'README.md' $stage

$zip = Join-Path 'dist' "$stageName.zip"
if (Test-Path $zip) { Remove-Item $zip -Force }
Compress-Archive -Path $stage -DestinationPath $zip -Force

# ---- 4. 输出 SHA256（供 RELEASE_NOTES 引用）----
Write-Host ''
Write-Host "==> 发行包：$stage" -ForegroundColor Cyan
Write-Host "==> 发行包：$zip" -ForegroundColor Cyan
Write-Host ''
Write-Host '==> SHA256：' -ForegroundColor Cyan
$hashes = [ordered]@{}
foreach ($f in @(
    (Join-Path $stage 'wapng-gui.exe'),
    (Join-Path $stage 'wapng-split.exe'),
    $zip
)) {
    $h = (Get-FileHash $f -Algorithm SHA256).Hash.ToLower()
    $hashes[$f] = $h
    $len = (Get-Item $f).Length
    Write-Host ("  {0}  {1}  ({2} bytes)" -f $h, $f, $len)
}

# 顺带写出机器可读的清单，便于 CI 校验
$manifest = [ordered]@{
    version   = $version
    tag       = $tag
    builtAt   = (Get-Date).ToString('yyyy-MM-ddTHH:mm:sszzz')
    stage     = $stage
    zip       = $zip
    files     = @(
        [ordered]@{ path = (Join-Path $stage 'wapng-gui.exe');   sha256 = $hashes[(Join-Path $stage 'wapng-gui.exe')] }
        [ordered]@{ path = (Join-Path $stage 'wapng-split.exe'); sha256 = $hashes[(Join-Path $stage 'wapng-split.exe')] }
        [ordered]@{ path = $zip;                                sha256 = $hashes[$zip] }
    )
}
$manifestPath = Join-Path 'dist' "$stageName.manifest.json"
$manifest | ConvertTo-Json -Depth 5 | Set-Content -Path $manifestPath -Encoding UTF8
Write-Host "`n==> 清单：$manifestPath" -ForegroundColor Cyan
