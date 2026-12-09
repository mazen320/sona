$ErrorActionPreference = "Stop"
cargo build -p sona-wasm --target wasm32-unknown-unknown --release
New-Item -ItemType Directory -Path web -Force | Out-Null
Copy-Item target\wasm32-unknown-unknown\release\sona_wasm.wasm web\sona.wasm -Force
$size = [math]::Round((Get-Item web\sona.wasm).Length / 1KB, 1)
Write-Host "Built web\sona.wasm ($size KB)"
