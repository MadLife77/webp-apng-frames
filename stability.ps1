$root = $PSScriptRoot
$exe = Join-Path $root "target\release\wapng-gui.exe"
$arg = Join-Path $root "fixtures\anim.webp"
$n = 30
$ok = 0; $bad = 0; $codes = @{}
for ($i = 0; $i -lt $n; $i++) {
  $p = Start-Process $exe -ArgumentList $arg -PassThru
  Start-Sleep -Milliseconds 1500
  if ($p.HasExited) {
    $bad++
    $c = [string]$p.ExitCode
    if ($codes.ContainsKey($c)) { $codes[$c]++ } else { $codes[$c] = 1 }
    Write-Output ("run$i EXIT $c")
  } else {
    $ok++
    Stop-Process -Id $p.Id -Force
  }
  Start-Sleep -Milliseconds 200
}
Write-Output ("RESULT ok=$ok fail=$bad / $n")
foreach ($k in $codes.Keys) { Write-Output ("  exit $k x$($codes[$k])") }
