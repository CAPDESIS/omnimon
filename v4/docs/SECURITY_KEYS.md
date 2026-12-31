# Generación de claves de firma para auto-update (Tauri Updater)

> **Estado (issues #196, #229):** el auto-update **no está habilitado actualmente**
> (sin `tauri-plugin-updater`, sin `createUpdaterArtifacts` y sin el secreto
> `TAURI_SIGNING_PRIVATE_KEY` provisionado en Actions). Este documento aplica
> cuando se decida activar el updater.

OmniMon reserva la configuración del Tauri Updater para distribuir actualizaciones firmadas con claves minisign. Esta clave es independiente de la clave Ed25519 que verifica los artefactos de release.

## Generar par de claves

```bash
# Genera clave privada (proteger con contraseña) y muestra la clave pública
bunx @tauri-apps/cli signer generate -w ~/.tauri/omnimon.key
```

## Configurar la clave pública

Copia la clave pública generada (una línea base64) al campo `pubkey` en:

```
apps/desktop/src-tauri/tauri.conf.json → plugins.updater.pubkey
```

## Firmar los binarios de release

En CI/CD, configura las variables de entorno:

```
TAURI_SIGNING_PRIVATE_KEY=contenido-de-~/.tauri/omnimon.key
TAURI_SIGNING_PRIVATE_KEY_PASSWORD=tu-contraseña
```

## Seguridad

- **NUNCA** commitear la clave privada al repositorio.
- La clave privada debe estar en un secret manager (GitHub Secrets, etc.).
- La clave pública SÍ se commitea en `tauri.conf.json` — es necesaria para
  que el cliente verifique la autenticidad de las actualizaciones.
- Sin una pubkey válida, el updater no puede verificar firmas y un atacante
  con capacidad MITM podría servir binarios maliciosos.

## Firma de Releases (Ed25519)

Además de la firma del updater Tauri, OmniMon firma cada artefacto de release
con Ed25519 para verificación independiente. Consultar
[RELEASE_SIGNING.md](./RELEASE_SIGNING.md) para el proceso completo.

### Claves involucradas

| Propósito | Secret en CI | Formato |
|-----------|-------------|---------|
| Firma de updates Tauri | `TAURI_SIGNING_PRIVATE_KEY` | Clave privada minisign generada por `tauri signer`; no PEM |
| Firma de releases Ed25519 | `ED25519_SIGNING_KEY` | Base64 (32 bytes) |

Ambas claves son independientes y deben configurarse por separado.

### Proceso completo de setup

1. **Generar keypair del Tauri Updater:**
   ```bash
   bunx @tauri-apps/cli signer generate -w ~/.tauri/omnimon.key
   ```
   - Clave privada: `~/.tauri/omnimon.key`
   - Clave pública: `~/.tauri/omnimon.key.pub` → copiar a `tauri.conf.json`

2. **Generar keypair Ed25519 para releases:**
   ```bash
   omnimon release generate-keypair
   ```
   - Clave privada: almacenada en OS Keyring
   - Clave pública: impresa en stdout

3. **Configurar GitHub Secrets** (ver [RELEASE_SIGNING.md](./RELEASE_SIGNING.md)):
   - `TAURI_SIGNING_PRIVATE_KEY` — contenido de `~/.tauri/omnimon.key`
   - `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` — password (puede ser vacío)
   - `ED25519_SIGNING_KEY` — base64 de la clave privada Ed25519

4. **Verificar** que `tauri.conf.json` tiene la pubkey correcta y que
   el CI puede firmar ejecutando un `workflow_dispatch` de prueba.
5. **Custodia y respaldo offline (Key Escrow):** Ver la sección
   [Custodia, Respaldo y Recuperación de Claves](./RELEASE_SIGNING.md#custodia-respaldo-y-recuperaci%C3%B3n-de-claves-key-escrow)
   en `RELEASE_SIGNING.md` para el procedimiento de bóveda offline, restauración y rotación.
