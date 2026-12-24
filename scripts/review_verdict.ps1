<#
.SYNOPSIS
Read one review verdict from an Antigravity event stream. Dot-source this file.
.DESCRIPTION
Accepts a short progress preamble before the verdict. Everything ambiguous is a blocker: the caller
records BLOCKED and never infers a verdict.
#>

# A line that presents itself as a verdict or SHA line, including quoted, listed, emphasized,
# table-cell and bracketed forms.
# A code span naming the literal marker (e.g. `VERDICT:`) is ordinary review text.
$script:MarkerPrefix = '^(?:[\s>*_`#+|\[(\x22\x27\-]|\d+[.)])*'
$script:VerdictLike = $script:MarkerPrefix + 'VERDICT[\s*_`]*:(?!`)'
$script:ShaLike = $script:MarkerPrefix + 'SHA[\s*_`]*:(?!`)'
$script:MaxPreambleLines = 5

function New-ReviewBlocker([string]$Reason) {
    [pscustomobject]@{ Verdict = 'BLOCKED'; Report = $null; Blocker = $Reason }
}

function Read-ReviewResponse {
    param([string]$Response, [string]$Sha)

    $lines = @($Response -split '\r?\n')
    $verdicts = @(for ($i = 0; $i -lt $lines.Count; $i++) {
        if ($lines[$i] -match $script:VerdictLike) { $i }
    })
    if ($verdicts.Count -eq 0) { return New-ReviewBlocker 'The response has no verdict line.' }
    if ($verdicts.Count -gt 1) { return New-ReviewBlocker 'The response has more than one verdict line.' }

    $at = $verdicts[0]
    if ($lines[$at].TrimEnd() -cnotmatch '\AVERDICT: (PASS|FAIL|BLOCKED)\z') {
        return New-ReviewBlocker 'The verdict line is malformed or quoted.'
    }
    $verdict = $Matches[1]

    $preamble = @(if ($at -gt 0) { $lines[0..($at - 1)] | Where-Object { $_.Trim() } })
    if ($preamble.Count -gt $script:MaxPreambleLines) {
        return New-ReviewBlocker 'The text before the verdict is longer than a progress preamble.'
    }
    if (@($preamble | Where-Object { $_ -match '```|~~~|\bVERDICT\s*:|\bSHA\s*:' }).Count -gt 0) {
        return New-ReviewBlocker 'The text before the verdict makes it ambiguous.'
    }

    if ($at + 1 -ge $lines.Count -or $lines[$at + 1].TrimEnd() -cne "SHA: $Sha") {
        return New-ReviewBlocker 'The verdict does not name this SHA on the next line.'
    }
    $headers = @($lines | Where-Object { $_ -match $script:ShaLike })
    if ($headers.Count -ne 1) { return New-ReviewBlocker 'The response has ambiguous SHA lines.' }

    $lines[$at] = $lines[$at].TrimEnd()
    $lines[$at + 1] = $lines[$at + 1].TrimEnd()
    $body = if ($at + 2 -lt $lines.Count) { ($lines[($at + 2)..($lines.Count - 1)] -join "`n").Trim() } else { '' }
    if (($body -replace '[^\p{L}\p{Nd}]', '').Length -lt 20) {
        return New-ReviewBlocker 'The verdict has no review body.'
    }
    [pscustomobject]@{
        Verdict = $verdict
        Report  = ($lines[$at..($lines.Count - 1)] -join "`n").Trim()
        Blocker = $null
    }
}

function Read-ReviewEvents {
    param([AllowEmptyCollection()][AllowEmptyString()][string[]]$Lines, [string]$Sha)

    try {
        $events = @($Lines | Where-Object { $_ -and $_.Trim() } | ForEach-Object {
            ConvertFrom-Json -InputObject $_ -ErrorAction Stop
        })
    } catch {
        return New-ReviewBlocker 'The event stream is malformed or cut off.'
    }
    $results = @($events | Where-Object { $_.event -eq 'result' })
    if ($results.Count -eq 0) { return New-ReviewBlocker 'The event stream has no final result.' }
    if ($results.Count -gt 1) { return New-ReviewBlocker 'The event stream has more than one final result.' }
    if ($events[-1].event -ne 'result') { return New-ReviewBlocker 'The event stream continues after its result.' }
    $result = $results[0].result
    if ($result.status -cne 'SUCCESS') { return New-ReviewBlocker 'The final result is not SUCCESS.' }
    if ($result.response -isnot [string]) { return New-ReviewBlocker 'The final result has no response text.' }
    Read-ReviewResponse -Response $result.response -Sha $Sha
}
