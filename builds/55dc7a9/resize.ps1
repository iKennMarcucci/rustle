& {
  $ErrorActionPreference = 'Stop'
  $ProgressPreference = 'SilentlyContinue'
  $folder = 'C:\rustle-pruebas\55dc7a9-resize'
  New-Item -ItemType Directory -Force "$folder\tmp" | Out-Null
  curl.exe -sSfL -o "$folder\check.zip" 'https://raw.githubusercontent.com/iKennMarcucci/rustle/d4450a2d0e244d2b78bf2f74b3f17dedc2138cb3/builds/55dc7a9/rustle-check-55dc7a9.zip'
  if ($LASTEXITCODE) { throw 'the download failed' }
  if ((Get-FileHash "$folder\check.zip" -Algorithm SHA256).Hash -ne 'f4917ab93b0f85ea6ad47c9ce8a168aaf986bb23cebb1e3074838fb9987be4f7') { throw 'wrong hash, stop here' }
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
  $end = (Get-Date).AddSeconds(290)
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
    $output.Result -split "`r?`n" | Select-String 'rounds failed|round \d+ failed|waiting (in|after|at)|one more|ten seconds|processor time|times: |that worked|not installed' | Select-Object -First 30
  }
}
