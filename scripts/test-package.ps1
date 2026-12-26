[CmdletBinding()]
param([switch]$Layout)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$manifest = Get-Content -LiteralPath (Join-Path $root 'Cargo.toml') -Raw
if ($manifest -notmatch '(?m)^version\s*=\s*"(\d+\.\d+\.\d+)"') {
    throw 'Cargo.toml has no numeric release version.'
}
$version = $Matches[1]
$name = "ModelScope-Manager-$version-windows-x64.7z"
# Keep this explicit list in sync with src/update.rs.
$files = @(
    'modelscope-manager.exe'
    'README.md'
    'Project.md'
    'Changelog.md'
    'LICENSE'
    'THIRD_PARTY_NOTICES.md'
    'licenses\LGPL-2.1.txt'
    'licenses\RUST-DEPENDENCIES.txt'
    'embedded-tools\7zip-zstd\7z.exe'
    'embedded-tools\7zip-zstd\7z.dll'
    'embedded-tools\7zip-zstd\History.txt'
    'embedded-tools\7zip-zstd\License.txt'
    'embedded-tools\aria2-next\aria2-next.exe'
    'embedded-tools\aria2-next\COPYING'
    'embedded-tools\aria2-next\README.md'
)
if ($Layout) { return [pscustomobject]@{ Files = $files; Archive = $name } }

$dist = Join-Path $root 'dist'
$seven = Join-Path $root 'embedded-tools\7zip-zstd\7z.exe'
$archive = Join-Path $dist $name
$digest = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
if ((Get-Content -LiteralPath "$archive.sha256" -Raw).Trim() -cne "$digest  $name") {
    throw 'SHA-256 sidecar does not match the archive.'
}

$listing = & $seven l -t7z -slt -ba $archive
if ($LASTEXITCODE -ne 0) { throw 'Cannot read the 7z manifest.' }
$members = @($listing | ForEach-Object { if ($_ -cmatch '^Path = (.+)$') { $Matches[1] } })
$expected = @($files | ForEach-Object { Join-Path 'ModelScope-Manager' $_ })
if ($members.Count -ne $expected.Count -or
    (Compare-Object -CaseSensitive -ReferenceObject $expected -DifferenceObject $members) -or
    ($listing -match '^(Symbolic Link|Hard Link|Alternate Stream) = .+')) {
    throw 'The archive contains missing, duplicate, linked or unexpected paths.'
}

# Start with a unique empty directory. Extraction also verifies each member's CRC.
$temp = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$leaf = 'modelscope-pack-' + [guid]::NewGuid().ToString('N')
$scratch = [IO.Directory]::CreateDirectory((Join-Path $temp $leaf)).FullName
try {
    & $seven x -t7z -y -bso0 -bsp0 $archive "-o$scratch"
    if ($LASTEXITCODE -ne 0) { throw 'Archive integrity test failed.' }
    $bytes = 0L
    foreach ($member in $expected) {
        $item = Get-Item -LiteralPath (Join-Path $scratch $member) -Force
        if ($item.PSIsContainer -or $item.Length -le 0 -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Invalid archive member $member"
        }
        $reference = Join-Path $dist $member
        if ((Get-FileHash -LiteralPath $item.FullName).Hash -ne (Get-FileHash -LiteralPath $reference).Hash) {
            throw "Content mismatch for $member"
        }
        $bytes += $item.Length
    }
    $exe = Join-Path $scratch 'ModelScope-Manager\modelscope-manager.exe'
    $info = (Get-Item -LiteralPath $exe).VersionInfo
    if ($info.FileVersion -ne $version -or $info.ProductVersion -ne $version) {
        throw "The executable version does not match $version."
    }
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($exe))
    try {
        if ($reader.ReadUInt16() -ne 0x5a4d) { throw 'Missing MZ signature.' }
        $reader.BaseStream.Position = 0x3c
        $reader.BaseStream.Position = $reader.ReadUInt32()
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
            throw 'The main program is not a Windows x64 executable.'
        }
    } finally {
        $reader.Dispose()
    }
    [pscustomobject]@{
        Archive = $archive
        SHA256 = $digest
        Files = $members.Count
        UnpackedMiB = [Math]::Round($bytes / 1MB, 2)
        CompressedMiB = [Math]::Round((Get-Item -LiteralPath $archive).Length / 1MB, 2)
    }
} finally {
    $resolved = (Resolve-Path -LiteralPath $scratch).Path
    if ($resolved -ne (Join-Path $temp $leaf) -or
        ((Get-Item -LiteralPath $resolved -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Unexpected temporary directory. Cleanup cancelled.'
    }
    foreach ($member in $expected) {
        $path = Join-Path $resolved $member
        if (Test-Path -LiteralPath $path -PathType Leaf) { Remove-Item -LiteralPath $path -Force }
    }
    foreach ($folder in @('embedded-tools\aria2-next', 'embedded-tools\7zip-zstd', 'embedded-tools', 'licenses', '')) {
        $path = Join-Path (Join-Path $resolved 'ModelScope-Manager') $folder
        if (Test-Path -LiteralPath $path -PathType Container) { [IO.Directory]::Delete($path) }
    }
    [IO.Directory]::Delete($resolved)
}
