Write-Host "🔍 Verificando dependencias de desarrollo para macmon v4..."

# 1. Verificar Rust / Cargo
if (!(Get-Command cargo -ErrorAction SilentlyContinue)) {
    Write-Error "❌ Error: 'cargo' no está instalado. Instala Rust (https://rustup.rs/)."
    exit 1
}
Write-Host "✅ cargo detectado: $(cargo --version)"

# 1b. Verificar MSVC Build Tools (el enlazador link.exe lo necesita Rust en Windows)
$vswhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"
$msvc = $null
if (Test-Path $vswhere) {
    $msvc = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
}
if (-not $msvc) {
    Write-Error "❌ Error: faltan las Visual Studio Build Tools con 'Desktop development with C++'. Instálalas desde https://visualstudio.microsoft.com/visual-cpp-build-tools/"
    exit 1
}
Write-Host "✅ MSVC Build Tools detectadas."

# 2. Verificar Bun (package manager del repo; no se usa npm)
if (!(Get-Command bun -ErrorAction SilentlyContinue)) {
    Write-Error "❌ Error: 'bun' no está instalado. Instala Bun (https://bun.sh/)."
    exit 1
}
Write-Host "✅ bun detectado: $(bun --version)"

# 3. Verificar WebView2 (requerido para Tauri en Windows)
$webview2 = Get-ItemProperty -Path "HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" -ErrorAction SilentlyContinue
if ($null -eq $webview2) {
    Write-Warning "⚠️ Advertencia: WebView2 Runtime no parece estar instalado. Tauri lo requiere en Windows."
    Write-Warning "💡 Instálalo desde: https://developer.microsoft.com/en-us/microsoft-edge/webview2/"
} else {
    Write-Host "✅ WebView2 Runtime detectado."
}

# 4. Instalando dependencias con Bun
Write-Host "`n📦 Instalando dependencias con Bun (si aplica)..."
if (Test-Path "apps\desktop") {
    Set-Location apps\desktop
    if (Test-Path "package.json") {
        bun install --frozen-lockfile
    } else {
        Write-Warning "⚠️ No se encontró package.json en apps/desktop, omitiendo bun install."
    }
    Set-Location ..\..
}

Write-Host "🚀 ¡Entorno configurado correctamente! Usa 'make dev' para iniciar."
