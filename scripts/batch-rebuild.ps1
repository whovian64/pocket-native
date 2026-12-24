# batch-rebuild.ps1 [-Out folder]
#
# batch-rebuild.sh for Windows: builds every game already in the output
# folder, build\ by default, again with this kit, as after an update or with
# the title.hints a handheld wrote, a Pocket Native folder from before 0.7.0
# moved into the layout of now first.
param(
    [string]$Out = ""
)

$repo = Split-Path -Parent $PSScriptRoot

if (-not $Out) { $Out = Join-Path $repo "build" }
$top = Join-Path $Out "Pocket Native"
$roms = Join-Path $top "roms"
# a game into roms unless one is there: the same one goes, one that differs
# stays where it was
function Place-Rom([string]$copy, [string]$id) {
    $rom = Join-Path $roms "$id.3ds"
    $there = Get-Item -LiteralPath $rom -ErrorAction SilentlyContinue
    if (-not $there) {
        New-Item -ItemType Directory -Force -Path $roms | Out-Null
        Move-Item -LiteralPath $copy -Destination $rom
    } elseif ($there.Length -eq (Get-Item -LiteralPath $copy).Length -and (Get-FileHash -LiteralPath $copy).Hash -eq (Get-FileHash -LiteralPath $rom).Hash) {
        Remove-Item -LiteralPath $copy
    } else {
        Write-Host "== left ${copy}: $rom is there already"
    }
}
# a game a rebuild from before 0.7.0 moved out of the way, left there when it
# stopped halfway, goes to roms
$staging = Join-Path $repo ".update\games"
foreach ($copy in @(Get-ChildItem -LiteralPath $staging -Filter *.3ds -ErrorAction SilentlyContinue)) {
    Place-Rom $copy.FullName $copy.BaseName
}
foreach ($empty in @($staging, (Join-Path $repo ".update"))) {
    if ((Test-Path -LiteralPath $empty) -and -not (Get-ChildItem -Force -LiteralPath $empty)) { Remove-Item -Force -LiteralPath $empty }
}
# the folder from before 0.7.0 moved as the kit moves it, by its own
# recompiler where it has one; a build in the container moves the rest
$recomp = Join-Path $repo "bin\3dsrecomp.exe"
if (Test-Path -LiteralPath $recomp -PathType Leaf) {
    & $recomp migrate $Out
} else {
    foreach ($game in @(Get-ChildItem -Path (Join-Path $top "pocket-native\games\*\game.3ds") -ErrorAction SilentlyContinue)) {
        Place-Rom $game.FullName $game.Directory.Name
    }
}

# each game builds from its copy in roms, which stays as it is; a Download
# Play child builds with its game, an update with the game it's beside
$built = @(Get-ChildItem -LiteralPath $roms -Filter *.3ds -ErrorAction SilentlyContinue | Where-Object { -not $_.BaseName.StartsWith("00040001") -and -not $_.BaseName.EndsWith(".update") } | ForEach-Object { $_.FullName })
if ($built.Count -eq 0) {
    Write-Host "== no games in $Out to build again, build them as before"
    exit 0
}
Write-Host "== building $($built.Count) game$(if ($built.Count -ne 1) { "s" }) again"
& (Join-Path $repo "scripts\build.ps1") @built -Out $Out
$status = $LASTEXITCODE
if ($status -eq 0) { Write-Host "== done: copy `"Pocket Native`" onto the card again, over the old one" }
exit $status
