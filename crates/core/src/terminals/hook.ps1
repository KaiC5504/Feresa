& {
    param($nonce, $first)
    if ($ExecutionContext.SessionState.LanguageMode -ne 'FullLanguage') { return }
    $said = @{ ran = $false; asked = $false; error = $null }
    $say = {
        param($mark, $rest)
        $now = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
        [Console]::Write("$([char]27)]133;$mark;$nonce;$now;$rest$([char]7)")
    }.GetNewClosure()
    # Every character reaches the console whatever its code page is.
    $safe = { param($text) [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes([string]$text)) }

    $wrap = {
        # A closure takes along only what is in its own scope.
        $said, $say, $inner = $said, $say, ${function:global:prompt}
        ${function:global:prompt} = {
            $ok = $?
            Set-StrictMode -Off
            $said.asked = $true
            & $say 'A'
            # The owner's own prompt can read `$?`, which this sets back to false.
            if (-not $ok) { Microsoft.PowerShell.Utility\Write-Error 'failed' -ErrorAction Ignore }
            & $inner
        }.GetNewClosure()
    }.GetNewClosure()

    $read = (Get-Command PSConsoleHostReadLine -CommandType Function -ErrorAction Ignore).ScriptBlock
    if (-not $read) { $read = { $Host.UI.ReadLine() } }
    ${function:global:PSConsoleHostReadLine} = {
        $ok = $?
        Set-StrictMode -Off
        if ($said.ran) {
            $said.ran = $false
            $code = if ($ok) { 0 }
            elseif ($global:Error.Count -and -not [object]::ReferenceEquals($global:Error[0], $said.error)) { 1 }
            elseif ($global:LASTEXITCODE) { $global:LASTEXITCODE }
            else { 1 }
            & $say "D;$code"
        }
        $folder = (Microsoft.PowerShell.Management\Get-Location -PSProvider FileSystem).ProviderPath
        & $say 'B' (& $safe $folder)
        # A prompt set since then, such as a Python environment's, may leave this one out.
        if (-not $said.asked) { & $wrap }
        $said.asked = $false
        if (-not $ok) { Microsoft.PowerShell.Utility\Write-Error 'failed' -ErrorAction Ignore }
        $line = & $read
        if ("$line".Trim()) {
            $said.ran = $true
            $said.error = if ($global:Error.Count) { $global:Error[0] }
            & $say 'C' (& $safe $line)
        }
        $line
    }.GetNewClosure()
    & $wrap
    if ($first) {
        $said.ran = $true
        & $say 'C' $first
    }
}
