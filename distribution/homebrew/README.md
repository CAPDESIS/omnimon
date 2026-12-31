# OmniMon Homebrew Tap (macOS)

Guide for distributing OmniMon to macOS users (Apple Silicon and x86_64) via **Homebrew Casks**.

## Setup

The Homebrew tap repo is [`chochy2001/homebrew-omnimon`](https://github.com/chochy2001/homebrew-omnimon). It contains:

- `Casks/omnimon.rb` — Desktop app Cask (v4 Tauri app)

> Canonical-org note (#141): the app repo is `CAPDESIS/omnimon`, but the tap
> lives in the personal account on purpose — there is no
> `CAPDESIS/homebrew-omnimon`. The `brew tap chochy2001/omnimon` line below
> (and in `README.md`) is therefore **not** a divergent-org typo and must not
> be "fixed" to CAPDESIS without first migrating the tap. The livecheck in
> `omnimon.rb` already points at `CAPDESIS/omnimon` releases. Migrating the
> tap to the org is an operator task (create `CAPDESIS/homebrew-omnimon`,
> move the cask, repoint the Brew Audit workflow). This PR does not close
> #141: the tap migration stays open there.

## Releasing a New Version

When publishing a new release:

1. Update `version` and `sha256` in `Casks/omnimon.rb`:
   ```bash
   shasum -a 256 OmniMon-X.Y.Z-macOS-Universal.dmg
   ```
2. Push to `homebrew-omnimon` main branch.
3. Copy the published cask over [`omnimon.rb`](omnimon.rb) in this folder, keeping
   its header comment. The Brew Audit workflow fails while the two differ.

## User Install

```bash
brew tap chochy2001/omnimon
brew install --cask omnimon   # Desktop app
```

Homebrew auto-updates Casks on `brew upgrade`.

The app is not notarized yet, so macOS blocks its first launch. Point users to
[First launch on macOS](../../README.md#first-launch-on-macos) (System Settings,
Privacy & Security, Open Anyway). Never tell them to disable Gatekeeper or strip
the quarantine attribute.
