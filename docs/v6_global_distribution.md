# OmniMon V6 Global Distribution Architecture

## 1. Apple Notarization
*   **Estado: pendiente.** El pipeline (`.github/workflows/omnimon-ci.yml`) firma los artefactos con Ed25519/SHA-256. La firma de actualizaciones de Tauri (`TAURI_SIGNING_PRIVATE_KEY` / `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`) no está activa porque el updater está deshabilitado y sus secretos no existen (`v4/docs/RELEASE_SIGNING.md`); tampoco hay secretos `APPLE_*` ni paso `notarytool` todavía. La referencia canónica del pendiente es `docs/ROADMAP.md`.

## 2. Cross-platform Native Packages
*   **Windows**: paquetes `msi` (targets de `tauri.conf.json`: `msi`, `appimage`, `deb`, `rpm`, `dmg`); `msix` no está habilitado.
*   **Linux**: Paquetes `.deb`, `.rpm` y `AppImage` configurados en `tauri.conf.json`.

## 3. Homebrew Cask
*   Cask en `distribution/homebrew/omnimon.rb` (tap `chochy2001/homebrew-omnimon`, `Casks/omnimon.rb`): `brew install --cask omnimon`. No existe fórmula (`Formula/omnimon.rb`) ni instalación sin `--cask`.
