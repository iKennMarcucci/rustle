param([string]$Lines, [string]$Probe, [string]$Out)
$root = Join-Path $env:RUNNER_TEMP 'cmd-probe'
$tools = Join-Path $root 'tools'
New-Item -ItemType Directory -Force $tools | Out-Null
foreach ($name in 'foo', 'bar', 'baz', 'qux', 'bad', 'git', 'npm', 'my tool', 'foo-bar', 'foo_bar', 'foo.bar', 'findstr', 'where', 'i') {
    Copy-Item $Probe (Join-Path $tools "$name.exe")
}
$newline = [string][char]0x2424
$tab = [string][char]0x2409
$log = Join-Path $root 'log.txt'
$result = foreach ($line in [IO.File]::ReadAllLines($Lines)) {
    if (-not $line.StartsWith('T ')) { continue }
    $text = $line.Substring(2).Replace($newline, "`r`n").Replace($tab, "`t")
    $work = Join-Path $root 'work'
    Set-Location $root
    if (Test-Path $work) { Remove-Item $work -Recurse -Force }
    New-Item -ItemType Directory -Force (Join-Path $work 'my dir'), (Join-Path $work 'sub') | Out-Null
    [IO.File]::WriteAllText((Join-Path $work 'a.txt'), "one two`r`n")
    Copy-Item $Probe (Join-Path $work 'sub\bar.exe')
    Copy-Item $Probe (Join-Path $work 'foo.exe')
    if (Test-Path $log) { Remove-Item $log }
    $start = [Diagnostics.ProcessStartInfo]::new("$env:SystemRoot\System32\cmd.exe", '/d')
    $start.WorkingDirectory = $work
    $start.UseShellExecute = $false
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $start.StandardInputEncoding = [Text.UTF8Encoding]::new($false)
    $start.Environment['PATH'] = $tools
    $start.Environment['PROMPT'] = '#$G'
    $start.Environment['X'] = 'val'
    $start.Environment['CMDVAR'] = 'foo'
    $start.Environment['AMP'] = 'a & bar'
    $start.Environment['DIRVAR'] = $tools
    $start.Environment['PROBE_LOG'] = $log
    $process = [Diagnostics.Process]::Start($start)
    $output = $process.StandardOutput.ReadToEndAsync()
    $problems = $process.StandardError.ReadToEndAsync()
    $process.StandardInput.Write("$text`r`n")
    $process.StandardInput.Close()
    if (-not $process.WaitForExit(8000)) { $process.Kill($true); 'TIMEOUT' }
    $line
    'O ' + $output.Result.Replace("`r`n", $newline).Replace("`n", $newline)
    'E ' + $problems.Result.Replace("`r`n", $newline).Replace("`n", $newline)
    $ran = if (Test-Path $log) { [IO.File]::ReadAllLines($log).Replace([string][char]0x1f, ' | ') } else { @() }
    'R ' + ($ran -join ' ~ ')
}
Set-Location $root
[IO.File]::WriteAllLines($Out, [string[]]$result)
