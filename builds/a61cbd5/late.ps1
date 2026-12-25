& {
  $end = (Get-Date).AddSeconds(560)
  $ErrorActionPreference = 'Stop'
  $ProgressPreference = 'SilentlyContinue'
  $folder = 'C:\rustle-pruebas\a61cbd5-late'
  New-Item -ItemType Directory -Force "$folder\tmp" | Out-Null
  curl.exe -sSfL --retry 3 --retry-max-time 40 --max-time 60 -o "$folder\check.zip" 'https://raw.githubusercontent.com/iKennMarcucci/rustle/3366a224c277ce8d3213a050439f637b117fbc8b/builds/a61cbd5/rustle-check-a61cbd5.zip'
  if ($LASTEXITCODE) { throw 'the download failed' }
  if ((Get-FileHash "$folder\check.zip" -Algorithm SHA256).Hash -ne '9d9e9a822f68f5e3646a19152952cd8d8f2714450a98455063f4025502cd542e') { throw 'wrong hash, stop here' }
  Expand-Archive -Force "$folder\check.zip" $folder
  "Git Bash runtime $(& 'C:\Program Files\Git\usr\bin\uname.exe' -r), $env:NUMBER_OF_PROCESSORS processors"
  $bash = 'resize --shell bash --count 9999 --layer'
  $quick = 'resize --shell bash --count 9999 --looks 1 --patience 3 --layer'
  $after = '--near 1..30 --steps 1 --after prompt'
  $around = '--near -10..30 --steps 1 --after prompt'
  $growing = '--after program --steps 15 --pause 120 --delay 0 --load 8'
  $checks = @(
    "$quick reads $after --repair input --seconds 35"
    "$quick selects $after --repair input --seconds 45"
    "$quick blocks $around --repair no --seconds 40"
    "$quick blocks $around --repair input --seconds 45"
    "$bash blocks $around --repair both --seconds 105"
    "$quick blocks --late --repair input --seconds 40"
    "$bash blocks --late --repair both --seconds 60"
    "$quick plain $after --repair no --seconds 20"
    "$quick plain $after --repair input --seconds 25"
    "$bash plain $after --repair both --seconds 40"
    "$bash blocks $around --subshell --repair both --seconds 20"
    "$bash blocks $growing --repair both --seconds 40"
  )
  $below = {
    param($process)
    $all = Get-CimInstance Win32_Process | Where-Object CreationDate -ge $process.StartTime
    $ids = @($process.Id)
    do {
      $count = $ids.Count
      $ids += @($all | Where-Object { $ids -contains $_.ParentProcessId -and $ids -notcontains $_.ProcessId } | ForEach-Object ProcessId)
    } while ($ids.Count -gt $count)
    Get-Process -Id $ids -ErrorAction SilentlyContinue
  }
  $table = @()
  $number = 0
  foreach ($check in $checks) {
    $number++
    $left = [int]($end - (Get-Date)).TotalMilliseconds
    if ($left -lt 15000) { $table += "$number. not run, the ten minutes are over: $check"; continue }
    $start = New-Object Diagnostics.ProcessStartInfo "$folder\rustle-check.exe", $check
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardOutput = $true
    $start.StandardOutputEncoding = [Text.Encoding]::UTF8
    $start.WorkingDirectory = $folder
    foreach ($name in @($start.EnvironmentVariables.Keys)) {
      if ($name -like '*claude*' -or $name -eq 'NoDefaultCurrentDirectoryInExePath') { $start.EnvironmentVariables.Remove($name) }
    }
    foreach ($name in 'TEMP', 'TMP', 'HOME') { $start.EnvironmentVariables[$name] = "$folder\tmp" }
    $process = [Diagnostics.Process]::Start($start)
    $output = $process.StandardOutput.ReadToEndAsync()
    $cut = -not $process.WaitForExit($left)
    if ($cut) {
      $tree = @(& $below $process)
      $process.Kill()
      foreach ($one in $tree) { if (-not $one.WaitForExit(2000)) { Stop-Process -InputObject $one -Force -ErrorAction SilentlyContinue } }
    }
    [IO.File]::WriteAllText("$folder\check-$number.txt", $output.Result)
    $lines = $output.Result -split "`r?`n"
    "== $number. $check"
    $lines | Select-String -CaseSensitive ' times: |from the input: [1-9]|the line ran|with nothing sent|that worked|a line after|size waited' | Select-Object -Last 20
    $result = "$($lines | Select-String -CaseSensitive 'rounds failed')" -replace '^.*resize: ', ''
    if (-not $result) { $result = "no result, $(if ($cut) { 'stopped because the ten minutes are over' } else { "ended by itself with code $($process.ExitCode)" }), failed until then: $(@($lines | Select-String -CaseSensitive 'round \d+ failed').Count)" }
    $kinds = @($lines -cmatch '\d+ times: ') -replace '^.*?(\d+ times: )', '$1' -join '; '
    $table += "$number. $result | $($check -replace '^.*--layer ', '')$(if ($kinds) { " | $kinds" })"
  }
  ''
  $table
}
