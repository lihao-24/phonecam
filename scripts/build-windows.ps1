$ErrorActionPreference = 'Stop'
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    foreach ($tool in @('cargo', 'node', 'pnpm')) {
        Get-Command $tool -ErrorAction Stop | Out-Null
    }
    pnpm install --frozen-lockfile
    if ($LASTEXITCODE -ne 0) { throw 'pnpm install failed' }
    cargo test --locked --manifest-path src-tauri/Cargo.toml
    if ($LASTEXITCODE -ne 0) { throw 'Rust tests failed' }
    pnpm tauri build --bundles nsis
    if ($LASTEXITCODE -ne 0) { throw 'Packaging failed' }
    Get-ChildItem -Path 'src-tauri/target/release/bundle/nsis/*.exe'
} finally {
    Pop-Location
}
