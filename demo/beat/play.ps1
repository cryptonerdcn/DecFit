# Run with Windows PowerShell. Use the executable from the extracted DecFit ZIP.
param([Parameter(Mandatory)][string]$DecFit, [int]$Port = 11436)
$ErrorActionPreference = 'Stop'
$program = (Resolve-Path -LiteralPath $DecFit).Path
$source = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot 'chart.js')
$chart = ($source -replace '^const chart = ', '' -replace ';\s*$', '') | ConvertFrom-Json
$grid = ($chart.steps -join '').ToCharArray()
$tick = 60000 / $chart.bpm / 4

function Get-BeatAction([string]$Cue) {
    $body = @{state=$Cue; questions=@{action=$chart.question}} | ConvertTo-Json -Depth 6 -Compress
    $reply = $body | & $program --model $chart.model --port $Port request --stdin
    if ($LASTEXITCODE -ne 0) { throw 'Request failed. Check the Coba service and port.' }
    $answer = ($reply -join ' ') | ConvertFrom-Json
    $choice = $answer.answers.action.choice
    if ($answer.model -ne $chart.model -or $choice -cnotin 'left','right','wait') {
        throw 'Invalid Coba response.'
    }
    return $choice
}

$null = Get-BeatAction 'Empty'
Write-Host 'Playing 128 BPM on the local Coba service...'
$moves = [Collections.Generic.List[object]]::new()
$calls = 0
$clock = [Diagnostics.Stopwatch]::StartNew()
while (($t = $clock.Elapsed.TotalMilliseconds) -lt 14000) {
    $i = [int][math]::Floor(($t + 64) / $tick)
    $cue = 'Empty'
    if ($t -le $i * $tick + 48) {
        $cue = switch ($grid[$i]) {
            'L' { 'Red note' }
            'R' { 'Blue note' }
            'X' { 'Bomb' }
            default { 'Empty' }
        }
    }
    $key = Get-BeatAction $cue
    $end = $clock.Elapsed.TotalMilliseconds
    $calls++
    if ($end -gt 15000) { throw 'A request exceeded the end of the track.' }
    if ($key -ne 'wait' -or $cue -ne 'Empty') {
        $moves.Add(@($end, $key, ($end - $t)))
    }
    if ($key -eq 'wait') { continue }
    $targets = if ($key -eq 'left') { 'Lx' } else { 'RX' }
    $j = [int][math]::Floor($end / $tick + 0.5)
    foreach ($k in @($j, ($j - 1), ($j + 1))) {
        if ($k -lt 0 -or [math]::Abs($end - $k * $tick) -gt 73 -or !$targets.Contains([string]$grid[$k])) { continue }
        $grid[$k] = '.'
        break
    }
}
$name = 'beat-' + [guid]::NewGuid().ToString('N') + '.json'
@{format='decfit-beat/1'; model=$chart.model; calls=$calls; moves=$moves} |
    ConvertTo-Json -Depth 4 -Compress | Set-Content -LiteralPath $name -Encoding UTF8
Write-Host "$calls calls. Open index.html and load $name"
