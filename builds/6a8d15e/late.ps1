& {
  $end = (Get-Date).AddSeconds(580)
  $ErrorActionPreference = 'Stop'
  $ProgressPreference = 'SilentlyContinue'
  $folder = 'C:\rustle-pruebas\6a8d15e-late'
  New-Item -ItemType Directory -Force "$folder\tmp" | Out-Null
  curl.exe -sSfL --max-time 60 -o "$folder\check.zip" 'https://raw.githubusercontent.com/iKennMarcucci/rustle/c4ef0c2e670fb7436d7d746d63f610cd0d7433bb/builds/6a8d15e/rustle-check-6a8d15e.zip'
  if ($LASTEXITCODE) { throw 'the download failed' }
  if ((Get-FileHash "$folder\check.zip" -Algorithm SHA256).Hash -ne '32c2db716f06a21e0423aa7d824f5de911bfd9992bcb5ef290fcbd4a8c76b28f') { throw 'wrong hash, stop here' }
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
    "$bash blocks $around --repair both --seconds 120"
    "$quick blocks --late --repair input --seconds 40"
    "$bash blocks --late --repair both --seconds 60"
    "$quick plain $after --repair no --seconds 20"
    "$quick plain $after --repair input --seconds 25"
    "$bash plain $after --repair both --seconds 40"
    "$bash blocks $growing --repair both --seconds 45"
  )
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
    if ($cut) { $process.Kill() }
    [IO.File]::WriteAllText("$folder\check-$number.txt", $output.Result)
    $lines = $output.Result -split "`r?`n"
    "== $number. $check"
    $lines | Select-String -CaseSensitive ' times: |from the input: [1-9]|the line ran|with nothing sent|that worked|a line after|size waited' | Select-Object -Last 20
    $result = "$($lines | Select-String -CaseSensitive 'rounds failed')" -replace '^.*resize: ', ''
    if (-not $result) { $result = "no result$(if ($cut) { ', stopped because the ten minutes are over' }), failed until then: $(@($lines | Select-String -CaseSensitive 'round \d+ failed').Count)" }
    $table += "$number. $result | $($check -replace '^.*--layer ', '')"
  }
  ''
  $table
}
