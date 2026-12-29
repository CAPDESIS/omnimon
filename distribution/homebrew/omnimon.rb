# Copy of the published cask: chochy2001/homebrew-omnimon, Casks/omnimon.rb
# (v6.8.2 Universal DMG). Change it there first, then copy it here: Brew Audit
# fails when anything from the `cask` line down differs.
cask "omnimon" do
  version "6.8.2"
  sha256 "e9df28b6e3b8f5810111d72133119b1c9571bb579f757b589ce171958fa10936"

  url "https://github.com/CAPDESIS/omnimon/releases/download/v#{version}/OmniMon-#{version}-macOS-Universal.dmg"
  name "OmniMon"
  desc "Cross-platform system monitor, process manager, and AI assistant"
  homepage "https://github.com/CAPDESIS/omnimon"

  livecheck do
    url :url
    strategy :github_latest
  end

  depends_on macos: :ventura

  app "OmniMon.app"

  uninstall quit: "com.omnimon.desktop"

  zap launchctl: "com.omnimon.memory-guard",
      trash:     [
        "~/.config/macmon",
        "~/.config/omnimon/memory-guard.conf",
        "~/.local/bin/omnimon-memory-guard",
        "~/.local/lib/omnimon-memory-guard",
        "~/.local/share/macmon",
        "~/.local/state/omnimon-memory-guard",
        "~/Library/Application Support/com.omnimon.desktop",
        "~/Library/Caches/com.omnimon.desktop",
        "~/Library/LaunchAgents/com.omnimon.memory-guard.plist",
        "~/Library/LaunchAgents/OmniMon.plist",
        "~/Library/Logs/com.omnimon.desktop",
        "~/Library/Preferences/com.omnimon.desktop.plist",
        "~/Library/Saved Application State/com.omnimon.desktop.savedState",
        "~/Library/WebKit/com.omnimon.desktop",
      ],
      rmdir:     "~/.config/omnimon"

  caveats <<~EOS
    OmniMon is now in your Applications folder.

    To open:  Cmd + Space → type "OmniMon"
    Or run:   open /Applications/OmniMon.app

    OmniMon also runs in your menu bar tray.

    If Gatekeeper blocks launch, keep quarantine protection in place and wait for a Developer ID-signed, notarized release.
  EOS
end
