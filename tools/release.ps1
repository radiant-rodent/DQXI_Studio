<#
Builds the downloadable DQXI-Studio.exe, checks it, and (only with -Publish) puts it on GitHub.

  tools\release.ps1                        build, check and scan; nothing leaves this PC
  tools\release.ps1 -Publish               ... then create the release for everyone
  tools\release.ps1 -Publish -Prerelease   ... as a prerelease: the app does not advertise it
  tools\release.ps1 -Publish -Draft        ... as a draft only you can see

The version is the one in viewer_rs\Cargo.toml; its section in CHANGELOG.md becomes the release text.
#>
param([switch]$Publish, [switch]$Prerelease, [switch]$Draft, [string]$OutDir)
$ErrorActionPreference = 'Stop'
# programs report progress on stderr, which is no failure: their exit codes are checked instead
function Invoke-Program([scriptblock]$run) { $ErrorActionPreference = 'Continue'; & $run }
$repo = Split-Path $PSScriptRoot -Parent
$rust = Join-Path $repo 'viewer_rs'
if (-not $OutDir) { $OutDir = Join-Path $repo 'out\release' }
# Defender does not find a file by a relative path
$OutDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutDir)
function Stop-Release($why) { Write-Host "STOPPED: $why" -ForegroundColor Red; exit 1 }

# --- version and notes
$toml = [IO.File]::ReadAllText((Join-Path $rust 'Cargo.toml'))
if ($toml -notmatch '(?s)\[workspace\.package\].*?version = "([^"]+)"') { Stop-Release 'no version in viewer_rs\Cargo.toml' }
$version = $Matches[1]
$log = [IO.File]::ReadAllText((Join-Path $repo 'CHANGELOG.md')) -replace "`r`n", "`n"
if ($log -notmatch "(?s)\n## $([regex]::Escape($version))[^\n]*\n(.*?)(?=\n## |\z)") { Stop-Release "CHANGELOG.md has no section for $version" }
$notes = $Matches[1].Trim()
Write-Host "DQXI Studio $version"

# --- build: C runtime linked in (no VC++ redistributable), no paths of this PC in the exe
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$sep = [char]0x1f
$env:CARGO_ENCODED_RUSTFLAGS = @(
    '-Ctarget-feature=+crt-static', '-Clink-arg=/PDBALTPATH:%_PDB%',
    "--remap-path-prefix=$repo=dqxi", "--remap-path-prefix=$cargoHome=cargo", "--remap-path-prefix=$env:USERPROFILE=home") -join $sep
$env:CL = "/DNDEBUG $env:CL"
$target = Join-Path $rust 'target_release'
Push-Location $rust
try { Invoke-Program { cargo build --release --locked -p viewer_rs --features standalone --target-dir $target } } finally { Pop-Location }
if ($LASTEXITCODE -ne 0) { Stop-Release 'the build failed' }
New-Item -ItemType Directory -Force $OutDir | Out-Null
$exe = Join-Path $OutDir 'DQXI-Studio.exe'
Copy-Item (Join-Path $target 'release\viewer_rs.exe') $exe -Force

# --- checks
$text = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($exe))
foreach ($p in @($env:USERPROFILE, $repo, $env:USERPROFILE.Replace('\', '/'), $repo.Replace('\', '/'))) {
    if ($text.IndexOf($p, [StringComparison]::OrdinalIgnoreCase) -ge 0) { Stop-Release "the exe contains a path of this PC ($p)" }
}
foreach ($dll in 'vcruntime140', 'msvcp140', 'api-ms-win-crt') {
    if ($text.IndexOf($dll, [StringComparison]::OrdinalIgnoreCase) -ge 0) { Stop-Release "the exe needs $dll, which not every PC has" }
}
$text = $null
$info = (Get-Item $exe).VersionInfo
if ($info.ProductName -ne 'DQXI Studio') { Stop-Release 'the exe has no version details' }

# --- the exe on its own: a new project folder, nothing else on the PATH
$try = Join-Path ([IO.Path]::GetTempPath()) "dqxi_release_$PID"
New-Item -ItemType Directory -Force $try | Out-Null
$old = $env:PATH
$env:PATH = "$env:SystemRoot\System32"
$env:DQXI_SETTINGS_DIR = Join-Path $try 'settings'
try {
    Copy-Item $exe $try
    $status = & (Join-Path $try 'DQXI-Studio.exe') --cli --root $try setup check | Out-String
    if ($status -notmatch '@@status') { Stop-Release "the exe does not start on its own: $status" }
} finally {
    $env:PATH = $old
    Remove-Item Env:DQXI_SETTINGS_DIR
    Remove-Item -Recurse -Force $try
}

# --- Windows Defender
$mp = Join-Path $env:ProgramFiles 'Windows Defender\MpCmdRun.exe'
if (Test-Path $mp) {
    Invoke-Program { & $mp -Scan -ScanType 3 -File $exe -DisableRemediation }
    if ($LASTEXITCODE -ne 0) { Stop-Release 'Windows Defender reports the exe (or could not scan it)' }
} else { Stop-Release 'Windows Defender is not on this PC, so the exe was not scanned' }

$hash = (Get-FileHash $exe -Algorithm SHA256).Hash.ToLower()
$notesFile = Join-Path $OutDir 'notes.md'
# pictures go below the line: the app's update window shows only the text above it
$commit = Invoke-Program { git -C $repo rev-parse HEAD 2>$null }
$lines = $notes -split "`n"
$pictures = @($lines | Where-Object { $_ -match '^!\[' }) -replace '\]\(docs/', "](https://raw.githubusercontent.com/radiant-rodent/DQXI_Studio/$commit/docs/" -join "`n"
$notes = (@($lines | Where-Object { $_ -notmatch '^!\[' }) -join "`n").Trim()
if ($pictures) { $pictures += "`n`n" }
[IO.File]::WriteAllText($notesFile, "$notes`n`n---`n${pictures}Download **DQXI-Studio.exe** and run it. You need your own dump of the game.`n`nSHA-256: ``$hash```n")
Write-Host ("OK: {0} ({1:n1} MB)  sha256 {2}" -f $exe, ((Get-Item $exe).Length / 1MB), $hash) -ForegroundColor Green
if (-not $Publish) { Write-Host 'Nothing was published. Add -Publish (and -Prerelease or -Draft) to do that.'; exit 0 }

# --- publish, only from an unchanged clone and as the repository's owner
Push-Location $repo
try {
    $slug = 'radiant-rodent/DQXI_Studio'
    if (git status --porcelain) { Stop-Release 'the clone has uncommitted changes' }
    Invoke-Program { git fetch -q origin }
    $head = git rev-parse HEAD
    if (-not (git branch -r --contains $head)) { Stop-Release 'this commit is not on GitHub yet: push first' }
    $me = gh api user --jq .login
    if ($me -ne $slug.Split('/')[0]) { Stop-Release "gh is signed in as another account ($me)" }
    $a = @('release', 'create', "v$version", $exe, '--repo', $slug, '--target', $head, '--title', "DQXI Studio $version", '--notes-file', $notesFile)
    if ($Prerelease) { $a += '--prerelease' }
    if ($Draft) { $a += '--draft' }
    Invoke-Program { gh @a }
    if ($LASTEXITCODE -ne 0) { Stop-Release 'gh could not create the release' }
} finally { Pop-Location }
