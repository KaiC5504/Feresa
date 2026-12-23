#Requires -Version 7
<#
.SYNOPSIS
Waits until CI has passed on a commit, and fails when it has not.

.DESCRIPTION
Works for a commit on main and for the last one pushed to a pull request. Runs the failed jobs once
more by itself, since a busy runner can fail a test that is fine, and names them when they then pass:
such a test is to be fixed.
#>
param([Parameter(Mandatory)][string]$Commit, [int]$PollSeconds = 15, [int]$TimeoutMinutes = 25)

$ErrorActionPreference = 'Stop'
$short = $Commit.Substring(0, 7)
$started = Get-Date
$rerunOf = 0
while ($true) {
    $waited = (Get-Date) - $started
    if ($waited.TotalMinutes -gt $TimeoutMinutes) { throw "CI on $short had not ended after $TimeoutMinutes minutes." }
    # An answer that does not come is asked for again until the time is up.
    $answer = gh run list --workflow CI --commit $Commit --limit 1 --json databaseId,status,conclusion,attempt 2>$null
    $run = if ($LASTEXITCODE -eq 0 -and $answer) { $answer | ConvertFrom-Json | Select-Object -First 1 }
    if ($LASTEXITCODE -eq 0 -and -not $run -and $waited.TotalMinutes -gt 3) { throw "GitHub started no CI for $short." }
    # Right after a rerun is asked for, GitHub still shows the attempt before it.
    if ($run -and $run.status -eq 'completed' -and $run.attempt -gt $rerunOf) {
        if ($run.conclusion -eq 'success') {
            Write-Host "CI passed on $short (attempt $($run.attempt))."
            if ($run.attempt -gt 1) {
                $jobs = gh api "repos/{owner}/{repo}/actions/runs/$($run.databaseId)/attempts/1/jobs?per_page=100" --jq '.jobs[] | select(.conclusion == "failure" and .name != "CI passed") | "  \(.name): \(.html_url)"'
                Write-Host "Failed at first, and to be fixed if the change did not cause it:"
                $jobs | Write-Host
            }
            exit 0
        }
        if ($run.attempt -ge 2 -or $run.conclusion -ne 'failure') {
            $jobs = gh run view $run.databaseId --json jobs --jq '[.jobs[] | select(.conclusion == "failure") | .name] | join(", ")'
            throw "CI ended as $($run.conclusion) on $short (attempt $($run.attempt)): $jobs"
        }
        gh run rerun $run.databaseId --failed
        if ($LASTEXITCODE -ne 0) { throw "CI failed on $short and its failed jobs could not be run again." }
        Write-Host "CI failed on $short; its failed jobs run once more."
        $rerunOf = $run.attempt
    }
    Start-Sleep -Seconds $PollSeconds
}
