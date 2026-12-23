param([string]$Out)
$ErrorActionPreference = 'Continue'
Start-Transcript -Path $Out | Out-Null
Import-Module PSReadLine -Force
(Get-Module PSReadLine).Version
$type = [Microsoft.PowerShell.PSConsoleReadLine]
$type.GetMethods('NonPublic,Public,Instance,Static') | Where-Object Name -Match 'History|Initialize' | ForEach-Object { "$_" }
$type.GetFields('NonPublic,Public,Instance,Static') | Where-Object Name -Match 'istory|singleton' | ForEach-Object { "$_" }
$instance = $type.GetField('_singleton', 'NonPublic,Static').GetValue($null)
$file = Join-Path $env:RUNNER_TEMP 'history.txt'
[IO.File]::WriteAllText($file, "one`r`ntwo ```nlines`r`nend`` `r`n``r`nfour```r`nfive`r`nsix```nseven```n```nnine`r`nopen```r`n")
Set-PSReadLineOption -HistorySavePath $file
foreach ($name in 'DelayedOneTimeInitialize', 'ReadHistoryFile') {
    $method = $type.GetMethod($name, [Reflection.BindingFlags]'NonPublic,Instance')
    if ($method) { try { $method.Invoke($instance, @()) ; "$name ok" } catch { "$name failed: $_" } } else { "$name missing" }
}
try { $type::GetHistoryItems() | ForEach-Object { '[' + $_.CommandLine.Replace("`n", '<LF>').Replace("`r", '<CR>') + ']' } } catch { "items failed: $_" }
try {
    $type::AddToHistory("a``nb`nc")
    $type::AddToHistory('single')
    'added'
} catch { "add failed: $_" }
[IO.File]::ReadAllText($file).Replace("`n", '<LF>').Replace("`r", '<CR>')
Stop-Transcript | Out-Null
