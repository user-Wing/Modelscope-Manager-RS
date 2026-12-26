[CmdletBinding()]
param([switch]$SkipBuild)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$testScript = Join-Path $PSScriptRoot 'test-package.ps1'
$layout = & $testScript -Layout
$dist = Join-Path $root 'dist'
$seven = Join-Path $root 'embedded-tools\7zip-zstd\7z.exe'
$archive = Join-Path $dist $layout.Archive
$pending = Join-Path $dist ("build-{0}.7z" -f [guid]::NewGuid())

if (-not $SkipBuild) {
    Push-Location -LiteralPath $root
    try {
        & cargo build --release --locked -p modelscope-manager
        if ($LASTEXITCODE -ne 0) { throw 'Cargo release build failed.' }
    } finally {
        Pop-Location
    }
}

# Never walk the portable folder or add a wildcard. Previous installations
# may also contain user data, optional plugins or private settings.
$members = foreach ($file in $layout.Files) {
    $relative = Join-Path 'ModelScope-Manager' $file
    $target = Join-Path $dist $relative
    $source = if ($file -eq 'modelscope-manager.exe') {
        Join-Path $root 'target\release\modelscope-manager.exe'
    } else {
        Join-Path $root $file
    }
    $inputFile = Get-Item -LiteralPath $source -Force
    if ($inputFile.PSIsContainer -or $inputFile.Length -le 0 -or
        ($inputFile.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Expected a nonempty regular file at $source"
    }
    $folder = $root
    foreach ($part in ((Split-Path -Parent "dist\$relative") -split '\\')) {
        $folder = Join-Path $folder $part
        $directory = [IO.Directory]::CreateDirectory($folder)
        if ($directory.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw "Refusing a linked output directory at $folder"
        }
    }
    if (Test-Path -LiteralPath $target) {
        $previous = Get-Item -LiteralPath $target -Force
        if ($previous.PSIsContainer -or ($previous.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Refusing to replace $target"
        }
    }
    Copy-Item -LiteralPath $source -Destination $target -Force
    $relative
}

Push-Location -LiteralPath $dist
try {
    & $seven a -t7z -mx=7 -mmt=4 -bsp0 -spd $pending @members
    if ($LASTEXITCODE -ne 0) { throw '7-Zip could not create the release.' }
    Move-Item -LiteralPath $pending -Destination $archive -Force
    $digest = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
    Set-Content -LiteralPath "$archive.sha256" -Encoding ASCII -Value "$digest  $($layout.Archive)"
} finally {
    Pop-Location
    if (Test-Path -LiteralPath $pending) { Remove-Item -LiteralPath $pending -Force }
}
& $testScript
