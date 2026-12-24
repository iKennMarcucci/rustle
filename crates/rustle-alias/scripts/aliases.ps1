& {
  param($Aliases)
  Set-StrictMode -Off
  $errors = $Error.Count
  function Global:__Rustle-Original([string]$Name) {
    $old = $Global:__RustleAliases[$Name].Old
    if ($old) { return $old.Definition }
    Get-Command -Name $Name -CommandType Function, Cmdlet, ExternalScript, Application -TotalCount 1
  }
  function Global:__Rustle-AliasFailed([string]$Line) {
    $tree = [System.Management.Automation.Language.Parser]::ParseInput($Line, [ref]$null, [ref]$null)
    $last = @(@($tree.EndBlock.Statements)[-1].PipelineElements)[-1]
    $Global:__RustleFailed -and $Global:__RustleAliases.ContainsKey("$(@($last.CommandElements)[0].Value)")
  }
  foreach ($made in @($Global:__RustleAliases.Values)) {
    if (-not $made) { continue }
    $now = Get-Alias -Name $made.Name -Scope Global -ErrorAction Ignore
    if ($now.Definition -eq $made.Function) {
      if ($made.Old) {
        Set-Alias -Name $made.Name -Value $made.Old.Definition -Description $made.Old.Description -Option $made.Old.Options -Scope Global -Force -ErrorAction Ignore
      } else {
        Remove-Item -LiteralPath "alias:$($made.Name)" -Force -ErrorAction Ignore
      }
    }
    Remove-Item -LiteralPath "function:$($made.Function)" -Force -ErrorAction Ignore
  }
  $Global:__RustleAliases = @{}
  foreach ($alias in $Aliases) {
    $name, $text = $alias
    $old = Get-Alias -Name $name -Scope Global -ErrorAction Ignore
    $made = @{ Name = $name; Text = $text; Function = "__Rustle-Alias-$name"; Old = $old }
    $bodies = @(
      "if (`$MyInvocation.ExpectingInput) { `$input | $text @args`n} else { $text @args`n}"
      $text
      "Invoke-Expression `$Global:__RustleAliases['$name'].Text"
    )
    foreach ($body in $bodies) {
      try {
        Set-Item -LiteralPath "function:global:$($made.Function)" -Value "$body`n`$Global:__RustleFailed = -not `$?" -Force -ErrorAction Stop
        break
      } catch { }
    }
    $option = if ("$($old.Options)" -match 'AllScope') { 'AllScope' } else { 'None' }
    Set-Alias -Name $name -Value $made.Function -Option $option -Scope Global -Force -ErrorAction Ignore
    $Global:__RustleAliases[$name] = $made
  }
  while ($Error.Count -gt $errors) { $Error.RemoveAt(0) }
}
