& {
  param($Aliases)
  Set-StrictMode -Off
  $errors = $Error.Count
  $Global:__RustleFailed = $false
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
  function Global:__Rustle-Passed {
    [CmdletBinding()]
    param()
    $failed = $Global:__RustleFailed
    $Global:__RustleFailed = $false
    if ($failed) { $PSCmdlet.WriteError([System.Management.Automation.ErrorRecord]::new([Exception]::new(), 'RustleAlias', 0, $null)) }
  }
  function Global:__Rustle-Checked([string]$Text) {
    $problems = $null
    $tree = [System.Management.Automation.Language.Parser]::ParseInput($Text, [ref]$null, [ref]$problems)
    if ($problems) { return $Text }
    $joins = @{ PipelineChainAst = ' &&' }
    if ($Text.Contains('$?')) { $joins.NamedBlockAst = $joins.StatementBlockAst = ';' }
    $places = @{}
    foreach ($call in $tree.FindAll({ $args[0] -is [System.Management.Automation.Language.CommandAst] }, $true)) {
      $whole = $call.Parent
      if (-not $Global:__RustleAliases.ContainsKey("$($call.GetCommandName())") -or $whole.Background) { continue }
      if ($whole.Parent -is [System.Management.Automation.Language.AssignmentStatementAst]) { $whole = $whole.Parent }
      $join = $joins[$whole.Parent.GetType().Name]
      if ($join) { $places[$whole.Extent.EndOffset] = $join }
    }
    foreach ($place in $places.Keys | Sort-Object -Descending) {
      $Text = $Text.Insert($place, "$($places[$place]) __Rustle-Passed -ErrorAction Ignore")
    }
    $Text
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
    $Global:__RustleAliases[$name] = @{ Name = $name; Text = $text; Function = "__Rustle-Alias-$name"; Old = $old }
  }
  foreach ($made in @($Global:__RustleAliases.Values)) {
    $name, $text = $made.Name, $made.Text
    $body = "Invoke-Expression `$Global:__RustleAliases['$name'].Text"
    try {
      $body = "$([scriptblock]::Create($text))"
      $body = "$([scriptblock]::Create("if (`$MyInvocation.ExpectingInput) { `$input | $text @args`n} else { $text @args`n}"))"
    } catch { }
    $body = __Rustle-Checked "$body`n`$Global:__RustleFailed = -not `$?"
    Set-Item -LiteralPath "function:global:$($made.Function)" -Value $body -Force -ErrorAction Ignore
    $option = if ("$($made.Old.Options)" -match 'AllScope') { 'AllScope' } else { 'None' }
    Set-Alias -Name $name -Value $made.Function -Option $option -Scope Global -Force -ErrorAction Ignore
  }
  while ($Error.Count -gt $errors) { $Error.RemoveAt(0) }
}
