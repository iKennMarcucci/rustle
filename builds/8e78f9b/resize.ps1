& {
  $end = (Get-Date).AddSeconds(285)
  $ErrorActionPreference = 'Stop'
  $ProgressPreference = 'SilentlyContinue'
  $folder = 'C:\rustle-pruebas\8e78f9b-resize'
  New-Item -ItemType Directory -Force "$folder\tmp" | Out-Null
  curl.exe -sSfL --max-time 60 -o "$folder\check.zip" 'https://raw.githubusercontent.com/iKennMarcucci/rustle/49b2365be93bb8faa9f4dca886fce7bf7a755aba/builds/8e78f9b/rustle-check-8e78f9b.zip'
  if ($LASTEXITCODE) { throw 'the download failed' }
  if ((Get-FileHash "$folder\check.zip" -Algorithm SHA256).Hash -ne '1e22bf99471c6aece77acc9d5f9146f0abd307c016db0502c269afd5eb401aa9') { throw 'wrong hash, stop here' }
  Expand-Archive -Force "$folder\check.zip" $folder
  "Git Bash runtime $(& 'C:\Program Files\Git\usr\bin\uname.exe' -r), $env:NUMBER_OF_PROCESSORS processors"
  $bash = 'resize --shell bash --count 9999 --layer'
  $growing = '--after program --steps 15 --pause 120 --delay 0 --load 8'
  $checks = @(
    "$bash plain --after prompt --delay 0 --repair no --seconds 25"
    "$bash plain --after prompt --delay 0 --seconds 30"
    "$bash blocks --late --repair no --seconds 25"
    "$bash blocks --late --seconds 25"
    'resize --shell powershell --layer blocks --count 9999 --seconds 10'
    'resize --shell cmd --layer blocks --count 9999 --seconds 10'
    "$bash blocks $growing --repair no --seconds 55"
    "$bash blocks $growing --seconds 40"
  )
  $number = 0
  foreach ($check in $checks) {
    $number++
    "== $number. $check"
    $left = [int]($end - (Get-Date)).TotalMilliseconds
    if ($left -lt 15000) { 'not run, the five minutes are over'; continue }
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
    if (-not $process.WaitForExit($left)) { $process.Kill(); 'stopped, the five minutes are over' }
    [IO.File]::WriteAllText("$folder\check-$number.txt", $output.Result)
    $output.Result -split "`r?`n" | Select-String 'rounds failed|round \d+ failed|waiting (in|before|at)|with nothing sent|events until|the line ran|times: |that worked|not installed' | Select-Object -First 30
  }
}
