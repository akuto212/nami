#requires -Version 5.1
# SPDX-License-Identifier: GPL-3.0-only
# Pass the PID of a release audio-spike.exe. No command lines or paths are queried.
param(
    [Parameter(Mandatory)][ValidateRange(1, 2147483647)][int]$ProcessId,
    [Parameter(Mandatory)][ValidateRange(1, 2147483647)][int]$Seconds
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Get-SpikeWrites {
    $io = Get-CimInstance -Query "SELECT WriteTransferCount, WriteOperationCount FROM Win32_Process WHERE ProcessId = $ProcessId"
    if ($null -eq $io -or $null -eq $io.WriteTransferCount -or
        $null -eq $io.WriteOperationCount -or $spike.HasExited) {
        throw 'Cannot read I/O counters for the original audio-spike process.'
    }
    return $io
}

$spike = [Diagnostics.Process]::GetProcessById($ProcessId)
try {
    if ($spike.ProcessName -ne 'audio-spike') { throw 'Expected the PID of audio-spike.exe.' }
    # Keep a process handle throughout so PID reuse cannot mix measurements.
    $null = $spike.Handle
    $logical = [Environment]::ProcessorCount
    $writesBefore = Get-SpikeWrites
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $workingTotal = $privateTotal = $workingPeak = $privatePeak = 0L
    $cpuPeak = 0.0
    $handlesPeak = 0

    for ($i = 0; $i -le $Seconds; $i++) {
        if ($i -gt 0) { Start-Sleep -Seconds 1 }
        $spike.Refresh()
        if ($spike.HasExited) { throw 'audio-spike exited before the measurement finished.' }
        $cpu = $spike.TotalProcessorTime.TotalSeconds
        $time = $clock.Elapsed.TotalSeconds
        $working = $spike.WorkingSet64
        $privateBytes = $spike.PrivateMemorySize64
        $handles = $spike.HandleCount
        if ($i -eq 0) {
            $firstCpu = $cpu
            $firstTime = $time
            $firstHandles = $handles
        } else {
            $usage = 100.0 * ($cpu - $lastCpu) / ($time - $lastTime) / $logical
            $cpuPeak = [Math]::Max($cpuPeak, $usage)
        }
        $lastCpu = $cpu
        $lastTime = $time
        $workingTotal += $working
        $privateTotal += $privateBytes
        $workingPeak = [Math]::Max($workingPeak, $working)
        $privatePeak = [Math]::Max($privatePeak, $privateBytes)
        $handlesPeak = [Math]::Max($handlesPeak, $handles)
    }

    $writesAfter = Get-SpikeWrites
    $elapsed = $time - $firstTime
    [pscustomobject]@{
        Samples              = $Seconds + 1
        ElapsedSeconds       = [Math]::Round($elapsed, 3)
        LogicalProcessors    = $logical
        CpuAveragePercent    = [Math]::Round(100.0 * ($cpu - $firstCpu) / $elapsed / $logical, 4)
        CpuPeakPercent       = [Math]::Round($cpuPeak, 4)
        WorkingSetAverageMiB = [Math]::Round($workingTotal / ($Seconds + 1) / 1MB, 2)
        WorkingSetPeakMiB    = [Math]::Round($workingPeak / 1MB, 2)
        PrivateAverageMiB    = [Math]::Round($privateTotal / ($Seconds + 1) / 1MB, 2)
        PrivatePeakMiB       = [Math]::Round($privatePeak / 1MB, 2)
        HandlesStart         = $firstHandles
        HandlesEnd           = $handles
        HandlesPeak          = $handlesPeak
        WriteTransferCount   = $writesAfter.WriteTransferCount - $writesBefore.WriteTransferCount
        WriteOperationCount  = $writesAfter.WriteOperationCount - $writesBefore.WriteOperationCount
        WriteScope           = 'Process-wide I/O deltas (bytes and operations), including stdout. Disk writes are not isolated.'
    }
} finally {
    $spike.Dispose()
}
