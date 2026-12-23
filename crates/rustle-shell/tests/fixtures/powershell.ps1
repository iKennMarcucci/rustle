param([string]$Corpus)
$newline = [string][char]0x2424
$tab = [string][char]0x2409
$language = 'System.Management.Automation.Language'
$parser = "$language.Parser" -as [type]
$commandAst = "$language.CommandAst" -as [type]

function Show([string]$text) { $text.Replace("`r", '').Replace("`n", $newline).Replace("`t", $tab) }

function Kind($token, $previous) {
    $kind = "$($token.Kind)"
    $flags = "$($token.TokenFlags)" -split ', '
    if ($previous -eq 'Verbatim') { return 'A' }
    if ($flags -contains 'CommandName' -and $names.Contains($token.Extent.StartOffset)) { return 'C' }
    if ($kind -eq 'Comment') { return '#' }
    if ($kind -match 'String') { return 'S' }
    if ($kind -match 'Variable$') { return 'E' }
    if ($kind -eq 'Parameter') { return 'O' }
    if ($kind -match '^Redirect') { return 'R' }
    if ($previous -match '^(Function|Filter|Workflow)$') { return 'F' }
    if ($flags -contains 'Keyword') { return 'K' }
    if ($kind -eq 'Generic' -and $token.Text -match '^[-\u2013\u2014\u2015]') { return 'O' }
    if ($kind -match '^(Number|Generic|Identifier|Label)$' -or $token.Text -match '^\w+$') { return 'A' }
    'P'
}

function Piece([int]$at, [string]$tag, [string]$text) {
    [pscustomobject]@{ At = $at; Text = "${tag}:" + (Show $text) }
}

function Pieces($tokens) {
    $previous = ''
    $open = New-Object Collections.Stack
    foreach ($token in $tokens) {
        $kind = "$($token.Kind)"
        if ($kind -match '^(NewLine|LineContinuation|EndOfInput)$') { continue }
        $tag = Kind $token $previous
        $previous = if ($token.Text -eq '--%') { 'Verbatim' } elseif ("$($token.TokenFlags)" -match 'Keyword') { $kind } else { '' }
        if ($kind -match '^(LParen|AtParen|DollarParen)$') { $open.Push($kind) }
        if ($kind -eq 'DollarParen') { $tag = 'E' }
        if ($kind -eq 'RParen' -and $open.Count -and $open.Pop() -eq 'DollarParen') { $tag = 'E' }
        $start = $token.Extent.StartOffset
        $at = $start
        $depth = 0
        foreach ($inner in $token.NestedTokens) {
            if ("$($inner.Kind)" -eq 'EndOfInput') { continue }
            $next = $inner.Extent.StartOffset
            if ($depth -eq 0 -and $next -gt $at) { Piece $at $tag $token.Text.Substring($at - $start, $next - $at) }
            if ("$($inner.Kind)" -match '^(LParen|AtParen|DollarParen)$') { $depth++ }
            if ("$($inner.Kind)" -eq 'RParen') { $depth-- }
            $at = $inner.Extent.EndOffset
        }
        if ($token.NestedTokens) { Pieces $token.NestedTokens }
        if ($depth -eq 0 -and $token.Extent.EndOffset -gt $at) { Piece $at $tag $token.Text.Substring($at - $start) }
    }
}

function Name($command) {
    $raw = $command.CommandElements[0].Extent.Text
    $name = $command.GetCommandName()
    if ("$($command.CommandElements[0].GetType().Name)" -eq 'ExpandableStringExpressionAst') { $name = '' }
    if ($raw -ceq $name) { return Show $raw }
    (Show $raw) + '=>' + (Show $name)
}

foreach ($line in [IO.File]::ReadAllLines($Corpus)) {
    if (-not $line.StartsWith('> ')) { continue }
    $text = $line.Substring(2).Replace($newline, "`n").Replace($tab, "`t")
    $tokens = $null
    $errors = $null
    $ast = $parser::ParseInput($text, [ref]$tokens, [ref]$errors)
    $mark = if ($errors.Count -eq 0) { '+' } elseif ($errors[0].IncompleteInput) { '-' } else { '!' }
    $commands = $ast.FindAll({ param($node) $commandAst.IsInstanceOfType($node) }, $true) |
        Sort-Object { $_.CommandElements[0].Extent.StartOffset }
    $names = New-Object 'Collections.Generic.HashSet[int]'
    foreach ($command in $commands) { [void]$names.Add($command.CommandElements[0].Extent.StartOffset) }
    $line
    "$mark " + (@(Pieces $tokens | Sort-Object At | ForEach-Object Text) -join ' ')
    '= ' + (@($commands | ForEach-Object { Name $_ }) -join ' | ')
}
