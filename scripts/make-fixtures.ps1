# Gate 0 synthetic stereo FLAC. No playback, server access or external audio.
$ErrorActionPreference = 'Stop'
$directory = [IO.Directory]::CreateDirectory((Join-Path $PSScriptRoot '..\target\fixtures')).FullName

function Invoke-FixtureFfmpeg {
    & ffmpeg -nostdin -v error -xerror @args
    if ($LASTEXITCODE -ne 0) { throw "ffmpeg failed ($LASTEXITCODE)" }
}

function Get-FixtureSignal([int]$Rate, [int]$Seconds) {
    # Distinct fixed seeds make even short windows identifiable by correlation.
    $noise = "anoisesrc=sample_rate=${Rate}:duration=${Seconds}:color=white:amplitude=0.02"
    $seed = $Rate + $Seconds
    "${noise}:seed=$seed[L];${noise}:seed=$($seed+1)[R];[L][R]join=inputs=2:channel_layout=stereo"
}

function New-Fixture([string]$Name, [int]$Bits, [int]$Rate, [int]$Seconds, [string]$Signal) {
    $path = Join-Path $directory "$Name.flac"
    $format = if ($Bits -eq 16) { 's16' } else { 's32' }
    Invoke-FixtureFfmpeg -f lavfi -i $Signal '-c:a' flac -sample_fmt $format `
        -bits_per_raw_sample $Bits -metadata "title=$Name" -y $path

    $fields = 'stream=codec_name,sample_rate,bits_per_raw_sample,channels,duration_ts,time_base'
    $json = & ffprobe -v error -show_entries $fields -of json $path
    if ($LASTEXITCODE -ne 0) { throw "ffprobe failed for $Name" }
    $streams = ($json | ConvertFrom-Json).streams
    $audio = $streams[0]
    if ($streams.Count -ne 1 -or $audio.codec_name -ne 'flac' -or
        $audio.channels -ne 2 -or $audio.sample_rate -ne $Rate -or
        $audio.bits_per_raw_sample -ne $Bits -or $audio.time_base -ne "1/$Rate" -or
        $audio.duration_ts -ne ($Rate * $Seconds)) {
        throw "Unexpected stream format or duration for $Name"
    }
    Write-Output "$Name.flac  $Bits bit, $Rate Hz, $Seconds s, $($audio.duration_ts) frames"
}

New-Fixture '16-44100'  16  44100 300 (Get-FixtureSignal  44100 300)
New-Fixture '24-96000'  24  96000 300 (Get-FixtureSignal  96000 300)
New-Fixture '24-192000' 24 192000  30 (Get-FixtureSignal 192000  30)
New-Fixture '24-48000'  24  48000  30 (Get-FixtureSignal  48000  30)
New-Fixture '24-88200'  24  88200   5 (Get-FixtureSignal  88200   5)
New-Fixture '16-12345'  16  12345   5 (Get-FixtureSignal  12345   5)

$signal = Get-FixtureSignal 44100 30
$split = 44100 * 15
New-Fixture 'gapless-a' 16 44100 15 "$signal,atrim=end_sample=$split"
New-Fixture 'gapless-b' 16 44100 15 "$signal,atrim=start_sample=$split,asetpts=PTS-STARTPTS"

# Hash the decoded samples in order, ignoring timestamps and FLAC metadata.
$reference = Invoke-FixtureFfmpeg -f lavfi -i $signal '-c:a' pcm_s16le -f hash -hash sha256 -
$actual = Invoke-FixtureFfmpeg -i "$directory\gapless-a.flac" -i "$directory\gapless-b.flac" `
    -filter_complex '[0:a][1:a]concat=n=2:v=0:a=1' '-c:a' pcm_s16le -f hash -hash sha256 -
if ($reference -notmatch '^SHA256=[0-9a-f]{64}$' -or $actual -ne $reference) {
    throw 'Decoded gapless pair does not match the continuous reference'
}
Write-Output "Gapless reference (stereo s16le) $reference"
