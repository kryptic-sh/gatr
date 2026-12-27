<#
.SYNOPSIS
    Checks on Windows that the load of a disk that `gatr status` shows is right.

.DESCRIPTION
    Writes to the disk that this checkout is on for about half a minute, 20 GiB
    at most, asks `gatr status --json` for its load meanwhile, and compares the
    means with those of Windows' own counters, `Avg. Disk sec/Transfer` and
    `Current Disk Queue Length`. It throws if they differ too much, or if there
    is too little to judge by, and prints every figure.

    By hand, after `cargo build`, in a PowerShell that is not elevated:

        powershell -ExecutionPolicy Bypass -File scripts\disk-load.ps1

    Works in Windows PowerShell 5.1, which every Windows has, and in PowerShell
    7. The files it writes to go when it ends. A few small ones and a copy of
    gatr stay in target\disk-load.

.PARAMETER Gatr
    The gatr to check.

.PARAMETER StandardUser
    Run gatr as a new local user who is no administrator, whom this removes
    again. Only on a runner that GitHub hosts, which is thrown away: not on a PC,
    nor on a self-hosted runner.

.PARAMETER SelfTest
    Only check the comparison itself, on fixed numbers: above all that it
    refuses a wrong unit. Runs on every OS.

.PARAMETER SampleIn
    For the script's own use: be the process that runs gatr, in this directory.
#>
[CmdletBinding(DefaultParameterSetName = 'Check')]
param(
    [Parameter(ParameterSetName = 'Check')]
    [string] $Gatr,
    [Parameter(ParameterSetName = 'Check')]
    [switch] $StandardUser,
    [Parameter(ParameterSetName = 'SelfTest', Mandatory)]
    [switch] $SelfTest,
    [Parameter(ParameterSetName = 'Sample', Mandatory)]
    [string] $SampleIn
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# How far apart two means may be, as a factor. It has to be under the square root
# of 10: then, whatever the two really differ by, no figure can pass both in the
# right unit and in one that is 10 times off or more. Under load they were less
# than a third apart on a real PC (docs/platforms.md; on a quiet disk they can be
# further, which $LeastInFlight rules out), and a runner's shared disk may be less
# steady: gatr looks for a tenth of a second at a time and a request counts when
# it finishes, so single looks vary a lot.
$Tolerance = 2.0

# With fewer requests than this in flight on average the load is too weak. In a
# look of 100 ms the requests take 100 ms times their number in flight, and
# gatr's counters drop less than 1 ms each for reads and for writes: at this
# number that is 2% at most, whatever a request takes.
$LeastInFlight = 1.0

$LeastSamples = 10
$CounterSeconds = 20

# The sampler gives up by itself after this, should nobody tell it to stop.
$SamplerMaxSeconds = 90

$AdministratorsSid = 'S-1-5-32-544'
# The integrity levels of a token that is elevated: High and System.
$ElevatedSids = 'S-1-16-12288', 'S-1-16-16384'

# The rows, looks or seconds, that say how long requests took: some finished, and
# some were in flight. $Depth is the name of the column with their number.
function Select-Timed([object[]] $Rows, [string] $Depth) {
    $Rows | Where-Object { $_.latency_ms -gt 0 -and $_.$Depth -gt 0 }
}

# The mean time of a request over all rows, each request counting once. A plain
# mean of the rows would count a slow moment with few requests like a fast one
# with many, and so depend on how long a row is, which for gatr and Windows
# differs. The rows do not say how many requests finished, but over a time t with
# d in flight, each taking l, it is about d * t / l (Little's law), and t is the
# same for all rows of a series.
#
# What stays off: d is a snapshot, or two; and where l is not short against t, as
# when the disk stalls during a look, the requests of that look are guessed as if
# it had gone on as before, which pulls the mean towards the fast moments. Rows of
# 0 ms are left out by Select-Timed: less than a millisecond of request time was
# counted there, so hardly any of the requests.
function Get-RequestMean([object[]] $Rows, [string] $Depth) {
    $inFlight = 0.0
    $finished = 0.0
    foreach ($row in Select-Timed $Rows $Depth) {
        $inFlight += $row.$Depth
        $finished += $row.$Depth / $row.latency_ms
    }
    $inFlight / $finished
}

# What is wrong with the figures, one text each; nothing if they agree. A look of
# gatr has latency_ms and requests_in_flight, null where not measured, and a
# second of the counters has latency_ms and queue.
function Get-Problem {
    param(
        [Parameter(Mandatory)] [AllowEmptyCollection()] [object[]] $Looks,
        [Parameter(Mandatory)] [AllowEmptyCollection()] [object[]] $Seconds
    )
    $depths = @($Looks | ForEach-Object { $_.requests_in_flight } | Where-Object { $null -ne $_ })
    $latencies = @($Looks | ForEach-Object { $_.latency_ms } | Where-Object { $null -ne $_ })
    $problems = @(
        if ($Looks.Count -lt $LeastSamples) {
            "samples are missing: gatr looked $($Looks.Count) times, not at least $LeastSamples"
        } elseif ($depths.Count -eq 0) {
            'gatr measured nothing: requests_in_flight was null in every look'
        } elseif ($depths.Count * 2 -lt $Looks.Count) {
            "gatr measured only $($depths.Count) of $($Looks.Count) looks"
        } elseif ($latencies.Count * 2 -lt $Looks.Count) {
            "gatr saw a request finish in only $($latencies.Count) of $($Looks.Count) looks"
        }
        if ($Seconds.Count -lt $LeastSamples) {
            "samples are missing: Windows' counters gave $($Seconds.Count), not at least $LeastSamples"
        } elseif ((Get-Mean $Seconds.queue) -lt $LeastInFlight -or
            @(Select-Timed $Seconds 'queue').Count * 2 -lt $Seconds.Count) {
            "the load was too weak to judge, or Windows does not count it: its counters need " +
            "$LeastInFlight request in flight on average, and a time"
        }
    )
    if ($problems) { return $problems }

    Compare-Mean 'requests in flight' (Get-Mean $depths) (Get-Mean $Seconds.queue)
    $timed = @(Select-Timed $Looks 'requests_in_flight')
    if ($timed.Count * 2 -lt $latencies.Count) {
        # As a unit that is far too small would make it.
        "wrong ms a request: gatr said 0 ms, or none in flight, in all but $($timed.Count) of " +
        "$($latencies.Count) looks, under a load that Windows counted"
    } else {
        Compare-Mean 'ms a request' (Get-RequestMean $Looks 'requests_in_flight') `
            (Get-RequestMean $Seconds 'queue')
    }
}

# What is wrong with a mean of gatr's; nothing if it is near that of Windows.
function Compare-Mean([string] $What, [double] $Ours, [double] $Theirs) {
    $factor = $Ours / $Theirs
    if ($factor -ge $Tolerance -or $factor -le 1 / $Tolerance) {
        "wrong $($What): gatr's mean $Ours is $factor times that of Windows, $Theirs " +
        "(allowed: up to a factor of $Tolerance either way)"
    }
}

function Get-Mean([double[]] $Numbers) {
    ($Numbers | Measure-Object -Average).Average
}

# Whether a token with these SIDs is that of a standard user. `whoami` lists
# Administrators for an administrator who is not elevated too, as "deny only".
function Test-StandardUser([string[]] $Sids) {
    $Sids.Count -gt 0 -and $Sids -notcontains $AdministratorsSid -and -not (Test-Elevated $Sids)
}

function Test-Elevated([string[]] $Sids) {
    [bool] ($Sids | Where-Object { $ElevatedSids -contains $_ })
}

# The groups and the integrity level of this process. By its path, as Git has a
# `whoami` too. The SIDs are the same in every language.
function Get-TokenSid {
    $csv = & "$env:SystemRoot\System32\whoami.exe" /groups /fo csv /nh
    if ($LASTEXITCODE -ne 0) { throw "whoami exited $LASTEXITCODE" }
    [regex]::Matches("$csv", 'S-1-[0-9]+(-[0-9]+)+') | ForEach-Object { $_.Value }
}

function Invoke-SelfTest {
    function Assert-Problem([string] $Case, [string] $Expected, [object[]] $Looks, [object[]] $Seconds) {
        $found = @(Get-Problem -Looks $Looks -Seconds $Seconds) -join '; '
        $asExpected = if ($Expected) { $found -like "*$Expected*" } else { $found -eq '' }
        if (-not $asExpected) { throw "self-test, $($Case): expected '$Expected', found '$found'" }
        $script:cases++
    }
    function New-Look($LatencyMs, $InFlight, [int] $Count = 20) {
        1..$Count | ForEach-Object {
            [pscustomobject]@{ latency_ms = $LatencyMs; requests_in_flight = $InFlight }
        }
    }
    function New-Second($LatencyMs, $Queue, [int] $Count = 20) {
        1..$Count | ForEach-Object { [pscustomobject]@{ latency_ms = $LatencyMs; queue = $Queue } }
    }
    $script:cases = 0
    $good = New-Look 12.5 8.0
    $windows = New-Second 12.5 8.0

    # What the two really differ by does not hide a wrong unit.
    foreach ($apart in 0.51, 0.75, 1.0, 1.5, 1.9) {
        Assert-Problem "right unit, $apart apart" '' (New-Look (12.5 * $apart) 8.0) $windows
        foreach ($unit in 10, 1000, 10000) {
            foreach ($wrong in $unit, (1 / $unit)) {
                Assert-Problem "a unit $wrong off, $apart apart" 'wrong ms a request' `
                    (New-Look (12.5 * $apart * $wrong) 8.0) $windows
            }
        }
    }
    # Half of each second is slow. Each of Windows' seconds has it all, by request.
    $mixed = New-Second (2 / (1 / 0.3 + 1 / 10.0)) 8.0
    Assert-Problem 'uneven latency' '' ((New-Look 0.3 8.0 10) + (New-Look 10.0 8.0 10)) $mixed
    foreach ($unit in 10, 1000, 10000) {
        foreach ($wrong in $unit, (1 / $unit)) {
            Assert-Problem "uneven latency, a unit $wrong off" 'wrong ms a request' `
                ((New-Look (0.3 * $wrong) 8.0 10) + (New-Look (10.0 * $wrong) 8.0 10)) $mixed
        }
    }
    # Each second is all slow or all fast, and gatr's looks are the same.
    Assert-Problem 'uneven seconds' '' ((New-Look 0.3 8.0 10) + (New-Look 10.0 8.0 10)) `
        ((New-Second 0.3 8.0 10) + (New-Second 10.0 8.0 10))
    Assert-Problem 'some looks of 0 ms' '' ((New-Look 12.5 8.0 15) + (New-Look 0.0 8.0 5)) $windows
    Assert-Problem 'some looks with none in flight' '' `
        ((New-Look 12.5 8.0 15) + (New-Look 12.5 0.0 5)) $windows
    Assert-Problem 'only looks of 0 ms' 'wrong ms a request: gatr said 0 ms' (New-Look 0.0 8.0) $windows
    Assert-Problem 'nothing in flight' 'wrong requests in flight' (New-Look 12.5 0.0) $windows
    Assert-Problem 'too many in flight' 'wrong requests in flight' (New-Look 12.5 80.0) $windows
    Assert-Problem 'no load' 'gatr measured nothing' (New-Look $null $null) $windows
    Assert-Problem 'little measured' 'gatr measured only 5 of 20' `
        ((New-Look 12.5 8.0 5) + (New-Look $null $null 15)) $windows
    Assert-Problem 'little finished' 'finish in only 5 of 20' `
        ((New-Look 12.5 8.0 5) + (New-Look $null 8.0 15)) $windows
    Assert-Problem 'some looks missing' '' ((New-Look 12.5 8.0 15) + (New-Look $null $null 5)) $windows
    Assert-Problem 'few looks' 'samples are missing: gatr' (New-Look 12.5 8.0 3) $windows
    Assert-Problem 'no looks' 'samples are missing: gatr' @() $windows
    Assert-Problem 'no counters' 'samples are missing: Windows' $good @()
    Assert-Problem 'weak load' 'too weak' $good (New-Second 12.5 0.5)
    Assert-Problem 'counters at zero' 'too weak' $good (New-Second 0.0 0.0)

    $medium = 'S-1-16-8192'
    $users = 'S-1-5-32-545'
    foreach ($token in @(
            @($true, @($users, $medium)),
            @($false, @()),
            @($false, @($users, $AdministratorsSid, $medium)),
            @($false, @($users, 'S-1-16-12288')),
            @($false, @($users, 'S-1-16-16384')))) {
        $expected, $sids = $token
        if ((Test-StandardUser $sids) -ne $expected) {
            throw "self-test: a token with '$sids' should be a standard user's: $expected"
        }
        $script:cases++
    }
    Write-Host "self-test: $script:cases cases passed"
}

# The files by which the process that runs gatr and the one that started it talk,
# in the directory that both work in.
$IdentityFile = 'identity.json'
$StartFile = 'start'
$StopFile = 'stop'
$ResultFile = 'result.json'

# Write a file that is whole as soon as it is there.
function Write-Whole([string] $Path, [string] $Text) {
    Set-Content -LiteralPath "$Path.part" -Value $Text -Encoding ASCII
    Move-Item -LiteralPath "$Path.part" -Destination $Path
}

# Wait until one of the files is there.
function Wait-File([string[]] $Paths, [int] $Seconds, [string] $What) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while (-not ($Paths | Where-Object { Test-Path -LiteralPath $_ })) {
        if ($clock.Elapsed.TotalSeconds -gt $Seconds) { throw "$What did not come within $Seconds s" }
        Start-Sleep -Milliseconds 100
    }
}

# Say who this is, then ask gatr for the load from the start file to the stop file.
function Invoke-Sampler([string] $Directory) {
    $result = [ordered]@{ error = $null; looks = @() }
    try {
        Set-Location -LiteralPath $Directory
        $env:GATR_DIR = Join-Path $Directory 'state'
        $identity = @{
            user = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
            sids = @(Get-TokenSid)
        }
        Write-Whole (Join-Path $Directory $IdentityFile) (ConvertTo-Json $identity)
        Wait-File (Join-Path $Directory $StartFile) $SamplerMaxSeconds 'the start'
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $result.looks = @(
            while (-not (Test-Path -LiteralPath (Join-Path $Directory $StopFile)) -and
                $clock.Elapsed.TotalSeconds -lt $SamplerMaxSeconds) {
                $json = & (Join-Path $Directory 'gatr.exe') status --json
                if ($LASTEXITCODE -ne 0) { throw "gatr status exited $LASTEXITCODE" }
                ($json | Out-String | ConvertFrom-Json).disk |
                    Select-Object -Property latency_ms, requests_in_flight,
                    @{ Name = 'ticks'; Expression = { [DateTime]::UtcNow.Ticks } }
                Start-Sleep -Milliseconds 200
            }
        )
    } catch {
        $result.error = "$_"
    }
    Write-Whole (Join-Path $Directory $ResultFile) (ConvertTo-Json $result -Depth 4)
}

# Writers that each overwrite a file of their own, block after block, and wait for
# each block to be on the disk (write-through). One file for all would let NTFS do
# one write at a time. C# 5, for Windows PowerShell 5.1.
$DiskLoadSource = @'
using System;
using System.Diagnostics;
using System.IO;
using System.Threading;

public sealed class DiskLoad
{
    const int BlockBytes = 16 * 1024;
    const int FileBytes = 8 * 1024 * 1024;

    readonly Stopwatch clock = new Stopwatch();
    readonly FileStream[] files;
    readonly Thread[] threads;
    readonly long maxBlocks;
    readonly int maxSeconds;
    long started;
    long finished;
    long writeTicks;
    volatile bool stop;
    volatile string failure;

    public DiskLoad(string directory, int writers, long maxBytes, int maxSeconds)
    {
        this.maxBlocks = maxBytes / BlockBytes;
        this.maxSeconds = maxSeconds;
        files = new FileStream[writers];
        threads = new Thread[writers];
        // Random, as a disk may compress. Never changed, so all share it.
        var data = new byte[FileBytes];
        new Random(1).NextBytes(data);
        try
        {
            for (int i = 0; i < writers; i++)
            {
                files[i] = new FileStream(
                    Path.Combine(directory, "load-" + i + ".bin"), FileMode.CreateNew,
                    FileAccess.Write, FileShare.Read, 1,
                    FileOptions.WriteThrough | FileOptions.DeleteOnClose);
                files[i].Write(data, 0, FileBytes);
            }
        }
        catch
        {
            CloseFiles();
            throw;
        }
        clock.Start();
        for (int i = 0; i < writers; i++)
        {
            var file = files[i];
            threads[i] = new Thread(() => Run(file, data));
            threads[i].IsBackground = true;
            threads[i].Start();
        }
    }

    void Run(FileStream file, byte[] data)
    {
        try
        {
            for (int at = 0; !stop && clock.Elapsed.TotalSeconds < maxSeconds; at = (at + BlockBytes) % FileBytes)
            {
                if (Interlocked.Increment(ref started) > maxBlocks) return;
                if (at == 0) file.Position = 0;
                long before = Stopwatch.GetTimestamp();
                file.Write(data, at, BlockBytes);
                Interlocked.Add(ref writeTicks, Stopwatch.GetTimestamp() - before);
                Interlocked.Increment(ref finished);
            }
        }
        catch (Exception error)
        {
            failure = error.Message;
        }
    }

    // Why a write failed; null if none did.
    public string Failure { get { return failure; } }

    // Whether all of it still runs, so before its limit of time or size.
    public bool Running
    {
        get
        {
            foreach (var thread in threads)
                if (!thread.IsAlive) return false;
            return true;
        }
    }

    public string Figures
    {
        get
        {
            long done = Math.Max(1, Interlocked.Read(ref finished));
            double ms = 1000.0 * Interlocked.Read(ref writeTicks) / Stopwatch.Frequency;
            double mib = done * (BlockBytes / 1048576.0);
            return String.Format("{0} writes of {1} KiB, {2:F2} ms each as the writer saw it, {3:F0} MiB/s",
                done, BlockBytes / 1024, ms / done, mib / clock.Elapsed.TotalSeconds);
        }
    }

    void CloseFiles()
    {
        foreach (var file in files)
            if (file != null) file.Dispose();
    }

    // End it. False if a write still hangs after so many seconds: its file then
    // closes with the process.
    public bool Stop(int seconds)
    {
        stop = true;
        var limit = Stopwatch.StartNew();
        foreach (var thread in threads)
        {
            var left = TimeSpan.FromSeconds(seconds) - limit.Elapsed;
            if (!thread.Join(left > TimeSpan.Zero ? left : TimeSpan.Zero)) return false;
        }
        CloseFiles();
        return true;
    }
}
'@

$Writers = 8
# In small blocks, as only the number in flight matters here and the writes wear
# an SSD. A fast one may reach this before the time is up: then what was measured
# until then counts.
$LoadMaxBytes = 20GB
$LoadMaxSeconds = 60
$WarmUpSeconds = 2
# How long a part that was told to end may take.
$StopSeconds = 5

# The name of the disk of a drive among the instances of the PhysicalDisk
# counters, such as `0 C: D:`: the number of the disk and its drives. Unlike
# Get-Partition it is there for whoever may read the counters.
function Get-DiskInstance([string] $Drive) {
    try {
        $all = (Get-Counter -Counter '\PhysicalDisk(*)\Current Disk Queue Length').CounterSamples
    } catch {
        throw "cannot read Windows' disk counters, which have other names on a Windows that is not English: $_"
    }
    $names = @($all | ForEach-Object { $_.InstanceName })
    $found = @($names | Where-Object { ($_ -split ' ') -contains $Drive })
    if ($found.Count -ne 1) {
        throw "$Drive is on $($found.Count) disks that Windows counts, not on one: $($names -join ', ')"
    }
    $found[0]
}

# Windows' own figures, one for each second that the load ran through.
function Get-CounterSecond([string] $Instance, $Load) {
    $counters = @(
        "\PhysicalDisk($Instance)\Avg. Disk sec/Transfer"
        "\PhysicalDisk($Instance)\Current Disk Queue Length"
    )
    foreach ($second in 1..$CounterSeconds) {
        $failures = $null
        $set = Get-Counter -Counter $counters -ErrorAction SilentlyContinue -ErrorVariable failures
        foreach ($failure in $failures) { Write-Host "Get-Counter: $failure" }
        if (-not $Load.Running) { return }
        if (-not $set) { continue }
        $good = @($set.CounterSamples | Where-Object { $_.Status -eq 0 })
        $time = @($good | Where-Object { $_.Path -like '*\avg. disk sec/transfer' })
        $queue = @($good | Where-Object { $_.Path -like '*\current disk queue length' })
        if ($time -and $queue) {
            [pscustomobject]@{
                latency_ms = 1000 * $time[0].CookedValue
                queue      = $queue[0].CookedValue
                ticks      = [DateTime]::UtcNow.Ticks
            }
        }
    }
}

function Write-Figures([string] $Who, [object[]] $Rows, [string] $Depth) {
    $format = { param($number) if ($null -eq $number) { '-' } else { '{0:F2}' -f [double] $number } }
    $texts = $Rows | ForEach-Object { "$(& $format $_.latency_ms)/$(& $format $_.$Depth)" }
    Write-Host "$Who, ms a request/in flight, $($Rows.Count) times: $($texts -join ' ')"
    foreach ($figure in 'latency_ms', $Depth) {
        $numbers = @($Rows | ForEach-Object { $_.$figure } | Where-Object { $null -ne $_ } | Sort-Object)
        if ($numbers) {
            $summary = (Get-Mean $numbers), $numbers[[Math]::Floor($numbers.Count / 2)], $numbers[0], $numbers[-1]
            Write-Host ("  {0}: mean {1:F2}, median {2:F2}, {3:F2} to {4:F2}" -f (@($figure) + $summary))
        }
    }
    if (Select-Timed $Rows $Depth) {
        Write-Host ("  each request counting once: {0:F2} ms" -f (Get-RequestMean $Rows $Depth))
    }
}

# A local user in no group that this script put it in, so a standard one, and its
# credential. The password is masked before anything could print it.
function New-StandardUser {
    $bytes = New-Object byte[] 24
    $random = [Security.Cryptography.RandomNumberGenerator]::Create()
    $random.GetBytes($bytes)
    $random.Dispose()
    # The end is for a policy that wants every kind of character.
    $password = [Convert]::ToBase64String($bytes) + 'aA1!'
    Write-Host "::add-mask::$password"
    $secret = ConvertTo-SecureString $password -AsPlainText -Force
    $user = New-LocalUser -Name 'gatr-disk-load' -Password $secret -Description 'temporary, for a check in CI'
    [pscustomobject]@{
        Sid        = $user.SID.Value
        Credential = New-Object Management.Automation.PSCredential('gatr-disk-load', $secret)
    }
}

# End the process that runs gatr, and the gatr it runs, if they do not end by
# themselves. The directory of this run is in the command line of both and of no
# other process, so a PID that another process has by now does not match.
function Stop-Sampler([int] $Id, [string] $Run) {
    try {
        $clock = [Diagnostics.Stopwatch]::StartNew()
        while ($true) {
            $left = @(Get-CimInstance Win32_Process -Filter "ProcessId = $Id OR ParentProcessId = $Id" |
                    Where-Object { "$($_.CommandLine)".Contains($Run) })
            if (-not $left) { return }
            if ($clock.Elapsed.TotalSeconds -gt $StopSeconds) { break }
            Start-Sleep -Milliseconds 200
        }
        # What lets an administrator end a process of another user.
        if ($StandardUser) { [Diagnostics.Process]::EnterDebugMode() }
        foreach ($process in $left) {
            Write-Host "stopping $($process.Name), process $($process.ProcessId), which did not end"
            Stop-Process -Id $process.ProcessId -Force
        }
    } catch {
        # Not worth hiding the verdict for: it ends by itself in the end.
        Write-Host "cannot end the process that runs gatr: $_"
    }
}

function Invoke-Check {
    # A self-hosted runner has GITHUB_ACTIONS too, and is somebody's machine.
    if ($StandardUser -and -not ($env:GITHUB_ACTIONS -eq 'true' -and
            $env:RUNNER_ENVIRONMENT -eq 'github-hosted')) {
        throw '-StandardUser creates a user, so it is only for a runner that GitHub hosts'
    }
    $root = Split-Path -Parent $PSScriptRoot
    $binary = if ($Gatr) { $Gatr } else { Join-Path $root 'target\debug\gatr.exe' }
    $binary = (Resolve-Path -LiteralPath $binary).ProviderPath
    $drive = [IO.Path]::GetPathRoot($root).TrimEnd('\')
    $instance = Get-DiskInstance $drive
    Write-Host "the disk of $($drive) '$instance'"

    # A directory of this run, on the checkout's disk: gatr shows the disk of the
    # directory it runs in. The copies let the standard user read them there.
    $run = Join-Path $root "target\disk-load\$(Get-Date -Format 'yyyyMMdd-HHmmss')-$PID"
    New-Item -ItemType Directory -Path $run | Out-Null
    Copy-Item -LiteralPath $binary -Destination (Join-Path $run 'gatr.exe')
    $script = Join-Path $run 'disk-load.ps1'
    Copy-Item -LiteralPath $PSCommandPath -Destination $script

    $user = $null
    $load = $null
    $sampler = $null
    $resultPath = Join-Path $run $ResultFile
    $stopPath = Join-Path $run $StopFile
    try {
        $start = @{
            FilePath         = (Get-Process -Id $PID).Path
            ArgumentList     = "-NoProfile -ExecutionPolicy Bypass -File `"$script`" -SampleIn `"$run`""
            WorkingDirectory = $run
            WindowStyle      = 'Hidden'
        }
        if ($StandardUser) {
            # Also shows that the test of a token can fail.
            if (Test-StandardUser (Get-TokenSid)) { throw 'only an administrator can create a user' }
            $user = New-StandardUser
            & "$env:SystemRoot\System32\icacls.exe" $run /grant "*$($user.Sid):(OI)(CI)M" /Q
            if ($LASTEXITCODE -ne 0) { throw "icacls exited $LASTEXITCODE" }
            $start.Credential = $user.Credential
            # An environment of its own, not this one with its TEMP.
            $start.UseNewEnvironment = $true
        }
        $sampler = Start-Process @start -PassThru
        Wait-File (Join-Path $run $IdentityFile), $resultPath 60 'word from the process that runs gatr'
        # It has no result before it was told to start, unless it failed.
        if (Test-Path -LiteralPath $resultPath) {
            $failed = Get-Content -Raw -LiteralPath $resultPath | ConvertFrom-Json
            throw "the process that runs gatr failed: $($failed.error)"
        }
        $identity = Get-Content -Raw -LiteralPath (Join-Path $run $IdentityFile) | ConvertFrom-Json
        $standard = Test-StandardUser $identity.sids
        if ($StandardUser -and -not ($standard -and $identity.user -eq $user.Sid)) {
            throw "gatr would not run as the standard user, but with these groups: $($identity.sids -join ' ')"
        }
        $kind = if ($standard) { 'a standard user: no administrator, not elevated' }
        elseif (Test-Elevated $identity.sids) { 'an elevated user, which says nothing about a standard one' }
        else { 'an administrator, not elevated' }
        Write-Host "gatr runs as $kind"

        Add-Type -TypeDefinition $DiskLoadSource
        $load = New-Object DiskLoad($run, $Writers, $LoadMaxBytes, $LoadMaxSeconds)
        Start-Sleep -Seconds $WarmUpSeconds
        Write-Whole (Join-Path $run $StartFile) ''
        $seconds = @(Get-CounterSecond $instance $load)
        Write-Whole $stopPath ''
        Wait-File $resultPath 30 'the result of the process that runs gatr'
        $failure = $load.Failure
        if (-not $load.Running) { Write-Host 'the load reached its limit of time or size, so fewer seconds count' }
        Write-Host "the load, $Writers at once: $($load.Figures)"
    } finally {
        try {
            if ($sampler) {
                if (-not (Test-Path -LiteralPath $stopPath)) { Write-Whole $stopPath '' }
                Stop-Sampler $sampler.Id $run
            }
        } finally {
            try {
                if ($load -and -not $load.Stop($StopSeconds)) { Write-Host 'a write of the load hangs' }
            } finally {
                if ($user) { Remove-LocalUser -SID $user.Sid }
            }
        }
    }

    $result = Get-Content -Raw -LiteralPath $resultPath | ConvertFrom-Json
    # Only those during the seconds of the counters.
    $until = if ($seconds) { $seconds[-1].ticks } else { 0 }
    $looks = @($result.looks | Where-Object { $_.ticks -le $until })
    Write-Figures 'gatr' $looks 'requests_in_flight'
    Write-Figures 'Windows' $seconds 'queue'
    if ($result.error) { throw "the process that runs gatr failed: $($result.error)" }
    if ($failure) { throw "a write of the load failed: $failure" }
    $problems = @(Get-Problem -Looks $looks -Seconds $seconds)
    if ($problems) { throw ($problems -join "`n") }
    Write-Host "gatr and Windows agree, within a factor of $Tolerance"
}

switch ($PSCmdlet.ParameterSetName) {
    'SelfTest' { Invoke-SelfTest }
    'Sample' { Invoke-Sampler $SampleIn }
    'Check' { Invoke-Check }
}
