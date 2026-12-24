# build.ps1 [rom...] [-Keys aes_keys.txt] [-Out folder] [-NoPrecache] [-GameOnly] [-Compile]
#
# build.sh for Windows: builds Pocket Native and games for the handheld from
# your own ROMs, .3ds/.cci or .cia files, compressed (.zcci/.zcia) or not,
# with your console's aes_keys.txt where they are encrypted, on this PC with
# a kit that carries its programs, else inside a container (Docker Desktop
# or Podman). With no ROM it asks for them.
# The shaders the games' models need are listed for the handheld to build
# when a game first starts, -NoPrecache (or PN_PRECACHE=0) leaves that out.
# -GameOnly (or
# PN_GAME_ONLY=1) leaves Pocket Native itself out, for a card or the
# Android app that has it already. -Compile (or PN_COMPILE=1) builds with
# the C compiler, as a game that can't be translated without one is. Leaves "Pocket Native" in
# the output folder, build\ by default, to copy into roms\ports on the card.
param(
    [Parameter(Position = 0, ValueFromRemainingArguments = $true)][string[]]$Rom = @(),
    [string]$Keys = "",
    [string]$Out = "",
    [switch]$Precache,
    [switch]$NoPrecache,
    [switch]$GameOnly,
    [switch]$Compile
)
if ($NoPrecache -or (-not $Precache -and $env:PN_PRECACHE -eq "0")) { $env:PN_PRECACHE = "" } else { $env:PN_PRECACHE = "1" }
if ($GameOnly) { $env:PN_GAME_ONLY = "1" }
if ($Compile) { $env:PN_COMPILE = "1" }

$repo = Split-Path -Parent $PSScriptRoot
$Host.UI.RawUI.WindowTitle = "Pocket Native"

function Pick($title, $filter, $many) {
    Add-Type -AssemblyName System.Windows.Forms
    $dialog = New-Object System.Windows.Forms.OpenFileDialog -Property @{ Title = $title; Filter = $filter; Multiselect = $many }
    # an owner on top keeps the dialog from opening behind the console
    $owner = New-Object System.Windows.Forms.Form -Property @{ TopMost = $true }
    $picked = "$($dialog.ShowDialog($owner))" -eq "OK"
    $owner.Dispose()
    # the keyboard goes back to the console, for what the build asks next
    [void](New-Object -ComObject WScript.Shell).AppActivate("Pocket Native")
    if (-not $picked) { return @() }
    return $dialog.FileNames
}

if ($Rom.Count -eq 0) {
    $Rom = @(Pick "Pick the games to build" "3DS games (*.3ds;*.cci;*.cia;*.zcci;*.zcia)|*.3ds;*.cci;*.cia;*.zcci;*.zcia|All files|*.*" $true)
    if ($Rom.Count -eq 0) {
        Write-Host "no game picked"
        exit 2
    }
}
foreach ($file in $Rom) {
    if (-not (Test-Path -LiteralPath $file -PathType Leaf)) {
        Write-Host "usage: scripts\build.ps1 [rom...] [-Keys aes_keys.txt] [-Out folder]"
        Write-Host "no such file: $file"
        exit 2
    }
}
$Rom = @($Rom | ForEach-Object { (Resolve-Path -LiteralPath $_).Path })
if ($Keys) { $Keys = (Resolve-Path -LiteralPath $Keys -ErrorAction Stop).Path }
if (-not $Out) { $Out = Join-Path $repo "build" }
New-Item -ItemType Directory -Force -Path $Out | Out-Null
$Out = (Resolve-Path -LiteralPath $Out).Path

# a game takes the keys given, else the aes_keys.txt beside it or in the
# kit, for an encrypted one, and a .cia else the one picked when asked
function KeysFor($file) {
    if ($script:Keys) { return $script:Keys }
    foreach ($near in @((Join-Path (Split-Path -Parent $file) "aes_keys.txt"), (Join-Path $repo "aes_keys.txt"))) {
        if (Test-Path -LiteralPath $near -PathType Leaf) { return $near }
    }
    if (@(".cia", ".zcia") -notcontains [IO.Path]::GetExtension($file).ToLower()) { return $null }
    $picked = @(Pick "A .cia needs your console's aes_keys.txt, pick it" "aes_keys.txt|aes_keys.txt|Text files (*.txt)|*.txt" $false)
    if ($picked.Count -gt 0) { $script:Keys = $picked[0] }
    return $script:Keys
}

function Kit($file) {
    $arguments = @("kit", $file, $Out, "--kit", $repo, "--work", (Join-Path $Out ".work"))
    $gameKeys = KeysFor $file
    if ($gameKeys) { $arguments += @("--keys", $gameKeys) }
    if ($env:PN_PRECACHE) { $arguments += "--precache" }
    if ($env:PN_GAME_ONLY) { $arguments += "--game-only" }
    if ($env:PN_EXTRAS) { $arguments += @("--extras", $env:PN_EXTRAS) }
    & $recomp @arguments
}

# a kit that carries its programs builds on this PC, without a compiler; what
# that can't do is compiled with zig, downloaded once it's needed, and what
# doesn't build there either, or every game in a kit without the programs,
# builds in a container
$recomp = Join-Path $repo "bin\3dsrecomp.exe"
$native = (Test-Path -LiteralPath $recomp -PathType Leaf) -and (Test-Path -LiteralPath (Join-Path $repo "bin\aarch64\pocket-native") -PathType Leaf) -and $env:PROCESSOR_ARCHITECTURE -eq "AMD64"
$hopeless = @()
if ($native -and -not $env:PN_COMPILE) {
    $left = @()
    $env:RECOMP_DIRECT = "1"
    foreach ($file in $Rom) {
        Kit $file
        # 1 is a ROM no way builds: damaged, encrypted without keys, a full disk
        if ($LASTEXITCODE -eq 1) { $hopeless += $file }
        elseif ($LASTEXITCODE -ne 0) { Write-Host "== building it with the C compiler instead"; $left += $file }
    }
    Remove-Item Env:RECOMP_DIRECT
    $Rom = $left
}
if ($native -and $Rom.Count -gt 0) {
    $zigName = "zig-windows-x86_64-0.13.0"
    $toolchain = Join-Path $repo "toolchain"
    $zig = Join-Path $toolchain "$zigName\zig.exe"
    if (-not (Test-Path -LiteralPath $zig -PathType Leaf)) {
        Write-Host "== downloading the C compiler, zig 0.13.0, once"
        New-Item -ItemType Directory -Force -Path $toolchain | Out-Null
        $archive = Join-Path $toolchain "$zigName.zip"
        curl.exe -fSL "https://ziglang.org/download/0.13.0/$zigName.zip" -o $archive
        if ($LASTEXITCODE -ne 0 -or (Get-FileHash -Algorithm SHA256 -LiteralPath $archive).Hash -ne "d859994725ef9402381e557c60bb57497215682e355204d754ee3df75ee3c158") {
            Remove-Item -LiteralPath $archive -ErrorAction SilentlyContinue
            Write-Host "the download isn't the compiler it should be"
            $native = $false
        } else {
            $part = Join-Path $toolchain ".part"
            Remove-Item -Recurse -Force -LiteralPath $part -ErrorAction SilentlyContinue
            New-Item -ItemType Directory -Force -Path $part | Out-Null
            # windows' own tar: a gnu tar first on the path (devkitpro, git) takes C: for a host
            & (Join-Path $env:SystemRoot "System32\tar.exe") -xf $archive -C $part
            $unpacked = $? -and $LASTEXITCODE -eq 0
            if (-not $unpacked) {
                try { Expand-Archive -LiteralPath $archive -DestinationPath $part -Force -ErrorAction Stop; $unpacked = $true } catch { $unpacked = $false }
            }
            # half of it, past a path too long, is no compiler: fetched again next time
            if ($unpacked -and (Test-Path -LiteralPath (Join-Path $part "$zigName\zig.exe") -PathType Leaf)) {
                Move-Item -LiteralPath (Join-Path $part $zigName) -Destination $toolchain
            } else {
                Write-Host "could not unpack the compiler, the games build in a container"
                $native = $false
            }
            Remove-Item -Recurse -Force -LiteralPath $part, $archive -ErrorAction SilentlyContinue
        }
    }
}
if ($native) {
    $failed = @()
    foreach ($file in $Rom) {
        $env:RECOMP_TARGET = "aarch64-linux-gnu"; $env:CC = $zig; $env:RECOMP_A64 = "1"; $env:RECOMP_CFLAGS = "-DRECOMP_FASTMEM"
        Kit $file
        if ($LASTEXITCODE -ne 0) { $failed += $file }
    }
    $container = @("docker", "podman") | Where-Object { Get-Command $_ -ErrorAction SilentlyContinue } | Select-Object -First 1
    if ($failed.Count -eq 0 -or -not $container) {
        & (Join-Path $PSScriptRoot "update.ps1") -Check
        $failed += $hopeless
        if ($failed.Count -gt 0) {
            Write-Host "== these did not build:"
            $failed | ForEach-Object { Write-Host "   $_" }
            exit 1
        }
        exit 0
    }
    & $container info 2>&1 | Out-Null
    if ($LASTEXITCODE -ne 0) {
        Write-Host "== these did not build here, and $container is not running to try them in a container:"
        $failed | ForEach-Object { Write-Host "   $_" }
        exit 1
    }
    Write-Host "== building in a container instead: $($failed -join ', ')"
    $Rom = $failed
}

$engine = @("docker", "podman") | Where-Object { Get-Command $_ -ErrorAction SilentlyContinue } | Select-Object -First 1
if (-not $engine) {
    Write-Host "the build needs Docker Desktop or Podman"
    if (-not (Get-Command winget -ErrorAction SilentlyContinue)) { exit 1 }
    $answer = Read-Host "install Docker Desktop with winget now? (y/n)"
    if ($answer -ne "y") { exit 1 }
    winget install -e --id Docker.DockerDesktop
    Write-Host "start Docker Desktop, wait until it is running, then run this script again"
    exit 1
}
& $engine info 2>&1 | Out-Null
if ($LASTEXITCODE -ne 0) {
    Write-Host "$engine is not running, start it and run this script again"
    exit 1
}
$hash = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $repo "scripts\container\Containerfile")).Hash.ToLower().Substring(0, 12)
$image = "pocket-native-build:$hash"
& $engine image inspect $image 2>&1 | Out-Null
if ($LASTEXITCODE -ne 0) {
    Write-Host "== making the build container, once"
    & $engine build -f (Join-Path $repo "scripts\container\Containerfile") -t $image (Join-Path $repo "scripts\container")
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

$failed = $hopeless
foreach ($file in $Rom) {
    # the scratch space stays in a volume on the container's own disk,
    # compiling into a Windows folder is many times slower
    $mounts = @("-v", "${repo}:/src:ro", "-v", "pocket-native-work:/work", "-v", "${Out}:/out", "-v", "$(Split-Path -Parent $file):/rom:ro")
    $arguments = @("/rom/$(Split-Path -Leaf $file)")
    $gameKeys = KeysFor $file
    if ($gameKeys) {
        $mounts += @("-v", "$(Split-Path -Parent $gameKeys):/keys:ro")
        $arguments += "/keys/$(Split-Path -Leaf $gameKeys)"
    }
    # the picks as the container sees them, the game's folder at /rom
    $picks = @()
    if ($env:PN_EXTRAS -and (Test-Path -LiteralPath $env:PN_EXTRAS)) {
        $dir = (Split-Path -Parent $file).TrimEnd('\') + '\'
        $lines = @(Get-Content -LiteralPath $env:PN_EXTRAS -Encoding UTF8 | ForEach-Object {
            $parts = $_ -split "`t"
            if ($parts.Count -ge 3 -and $parts[2].StartsWith($dir, [System.StringComparison]::OrdinalIgnoreCase)) {
                $parts[2] = "/rom/" + $parts[2].Substring($dir.Length).Replace('\', '/')
            }
            $parts -join "`t"
        })
        $inside = Join-Path $Out ".work\extras-container.txt"
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $inside) | Out-Null
        [System.IO.File]::WriteAllLines($inside, [string[]]$lines)
        $picks = @("-e", "PN_EXTRAS=/out/.work/extras-container.txt")
    }
    & $engine run --rm @mounts -e CARGO_HOME=/work/cargo -e CARGO_TARGET_DIR=/work/target -e HOME=/work -e "PN_PRECACHE=$env:PN_PRECACHE" -e "PN_GAME_ONLY=$env:PN_GAME_ONLY" @picks `
        $image bash /src/scripts/container/inside.sh @arguments
    if ($LASTEXITCODE -ne 0) { $failed += $file }
}
& (Join-Path $PSScriptRoot "update.ps1") -Check
if ($failed.Count -gt 0) {
    Write-Host "== these did not build:"
    $failed | ForEach-Object { Write-Host "   $_" }
    exit 1
}
exit 0
