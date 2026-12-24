if ($env:RUSTLE_NONCE) {
  $Global:__Rustle = @{
    Nonce   = $env:RUSTLE_NONCE
    RunFile = $env:RUSTLE_RUN
    Aliases = $env:RUSTLE_ALIASES
    Written = [DateTime]::FromFileTimeUtc(0)
    Out     = [Console]::OpenStandardOutput()
    Clear   = '{0}[H{0}[J{0}[3J' -f [char]27
    Reset   = '{0}[?1049l{0}[?9l{0}[?1000l{0}[?1002l{0}[?1003l{0}[?1005l{0}[?1006l{0}[?1l{0}[?66l{0}[?25h{0}[m{0}[r' -f [char]27
    Prompts = [System.Collections.ArrayList]::new()
    Read    = $null
    Cls     = ${function:Clear-Host}
    Text    = $null
    Line    = $null
    Broken  = $false
    Failure = $null
    Code    = $null
    Last    = $null
    Running = $false
    Ready   = $false
    Busy    = $false
    Names   = $null
    History = $null
    Submit  = {
      $state = $Global:__Rustle
      if ([IO.File]::Exists($state.RunFile)) {
        $state.Text = [IO.File]::ReadAllText($state.RunFile)
        [IO.File]::Delete($state.RunFile)
        [Microsoft.PowerShell.PSConsoleReadLine]::RevertLine()
        [Microsoft.PowerShell.PSConsoleReadLine]::AcceptLine()
      }
    }
  }
  $env:RUSTLE_NONCE = $null
  $env:RUSTLE_RUN = $null
  $env:RUSTLE_ALIASES = $null

  function Global:__Rustle-Mark([string]$Kind, [string]$Payload) {
    $hex = [BitConverter]::ToString([Text.Encoding]::UTF8.GetBytes($Payload)).Replace('-', '')
    '{0}]7777;{1};{2};{3}{4}' -f [char]27, $Global:__Rustle.Nonce, $Kind, $hex, [char]7
  }

  function Global:__Rustle-Send([string]$Text) {
    $bytes = [Text.Encoding]::ASCII.GetBytes($Text)
    $Global:__Rustle.Out.Write($bytes, 0, $bytes.Length)
    $Global:__Rustle.Out.Flush()
  }

  function Global:__Rustle-Parse {
    $tokens = $null
    $errors = $null
    $tree = [System.Management.Automation.Language.Parser]::ParseInput($Global:__Rustle.Line, [ref]$tokens, [ref]$errors)
    @{ Empty = -not $errors -and -not $tree.EndBlock.Statements.Count; Problem = $errors | Select-Object -First 1 }
  }

  function Global:__Rustle-Aliases {
    $state = $Global:__Rustle
    if (-not $state.Aliases) { return }
    $written = [IO.File]::GetLastWriteTimeUtc($state.Aliases)
    if ($written -eq $state.Written) { return }
    $errors = $Error.Count
    try {
      . ([scriptblock]::Create([IO.File]::ReadAllText($state.Aliases)))
      $state.Written = $written
    } catch {
      $Error.RemoveRange(0, $Error.Count - $errors)
    }
  }

  function Global:__Rustle-Status([bool]$Ok, $Code) {
    $state = $Global:__Rustle
    if ($state.Broken) { return '1' }
    if ($Ok -and $Global:__RustleFailed) { $Ok = -not (__Rustle-AliasFailed $state.Line) }
    if ($Ok -or (__Rustle-Parse).Empty) { return '0' }
    $last = Get-History -Count 1
    if ($last.Id -ne $state.Last -and $last.ExecutionStatus -eq 'Stopped') { return '-1073741510' }
    $native = $false
    foreach ($entry in $Error) {
      if ([object]::ReferenceEquals($entry, $state.Failure)) { break }
      if ($entry.FullyQualifiedErrorId -notmatch '^(NativeCommand|ProgramExitedWithNonZeroCode)') { return '1' }
      $native = $true
    }
    $ran = -not [object]::ReferenceEquals($Code, $state.Code)
    if ($ran -and ($Code -or $native)) { "$Code" } else { '1' }
  }

  function Global:__Rustle-End([string]$Status) {
    $state = $Global:__Rustle
    $state.Running = $false
    __Rustle-Send ((__Rustle-Mark 'D' $Status) + $state.Reset + $state.Clear)
  }

  function Global:__Rustle-Place {
    $place = if ($PWD.Provider.Name -eq 'FileSystem') { $PWD.ProviderPath } else { $PWD.Path }
    __Rustle-Send (__Rustle-Mark 'P' $place)
  }

  function Global:__Rustle-Typed($Key) {
    $held = [int]$Key.Modifiers
    $move = @{
      UpArrow = '1;{0}A'; DownArrow = '1;{0}B'; RightArrow = '1;{0}C'; LeftArrow = '1;{0}D'
      Home = '1;{0}H'; End = '1;{0}F'; Delete = '3;{0}~'
    }["$($Key.Key)"]
    if ($move) {
      $number = 1 + ($held -band 4) + 2 * ($held -band 1) + [int](($held -band 2) -ne 0)
      return [char]27 + '[' + ($move -f $number)
    }
    if ($Key.Key -eq 'Backspace') { return [char]$(if ($held -band 5) { 23 } else { 127 }) }
    $alt = ($held -band 5) -eq 1
    if ($alt -and $Key.Key -eq 'Enter') { return [char]27 + "`r" }
    if ([int]$Key.KeyChar -and -not $alt) { return $Key.KeyChar }
  }

  function Global:__Rustle-Unread {
    __Rustle-Send (__Rustle-Mark 'U' '')
    $end = [ConsoleKeyInfo]::new([char]0, 'F11', $true, $true, $true)
    $text = ''
    $asked = [System.Diagnostics.Stopwatch]::StartNew()
    while ($true) {
      if ([Console]::KeyAvailable) {
        $key = [Console]::ReadKey($true)
        if ($key.Equals($end)) { return $text }
        $text += __Rustle-Typed $key
        $asked.Restart()
      } elseif ($asked.ElapsedMilliseconds -gt 1000) {
        return $text
      } else {
        [System.Threading.Thread]::Sleep(0)
      }
    }
  }

  function Global:__Rustle-Ready {
    $state = $Global:__Rustle
    $unread = if ($state.Ready) { '' } else { __Rustle-Unread }
    $state.Ready = $true
    __Rustle-Send ((__Rustle-Mark 'B' $unread) + $state.Clear)
  }

  function Global:__Rustle-Names {
    $state = $Global:__Rustle
    $us = [string][char]31
    $rs = [string][char]30
    if ($null -eq $state.History) {
      $saved = (Get-Module PSReadLine) -and (Get-PSReadLineOption).HistorySaveStyle -ne 'SaveNothing'
      $state.History = if ($saved) { (Get-PSReadLineOption).HistorySavePath } else { '' }
    }
    $names = [System.Text.StringBuilder]::new()
    $drives = $ExecutionContext.InvokeProvider.ChildItem
    $ours = @($Global:__RustleAliases.Keys)
    foreach ($alias in $drives.Get('alias:', $false)) {
      if ($ours -notcontains $alias.Name) {
        [void]$names.Append('a').Append($us).Append($alias.Name).Append($us).Append($alias.Definition).Append($rs)
      }
    }
    foreach ($function in $drives.Get('function:', $false)) {
      if (-not $function.Name.StartsWith('__Rustle-')) {
        [void]$names.Append('f').Append($us).Append($function.Name).Append($rs)
      }
    }
    [void]$names.Append('p').Append($us).Append($env:Path).Append($rs)
    [void]$names.Append('x').Append($us).Append($env:PATHEXT).Append($rs)
    [void]$names.Append('v').Append($us).Append($PSVersionTable.PSVersion).Append($rs)
    [void]$names.Append('h').Append($us).Append($state.History).Append($rs)
    $text = $names.ToString()
    if ($text -cne $state.Names) {
      $state.Names = $text
      __Rustle-Send (__Rustle-Mark 'M' $text)
    }
  }

  function Global:__Rustle-WrapPrompt {
    $state = $Global:__Rustle
    if ("$function:prompt" -notmatch '^__Rustle-Prompt \$\? \d+$') {
      $level = $state.Prompts.Add($function:prompt)
      $function:global:prompt = [scriptblock]::Create("__Rustle-Prompt `$? $level")
    }
  }

  function Global:__Rustle-WrapRead {
    if ("$function:PSConsoleHostReadLine" -ne '__Rustle-Read') {
      $Global:__Rustle.Read = $function:PSConsoleHostReadLine
      $function:global:PSConsoleHostReadLine = [scriptblock]::Create('__Rustle-Read')
    }
  }

  function Global:__Rustle-Prompt([bool]$Ok, [int]$Level) {
    Set-StrictMode -Off
    $state = $Global:__Rustle
    $original = $state.Prompts[$Level]
    if ($state.Busy) { return & $original }
    $code = $Global:LASTEXITCODE
    $state.Busy = $true
    try {
      $fresh = $state.Running -or $null -eq $state.Names
      if ($state.Running) {
        $ours = "$function:prompt" -match '^__Rustle-Prompt '
        __Rustle-End $(if ($ours) { __Rustle-Status $Ok $code })
      }
      __Rustle-Place
      __Rustle-WrapRead
      if (-not $Ok) { Write-Error 'x' -ErrorAction Ignore }
      $null = & $original 6>$null
      if ($fresh) { __Rustle-Send $state.Clear }
      __Rustle-Ready
      __Rustle-Aliases
      __Rustle-Names
    } finally {
      $state.Busy = $false
      $Global:LASTEXITCODE = $code
    }
    "`r"
  }

  function Global:__Rustle-Bind {
    if (Get-Module PSReadLine) {
      $key = @{ Chord = 'Ctrl+Alt+Shift+F12'; ScriptBlock = $Global:__Rustle.Submit }
      if ((Get-PSReadLineOption).EditMode -eq 'Vi') {
        Set-PSReadLineKeyHandler @key -ViMode Insert
        Set-PSReadLineKeyHandler @key -ViMode Command
      } else {
        Set-PSReadLineKeyHandler @key
      }
    }
  }

  function Global:__Rustle-Wait {
    $state = $Global:__Rustle
    while ($true) {
      $key = [Console]::ReadKey($true)
      if ($key.Key -eq 'Enter') { return }
      if ($key.Key -eq 'F12' -and [int]$key.Modifiers -eq 7 -and [IO.File]::Exists($state.RunFile)) {
        $state.Text = [IO.File]::ReadAllText($state.RunFile)
        [IO.File]::Delete($state.RunFile)
        return
      }
    }
  }

  function Global:__Rustle-Unfinished {
    $Global:__Rustle.Broken = $true
    __Rustle-Send $Global:__Rustle.Clear
    $problem = (__Rustle-Parse).Problem
    if ($problem) { $Host.UI.WriteErrorLine($problem.Message) }
  }

  function Global:__Rustle-Read {
    Set-StrictMode -Off
    $state = $Global:__Rustle
    if ($Host.IsRunspacePushed) {
      if ($state.Read) { return & $state.Read }
      return $Host.UI.ReadLine()
    }
    $ours = "$function:prompt" -match '^__Rustle-Prompt '
    if ($state.Running -and $ours) {
      __Rustle-Unfinished
      return $null
    }
    __Rustle-WrapPrompt
    if (-not $state.Ready) {
      if ($state.Running) { __Rustle-End '' }
      __Rustle-Place
      __Rustle-Ready
    }
    __Rustle-Bind
    $state.Text = $null
    $line = if ($state.Read) { & $state.Read } else { __Rustle-Wait }
    if ($null -ne $state.Text) {
      $line = $state.Text
      if ($state.Read) { [Microsoft.PowerShell.PSConsoleReadLine]::AddToHistory($line) }
    }
    $state.Ready = $false
    __Rustle-Aliases
    if ("$line".Trim()) {
      $state.Running = $true
      $state.Broken = $false
      $Global:__RustleFailed = $false
      $state.Line = $line
      $state.Failure = $Error[0]
      $state.Code = $Global:LASTEXITCODE
      $state.Last = (Get-History -Count 1).Id
      __Rustle-Send ((__Rustle-Mark 'C' $line) + $state.Clear)
      if ($Global:__RustleAliases.Count) { $line = __Rustle-Checked $line }
    }
    $line
  }

  function Global:Clear-Host {
    __Rustle-Send ((__Rustle-Mark 'L' '') + $Global:__Rustle.Clear)
    & $Global:__Rustle.Cls
  }

  if ([Environment]::CurrentDirectory -match '[\[\]`]' -and $PWD.ProviderPath -eq $PSHOME) {
    Set-Location -LiteralPath ([Environment]::CurrentDirectory) -ErrorAction Ignore
  }
  __Rustle-WrapPrompt
  __Rustle-WrapRead
  __Rustle-Send ((__Rustle-Mark 'R' "powershell $($PSVersionTable.PSVersion)") + $Global:__Rustle.Clear)
}
