param(
    [ValidateSet("all", "cli", "viewer")]
    [string]$Target = "all",
    [int]$Jobs = 2,
    [string]$ToolsRoot = "E:/Tools"
)

$ErrorActionPreference = "Stop"

$env:RUSTUP_HOME = "$ToolsRoot/Rust/rustup"
$env:CARGO_HOME  = "$ToolsRoot/Rust/cargo"
$env:PATH        = "$ToolsRoot/Rust/cargo/bin;$ToolsRoot/w64devkit/bin;$ToolsRoot/Node.js;$env:PATH"

# 限制资源占用与中间文件生成
$env:CARGO_INCREMENTAL           = "0"
$env:CARGO_BUILD_JOBS            = "$Jobs"
$env:CARGO_PROFILE_RELEASE_DEBUG = "false"

$Root   = $PSScriptRoot
$OutDir = Join-Path $Root "build"
$TmpDir = Join-Path $env:TEMP "serialport_cargo_tmp"

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

try {
    if ($Target -eq "all" -or $Target -eq "cli") {
        $cliTmp = Join-Path $TmpDir "cli"
        & cargo build --release --offline --manifest-path (Join-Path $Root "Cargo.toml") --target-dir $cliTmp
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        Copy-Item -Force (Join-Path $cliTmp "release/serialport_cli.exe") (Join-Path $OutDir "serialport_cli.exe")
    }

    if ($Target -eq "all" -or $Target -eq "viewer") {
        $viewerDir = Join-Path $Root "viewer"
        $viewerTmp = Join-Path $TmpDir "viewer"
        $env:CARGO_TARGET_DIR = $viewerTmp
        Push-Location $viewerDir
        try {
            & "$viewerDir\node_modules\.bin\tauri.cmd" build --no-bundle -- --offline
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        } finally {
            Pop-Location
            Remove-Item Env:CARGO_TARGET_DIR -ErrorAction SilentlyContinue
        }
        Copy-Item -Force (Join-Path $viewerTmp "release/viewer.exe") (Join-Path $OutDir "viewer.exe")
        Copy-Item -Force (Join-Path $viewerTmp "release/WebView2Loader.dll") (Join-Path $OutDir "WebView2Loader.dll")
        Remove-Item -Recurse -Force -ErrorAction SilentlyContinue (Join-Path $viewerDir "dist")
    }
} finally {
    # 清理全部编译中间文件
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $TmpDir
}

Get-ChildItem $OutDir -File | Select-Object Name, @{N="MB";E={[math]::Round($_.Length/1MB,2)}} | Format-Table -AutoSize
