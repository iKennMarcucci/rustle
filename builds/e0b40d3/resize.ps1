& {
  $end = (Get-Date).AddSeconds(285)
  $ErrorActionPreference = 'Stop'
  $ProgressPreference = 'SilentlyContinue'
  $folder = 'C:\rustle-pruebas\e0b40d3-resize'
  New-Item -ItemType Directory -Force "$folder\tmp" | Out-Null
  curl.exe -sSfL --max-time 60 -o "$folder\check.zip" 'https://raw.githubusercontent.com/iKennMarcucci/rustle/9da241e99614ad83e405870ba943686a27af1c58/builds/e0b40d3/rustle-check-e0b40d3.zip'
  if ($LASTEXITCODE) { throw 'the download failed' }
  if ((Get-FileHash "$folder\check.zip" -Algorithm SHA256).Hash -ne '1ec76d7c4e53d1ef4ae527b6f8e3d3ab9b845d2a3a91aa52f52bd5aed0d3abe1') { throw 'wrong hash, stop here' }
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
