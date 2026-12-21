# Build in a new working copy. Only "measure" contains the test IPC and driver.
# Run from a checkout with pnpm, Rust and Git on PATH. Keep this script beside inject.ts.
[CmdletBinding()]
param(
    [string]$RepoRoot,
    [string]$BuildRoot = (Join-Path ([IO.Path]::GetTempPath()) 'runepad-tauri-perf'),
    [ValidateSet('measure','bench')]
    [string]$Variant = 'measure',
    [switch]$DeferWordCount
)

$ErrorActionPreference = 'Stop'
if (!$RepoRoot) {
    $RepoRoot = git -C $PSScriptRoot rev-parse --show-toplevel
    if ($LASTEXITCODE -ne 0) { throw 'Specify -RepoRoot with the Runepad checkout.' }
}
$RepoRoot = (Resolve-Path -LiteralPath $RepoRoot).Path
$BuildRoot = [IO.Path]::GetFullPath($BuildRoot)
$work = Join-Path $BuildRoot ("src-$Variant-" + [guid]::NewGuid().ToString('N'))
$out = Join-Path $BuildRoot $Variant
if ($DeferWordCount) {
    if ($Variant -ne 'measure') { throw 'Word-count experiment needs the measure driver.' }
    $out = Join-Path $BuildRoot 'deferred'
}
$utf = [Text.UTF8Encoding]::new($false)

function Update-RunepadFixture([string]$File, [string]$Match, [string]$Replacement) {
    $path = Join-Path $work $File
    $source = [IO.File]::ReadAllText($path)
    if ([regex]::Matches($source, [regex]::Escape($Match)).Count -ne 1) {
        throw "Expected a unique injection point in $File. Review the current source."
    }
    [IO.File]::WriteAllText($path, $source.Replace($Match, $Replacement), $utf)
}

# Copy tracked application files as they exist in the working tree, without
# pulling in local credentials, stale node_modules, generated assets or .git.
$files = git -C $RepoRoot -c core.quotePath=false ls-files -- src public src-tauri package.json pnpm-lock.yaml index.html vite.config.ts tsconfig.json tsconfig.node.json
if ($LASTEXITCODE -ne 0) { throw 'git ls-files failed' }
# These two modules may still be untracked in the validation worktree.
# Do not include arbitrary untracked files in the temporary build.
foreach ($module in 'src/lib/documentStats.ts', 'src-tauri/src/utils/atomic.rs') {
    if ($module -notin $files -and (Test-Path -LiteralPath (Join-Path $RepoRoot $module))) {
        $files += $module
    }
}
foreach ($file in $files) {
    $dest = Join-Path $work $file
    [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dest)) | Out-Null
    [IO.File]::Copy((Join-Path $RepoRoot $file), $dest)
}
Update-RunepadFixture 'src-tauri/tauri.conf.json' '"com.zyqzyq.runepad"' ('"com.zyqzyq.runepad.' + $Variant + '"')

if ($Variant -eq 'measure') {
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'inject.ts') -Destination (Join-Path $work 'src/inject.ts')
    Update-RunepadFixture 'src/main.tsx' 'import React from' "import './inject';`nimport React from"
    # Checkpoints may resume before slow launch files finish loading. Keep the
    # driver behind the launch milestone, or the older baseline's sole flag.
    $hook = 'src/hooks/useSessionRestore.ts'
    $ready = 'startupMeasure("launch-files-opened");'
    if (![IO.File]::ReadAllText((Join-Path $work $hook)).Contains($ready)) {
        $ready = 'restoreDone.current = true;'
    }
    Update-RunepadFixture $hook $ready "$ready`n        window.dispatchEvent(new Event('runepad-ready'));"
    $command = @'
#[tauri::command]
async fn bench_report(json: String) -> Result<(), String> {
    let path = std::env::var_os("RUNEPAD_BENCH_RESULT")
        .ok_or_else(|| "Set RUNEPAD_BENCH_RESULT before starting a benchmark".to_owned())?;
    tokio::fs::write(path, json).await.map_err(|e| e.to_string())
}

mod commands;
'@
    Update-RunepadFixture 'src-tauri/src/lib.rs' 'mod commands;' $command
    Update-RunepadFixture 'src-tauri/src/lib.rs' 'tauri::generate_handler![' "tauri::generate_handler![`n            bench_report,"
}

# Isolate a single application change. Keep the mount count, move subsequent
# full scans to 320 ms after the last edit and leave cursor updates immediate.
if ($DeferWordCount) {
    $file = 'src/components/editor/EditorPanel.tsx'
    if (Test-Path -LiteralPath (Join-Path $work 'src/lib/documentStats.ts')) {
        throw 'The deferred word-count control requires the pre-fix baseline b3ad830. Omit -DeferWordCount to measure the incremental implementation.'
    }
    $change = @'
    let words = 0;
    let pendingCount: number | undefined;
    const updateMeta = (view: EditorView, recount = true): void => {
      if (recount) words = countWords(view.state.doc.toString());
'@
    Update-RunepadFixture $file '    const updateMeta = (view: EditorView): void => {' $change
    Update-RunepadFixture $file 'wordCount: countWords(view.state.doc.toString()),' 'wordCount: words,'
    $dispatch = @'
            updateMeta(update.view, false);
            if (update.docChanged) {
              window.clearTimeout(pendingCount);
              const editor = update.view;
              pendingCount = window.setTimeout(() => updateMeta(editor), 320);
            }
'@
    Update-RunepadFixture $file '            updateMeta(update.view);' $dispatch
    Update-RunepadFixture $file '      destroyEditorInstance(docId);' "      window.clearTimeout(pendingCount);`n      destroyEditorInstance(docId);"
}

$oldTarget = $env:CARGO_TARGET_DIR
$oldConfig = $env:TAURI_CONFIG
Push-Location -LiteralPath $work
try {
    $env:CARGO_TARGET_DIR = $BuildRoot
    $env:TAURI_CONFIG = $null
    pnpm install --frozen-lockfile
    if ($LASTEXITCODE -ne 0) { throw 'pnpm install failed' }
    pnpm run build
    if ($LASTEXITCODE -ne 0) { throw 'Tauri frontend build failed' }
    cargo build --manifest-path src-tauri/Cargo.toml --release --features tauri/custom-protocol --locked
    if ($LASTEXITCODE -ne 0) { throw 'Tauri Rust build failed' }
    [IO.Directory]::CreateDirectory($out) | Out-Null
    $exe = Join-Path $out 'runepad.exe'
    Copy-Item -LiteralPath (Join-Path $BuildRoot 'release/runepad.exe') -Destination $exe -Force
    Write-Host "Executable: $exe"
    Write-Host "Temporary source copy: $work"
} finally {
    Pop-Location
    $env:CARGO_TARGET_DIR = $oldTarget
    $env:TAURI_CONFIG = $oldConfig
}
