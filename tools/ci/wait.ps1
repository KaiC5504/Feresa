#Requires -Version 7
<#
.SYNOPSIS
Waits until CI has passed on a commit, and fails when it has not.

.DESCRIPTION
Works for a commit on main and for the last one pushed to a pull request. Runs the failed jobs once
more by itself, since a busy runner can fail a test that is fine, and names them when they then pass:
such a test is to be fixed. A `repeat` job looks for just that, so it gets no second try. A job GitHub stopped for taking too long counts as failed too.
A commit that only changes docs gets no CI: the one before it, with the same code, then counts.
#>
param([Parameter(Mandatory)][string]$Commit, [int]$PollSeconds = 15, [int]$TimeoutMinutes = 30)

$ErrorActionPreference = 'Stop'
$short = $Commit.Substring(0, 7)
$started = Get-Date
$rerunOf = 0

function Get-FromGitHub([string]$Path) {
    foreach ($try in 1..5) {
        $answer = gh api "repos/{owner}/{repo}/$Path"
        if ($LASTEXITCODE -eq 0) { return $answer | ConvertFrom-Json }
        Start-Sleep -Seconds $PollSeconds
    }
    throw "GitHub does not answer about $Path."
}

function Get-BadJobs($Run, [int]$Attempt) {
    $jobs = Get-FromGitHub "actions/runs/$($Run.databaseId)/attempts/$Attempt/jobs?per_page=100"
    $jobs.jobs | Where-Object { $_.conclusion -in 'failure', 'cancelled', 'timed_out' -and $_.name -ne 'CI passed' }
}

# GitHub calls a job it stopped at its time limit cancelled, as it does one that a newer push ended.
function Test-TimedOut($Run) {
    foreach ($job in Get-BadJobs $Run $Run.attempt) {
        if ((Get-FromGitHub "check-runs/$($job.id)/annotations").message -match 'maximum execution time') { return $true }
    }
    $false
}

# The paths ci.yml leaves out.
function Test-OnlyDocs([string]$From, [string]$To) {
    git -C $PSScriptRoot diff --quiet $From $To -- ':/' ':(top,exclude)docs' ':(top,exclude)*.md'
    if ($LASTEXITCODE -ne 0) { return $false }
    git -C $PSScriptRoot diff --quiet $From $To -- ':(top)crates/*.md'
    $LASTEXITCODE -eq 0
}

# Said only when it changes. Without an answer it waits just the same.
$told = ''
function Show-Progress($Run) {
    $checks = ''
    if ($Run) {
        $answer = gh api "repos/{owner}/{repo}/actions/runs/$($Run.databaseId)/attempts/$($Run.attempt)/jobs?per_page=100" 2>$null
        if ($LASTEXITCODE -ne 0 -or -not $answer) { return }
        $jobs = @(($answer | ConvertFrom-Json).jobs)
        if ($jobs) { $checks = ", $(@($jobs | Where-Object status -eq 'completed').Count) of $($jobs.Count) checks done" }
    }
    $line = "Waiting for CI on $short$checks"
    if ($line -ne $script:told) { Write-Host $line }
    $script:told = $line
}

while ($true) {
    $waited =(Get-Date) - $started
    if ($waited.TotalMinutes -gt $TimeoutMinutes) { throw "CI on $short had not ended after $TimeoutMinutes minutes." }
    # An answer that does not come is asked for again until the time is up.
    $answer = gh run list --workflow CI --commit $Commit --limit 1 --json databaseId,status,conclusion,attempt 2>$null
    $run = if ($LASTEXITCODE -eq 0 -and $answer) { $answer | ConvertFrom-Json | Select-Object -First 1 }
    if ($LASTEXITCODE -eq 0 -and -not $run -and $waited.TotalMinutes -gt 3) {
        $before = git -C $PSScriptRoot rev-parse --verify --quiet "$Commit^1"
        if (-not $before -or -not (Test-OnlyDocs $before $Commit)) { throw "GitHub started no CI for $short." }
        Write-Host "$short only changes docs, so what counts is CI on the commit before it."
        $Commit = $before
        $short = $Commit.Substring(0, 7)
        $started = Get-Date
        continue
    }
    # Right after a rerun is asked for, GitHub still shows the attempt before it.
    if ($run -and $run.status -eq 'completed' -and $run.attempt -gt $rerunOf) {
        if ($run.conclusion -eq 'success') {
            Write-Host "CI passed on $short (attempt $($run.attempt))."
            if ($run.attempt -gt 1) {
                Write-Host "Failed at first, and to be fixed if the change did not cause it:"
                Get-BadJobs $run 1 | ForEach-Object { Write-Host "  $($_.name), $($_.conclusion): $($_.html_url)" }
            }
            exit 0
        }
        if ($run.attempt -ge 2 -or ($run.conclusion -ne 'failure' -and -not (Test-TimedOut $run))) {
            $jobs = (Get-BadJobs $run $run.attempt).name -join ', '
            throw "CI ended as $($run.conclusion) on $short (attempt $($run.attempt)): $jobs"
        }
        $random = Get-BadJobs $run $run.attempt | Where-Object { $_.name -like 'repeat (*' -and $_.conclusion -eq 'failure' }
        if ($random) {
            throw "A new or edited test fails at random on ${short}. Fix it, do not run the job again: $($random.html_url -join ', ')"
        }
        gh run rerun $run.databaseId --failed
        if ($LASTEXITCODE -ne 0) { throw "CI failed on $short and its failed jobs could not be run again." }
        Write-Host "CI failed on $short; its failed jobs run once more."
        $rerunOf = $run.attempt
    } else {
        Show-Progress $run
    }
    Start-Sleep -Seconds $PollSeconds
}
