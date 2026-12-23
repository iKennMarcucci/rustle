param([string]$Lines, [string]$Out)
$newline = [string][char]0x2424
$tab = [string][char]0x2409
function Show([string]$text) { $text.Replace("`n", $newline).Replace("`t", $tab) }
function Describe($token) {
    $nested = ''
    if ($token.NestedTokens) { $nested = '<' + (($token.NestedTokens | ForEach-Object { Describe $_ }) -join ' ~ ') + '>' }
    "$($token.Kind)[$($token.TokenFlags)]@$($token.Extent.StartOffset):$(Show $token.Text)$nested"
}
$result = foreach ($line in [IO.File]::ReadAllLines($Lines)) {
    if (-not $line.StartsWith('T ')) { continue }
    $text = $line.Substring(2).Replace($newline, "`n").Replace($tab, "`t")
    $tokens = $null
    $errors = $null
    $ast = [Management.Automation.Language.Parser]::ParseInput($text, [ref]$tokens, [ref]$errors)
    $line
    'K ' + (($tokens | ForEach-Object { Describe $_ }) -join ' ~ ')
    'E ' + (($errors | ForEach-Object { "$($_.ErrorId)@$($_.Extent.StartOffset)=$($_.IncompleteInput)" }) -join ' ')
    $commands = $ast.FindAll({ param($node) $node -is [Management.Automation.Language.CommandAst] }, $true) |
        Sort-Object { $_.Extent.StartOffset }
    'C ' + (($commands | ForEach-Object { "$($_.CommandElements[0].Extent.StartOffset):$(Show $_.CommandElements[0].Extent.Text)=$(Show $_.GetCommandName())" }) -join ' ~ ')
}
[IO.File]::WriteAllLines($Out, [string[]]$result)
