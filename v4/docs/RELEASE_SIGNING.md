# Proceso de Firma de Releases — OmniMon

## Resumen

OmniMon firma digitalmente todos los artefactos de release usando Ed25519
(NIST FIPS 186-5, RFC 8032). La verificación es doble:

1. **SHA-256** — Integridad del archivo (NIST FIPS 180-4)
2. **Ed25519** — Autenticidad del firmante (solo quien posee la clave privada)

Esto cumple con **NIST SP 800-53 SI-7** (Software, Firmware, and Information
Integrity).

## Flujo de Firma

```
┌─────────────┐     ┌──────────────┐     ┌────────────────┐
│  cargo build │ ──> │ sign-release  │ ──> │  GitHub Release │
│  --release   │     │  (Ed25519)   │     │  + .sig.json    │
└─────────────┘     └──────────────┘     │  + SHA256SUMS   │
                                          │  + releases.json│
                                          └────────────────┘
```

## Comandos CLI

### Generar par de claves Ed25519

```bash
omnimon release generate-keypair
```

- La **clave privada** se almacena en el keyring nativo del OS
  (macOS Keychain / Windows Credential Manager / Linux Secret Service)
- La **clave pública** (base64) se imprime en stdout

### Firmar un artefacto

```bash
# Usando clave del keyring
omnimon release sign ./target/release/omnimon --version 6.8.2

# Usando archivo de clave
omnimon release sign ./target/release/omnimon --version 6.8.2 --key-file signing.key
```

Genera `<archivo>.sig.json` con la estructura:

```json
{
  "version": "6.8.2",
  "sha256": "abc123...",
  "signature_b64": "def456...",
  "public_key_b64": "ghi789..."
}
```

### Verificar un artefacto

```bash
# Usando la clave pública de release fijada en OmniMon
omnimon release verify ./omnimon --sig ./omnimon.sig.json

# Usando una clave pública Ed25519 obtenida de una fuente de confianza
omnimon release verify ./omnimon --sig ./omnimon.sig.json --pubkey "base64pubkey..."
```

### Calcular checksum SHA-256

```bash
omnimon release checksum ./target/release/omnimon
# Output: a1b2c3d4...  ./target/release/omnimon
```

### Generar manifiesto de release

```bash
omnimon release manifest --version 6.8.2 --dir ./target/release/
```

Genera `releases.json` con todos los artefactos del directorio, firmados
individualmente y con una firma global del manifiesto.

Los manifiestos nuevos usan `schema_version: 2`. La firma cubre versión, fecha
y, para cada artefacto, `filename`, `platform`, `arch`, SHA-256, firma del
artefacto y tamaño. Rust y `scripts/sign-release.sh` codifican esos campos con
longitud UTF-8 en bytes (`longitud#valor`) y en un orden fijo, para producir los
mismos bytes sin ambigüedad. Los manifiestos históricos sin `schema_version`
se interpretan explícitamente como versión 1 y se verifican con el payload
histórico; `schema_version` desconocido y campos adicionales se rechazan. En v1 `platform` y `arch` no están firmados y no deben considerarse autenticados.

### Verificar manifiesto

```bash
# Pasa una clave pública Ed25519 de release obtenida de una fuente de confianza.
omnimon release verify-manifest releases.json --pubkey "base64pubkey..."
```

## Almacenamiento de Claves

| Componente | Ubicación | Acceso |
|------------|-----------|--------|
| Tauri Updater: clave privada | GitHub Secret `TAURI_SIGNING_PRIVATE_KEY` (clave minisign generada por Tauri; no PEM): **aún no provisionada** (medido 2026-12-23); el updater no está habilitado (sin plugin ni `createUpdaterArtifacts`, ver #196) | Solo CI runners (cuando se provisionen) |
| Tauri Updater: clave pública | `v4/apps/desktop/src-tauri/tauri.conf.json` → `plugins.updater.pubkey` (minisign) | Embebida en la configuración de la app |
| Artefactos de release: clave privada (desarrollo) | OS Keyring (`omnimon_release/ed25519_signing_key`) | Solo el usuario local |
| Artefactos de release: clave privada (CI) | GitHub Secret `ED25519_SIGNING_KEY` (base64) | Solo CI runners |
| Artefactos de release: clave pública | `v4/crates/core/src/release-signing.pub` (base64 de 32 bytes Ed25519) | Fijada en el código de `core` (`RELEASE_SIGNING_PUBLIC_KEY_B64`), no en `tauri.conf.json` |

## Integración CI/CD

El pipeline de GitHub Actions firma automáticamente cuando:

1. Se hace push de un tag `v*` o se ejecuta `workflow_dispatch`
2. El job `release` construye los binarios con `tauri-action`
3. El job `sign-release` descarga los artefactos y:
   - Calcula SHA-256 de cada archivo → `SHA256SUMS.txt`
   - Firma cada artefacto con Ed25519 → `*.sig.json`
   - Genera `releases.json` con metadatos de todos los artefactos
   - Sube todo como assets del GitHub Release

### Configurar secretos en GitHub

Se requieren **dos pares de secrets** independientes:

#### 1. Firma del Tauri Updater (auto-update)

La clave privada generada por `bunx @tauri-apps/cli signer generate` debe
estar disponible como GitHub Secret para que `tauri-action` firme los
binarios de actualización.

```bash
# Generar keypair (si no se ha hecho):
bunx @tauri-apps/cli signer generate -w ~/.tauri/omnimon.key

# La clave privada está en ~/.tauri/omnimon.key
# La clave pública está en ~/.tauri/omnimon.key.pub (ya embebida en tauri.conf.json)

# En GitHub → Settings → Secrets and variables → Actions → New repository secret:
#   Nombre: TAURI_SIGNING_PRIVATE_KEY
#   Valor:  (contenido completo de ~/.tauri/omnimon.key)
#
#   Nombre: TAURI_SIGNING_PRIVATE_KEY_PASSWORD
#   Valor:  (el password usado al generar, vacío si no se usó)
```

> **Estado (issue #229):** los secretos `TAURI_SIGNING_PRIVATE_KEY` /
> `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` **no existen en ningún scope** de
> Actions (repo, organización o environments) a fecha de esta nota. No
> activar `createUpdaterArtifacts` ni el plugin updater hasta generar la
> clave, cargarla como secreto junto a su passphrase y verificar un
> dispatch de prueba; hacerlo antes haría fallar la firma en el release.

#### 2. Firma de releases Ed25519 (checksums + manifests)

```bash
# Generar keypair con el CLI de OmniMon:
omnimon release generate-keypair
# Copiar la clave pública (base64) impresa en stdout

# Exportar la clave privada para CI:
# La clave está en el keyring nativo. Para extraerla, consultar SECURITY_KEYS.md

# En GitHub → Settings → Secrets and variables → Actions → New repository secret:
#   Nombre: ED25519_SIGNING_KEY
#   Valor:  base64 de la clave privada (32 bytes codificados)
```

#### 3. Verificar en el workflow

El workflow `.github/workflows/omnimon-ci.yml` referencia estos secrets en:
- `release` job: `TAURI_SIGNING_PRIVATE_KEY` y `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`
  (usados implícitamente por `tauri-action`; hoy vacíos porque el secreto no
  existe y los artefactos de updater están deshabilitados)
- `sign-release` job: `ED25519_SIGNING_KEY` (usado por `scripts/sign-release.sh`)

#### 4. Rotación de claves

- Las claves son independientes: rotar la clave del updater requiere actualizar
  `TAURI_SIGNING_PRIVATE_KEY` y `plugins.updater.pubkey`; rotar la clave de
  artefactos requiere actualizar `ED25519_SIGNING_KEY` y el pin
  `v4/crates/core/src/release-signing.pub` en el código.
- Los usuarios con versiones antiguas recibirán error de verificación de firma
  y deberán descargar manualmente la nueva versión
- Documentar la rotación en el changelog del release

### Custodia, Respaldo y Recuperación de Claves (Key Escrow)

Para evitar pérdida de capacidad de firma ante rotación de administradores o borrado accidental de secretos en GitHub Actions:

1. **Responsables y custodia:**
   - **Custodio primario:** Maintainer principal de `CAPDESIS/omnimon` (gestor de contraseñas cifrado de la organización).
   - **Respaldo secundario (offline escrow):** Copia cifrada con passphrase en almacenamiento offline (bóveda física / hardware-backed backup) separada del repositorio y de GitHub Actions. Nunca se imprime el valor de la clave privada ni se almacena en el repo o en logs.
2. **Qué se respalda:**
   - Semilla privada Ed25519 (`ED25519_SIGNING_KEY`, 32 bytes base64) junto con el SHA-256 de su clave pública (`v4/crates/core/src/release-signing.pub`) como huella de verificación.
   - Clave privada minisign de Tauri Updater (`TAURI_SIGNING_PRIVATE_KEY` y su passphrase cuando se habilite el updater) junto con su fingerprint en `tauri.conf.json`.
3. **Procedimiento de restauración:**
   - Descifrar el respaldo offline en una estación limpia, verificar que la clave pública derivada coincide exactamente con `v4/crates/core/src/release-signing.pub` (p. ej. `bash scripts/sign-release.sh --check-key`), y cargar el valor en `Settings > Secrets and variables > Actions` (`CAPDESIS/omnimon`).
   - Ejecutar un `workflow_dispatch` de verificación sin publicar y limpiar archivos temporales locales (`shred`/`rm -P`).
4. **Respuesta ante compromiso o pérdida sin respaldo:**
   - Generar un nuevo par de claves (`omnimon release generate-keypair`), actualizar `v4/crates/core/src/release-signing.pub`, reemplazar `ED25519_SIGNING_KEY` en GitHub Secrets y publicar un aviso de rotación en `CHANGELOG.md` y el release siguiente.

## Verificación por Usuarios Finales

Los usuarios pueden verificar la integridad de un download:

```bash
# 1. Descargar el binario y su archivo .sig.json desde GitHub Releases
# 2. Verificar con la clave pública del proyecto:
omnimon release verify OmniMon-6.8.2-macOS-Universal.dmg \
  --sig OmniMon-6.8.2-macOS-Universal.dmg.sig.json \
  --pubkey "CLAVE_PUBLICA_BASE64"
```

O verificar procedencia SLSA y SBOM (CycloneDX 1.5) publicados en cada release:

```bash
# Verificar atestación SLSA de procedencia de compilación
gh attestation verify OmniMon-6.8.2-macOS-Universal.dmg --repo CAPDESIS/omnimon

# Verificar firma Ed25519 del SBOM CycloneDX
omnimon release verify OmniMon-6.8.2-sbom.cdx.json \
  --sig OmniMon-6.8.2-sbom.cdx.json.sig.json \
  --pubkey "CLAVE_PUBLICA_BASE64"
```

O manualmente con los checksums:

```bash
# Verificar integridad con SHA-256
sha256sum -c SHA256SUMS.txt
```

## Rollback

El verificador prueba la firma Ed25519 y el SHA-256 de cada artefacto, pero no aplica política de versión: un binario anterior con firma válida sigue verificando. El updater de Tauri no sirve para volver atrás: aún no está habilitado (ver #196) y, por defecto, solo ofrece versiones mayores que la instalada. El rollback es, por tanto, un procedimiento manual:

1. Antes de publicar una versión nueva, conserva el último binario y `releases.json` **verificados** de la release anterior.
2. Si una release publicada resulta defectuosa:
   ```bash
   # Descargar la versión anterior completa (binario + .sig.json + releases.json)
   gh release download vN-1 -d rollback/vN-1
   # Verificar firma y SHA antes de servirla
   omnimon release verify rollback/vN-1/<binario> \
     --sig rollback/vN-1/<binario>.sig.json \
     --pubkey "CLAVE_PUBLICA_BASE64"
   (cd rollback/vN-1 && sha256sum -c SHA256SUMS.txt)
   ```
3. Sirve vN-1 (o restaura su endpoint) solo tras la verificación; nunca sustituyas un artefacto sin su `.sig.json` y manifiesto verificados.
4. No borres ni reescribas la release defectuosa: el pipeline rechaza un tag ya publicado. Publica la corrección como versión nueva.
5. Permitir downgrades desde el updater queda como decisión separada: exigiría un `version_comparator` propio, y el código de verificación no distingue downgrade de re-firma legítima (#151).

## Controles NIST Implementados

| Control | Descripción | Implementación |
|---------|-------------|----------------|
| SI-7 | Software/Firmware Integrity | Ed25519 signing + SHA-256 checksums |
| SI-7(1) | Integrity Checks | `verify_release()`, `verify_release_pinned()`, `verify_release_manifest()` |
| SI-7(6) | Cryptographic Protection | Ed25519 (FIPS 186-5) + SHA-256 (FIPS 180-4) |
| SC-12 | Key Establishment | OS Keyring + GitHub Secrets |
| SC-13 | Cryptographic Protection | `ed25519-dalek` (audited Rust crate) |

## Archivos Relevantes

| Archivo | Descripción |
|---------|-------------|
| `crates/core/src/crypto.rs` | Funciones Ed25519, SHA-256, manifests |
| `crates/cli/src/main.rs` | Subcomando `release` |
| `scripts/sign-release.sh` | Script de firma para CI (usa openssl) |
| `.github/workflows/omnimon-ci.yml` | Pipeline con firma automatizada |
| `releases.example.json` | Esquema de ejemplo con valores `PLACEHOLDER_...`; no es un manifiesto real. El `releases.json` firmado lo genera y adjunta `omnimon-ci.yml` a cada GitHub Release |
| `docs/SECURITY_KEYS.md` | Gestión de claves de updater Tauri |
