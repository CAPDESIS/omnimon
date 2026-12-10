# Tracks the latest published GitHub release (v6.8.2 Universal DMG,
# 2026-11-30). Bump version and sha256 together, only from a published DMG.
cask "omnimon" do
  version "6.8.2"
  sha256 "e9df28b6e3b8f5810111d72133119b1c9571bb579f757b589ce171958fa10936"

  url "https://github.com/CAPDESIS/omnimon/releases/download/v#{version}/OmniMon-#{version}-macOS-Universal.dmg"
  name "OmniMon"
  desc "Cross-platform system monitor, process manager, and AI assistant"
  homepage "https://github.com/CAPDESIS/omnimon"

  depends_on macos: ">= :ventura"

  app "OmniMon.app"

  uninstall quit: "com.omnimon.desktop"

  zap trash: [
    "~/Library/Application Support/com.omnimon.desktop",
    "~/Library/Caches/com.omnimon.desktop",
    "~/Library/Preferences/com.omnimon.desktop.plist",
    "~/Library/Logs/com.omnimon.desktop",
    "~/Library/Saved Application State/com.omnimon.desktop.savedState",
    "~/Library/WebKit/com.omnimon.desktop",
    "~/Library/LaunchAgents/com.omnimon.memory-guard.plist",
    "~/.local/state/omnimon-memory-guard",
    "~/.config/macmon",
    "~/.local/share/macmon"
  ]

  caveats <<~EOS
    OmniMon is now in your Applications folder.

    To open:  ⌘ + Space → type "OmniMon"
    Or run:   open /Applications/OmniMon.app

    OmniMon also runs in your menu bar tray.
  EOS
end
