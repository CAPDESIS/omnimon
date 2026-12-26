#!/bin/bash
# generate_release_notes.sh
# Generates release notes incorporating recent commits, NIST report status, and DevSecOps highlights.

OUTPUT_FILE="RELEASE_NOTES.md"
NIST_REPORT="nist-compliance-report.html"

# Ensure we're in a git repo
if ! git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    echo "Error: Not a git repository."
    exit 1
fi

echo "Generating Release Notes..."

# Get the latest tag, or default to the beginning if none exists
LATEST_TAG=$(git describe --tags --abbrev=0 2>/dev/null || git rev-list --max-parents=0 HEAD)
COMMITS=$(git log ${LATEST_TAG}..HEAD --pretty=format:"- %s (%h)")

cat <<EOF > "$OUTPUT_FILE"
# OmniMon Release Notes

## 🌟 Key Highlights

### 🛡️ Detection rules
The desktop AI assistant can propose security rules that match processes by destination IP, CIDR range, port or memory use, and you confirm them before they apply. The Rust engine checks them against captured connections and raises alerts, so they only work where packet capture does. Country rules only recognize a few built-in address ranges (36.0.0.0/8 and 39.0.0.0/8 as CN, 8.8.8.0/24 as US). Any other address matches no country, because the app does not load a full GeoIP database.

Packet capture by platform:
- macOS: libpcap, which needs permission to read the BPF devices (ChmodBPF or root).
- Linux: the app includes an eBPF (\`aya\`) loader, but no BPF object is bundled. Capture stays off unless you supply your own \`tcp_udp_sendmsg.bpf.o\` under \`/opt/omnimon\` and the process may load it.
- Windows: builds ship without packet capture.

### ☁️ CrabNebula Cloud upload
You can save a CrabNebula API key in the OS keyring and upload a security report from the CLI (\`cargo run -p cli -- auth login <key>\`, then \`cargo run -p cli -- cloud sync --report-path <file>\`), or turn on cloud sync in the desktop app (off by default). Uploads are encrypted with a key derived from that API key, which CrabNebula also receives, so CrabNebula can read them.

### 🔄 Updates
OmniMon does not update itself. Download new versions from [GitHub Releases](https://github.com/CAPDESIS/omnimon/releases).

### ⚡ Build profile
Release binaries are built with link-time optimization, one codegen unit, \`opt-level = "z"\` (optimize for size) and stripped symbols.

---

## 🔒 Dependency checks
The CI workflow runs \`cargo audit\` on the Rust lock file and \`bun audit\` on the frontend dependencies, on pull requests to \`main\`, on pushes to \`main\` and once a week. \`cargo audit\` fails on vulnerabilities and yanked crates; \`bun audit\` fails on high or critical advisories in production dependencies.
EOF

# A Grype report is only there if someone generated it locally
# (generate_nist_report.sh); no workflow does.
if [ -f "$NIST_REPORT" ]; then
    if grep -q "Critical Risk" "$NIST_REPORT"; then
        echo "**Local Grype report:** 🚨 Critical Risk Detected (Please review the generated NIST report)." >> "$OUTPUT_FILE"
    elif grep -q "Elevated Risk" "$NIST_REPORT"; then
        echo "**Local Grype report:** ⚠️ Elevated Risk Detected." >> "$OUTPUT_FILE"
    else
        echo "**Local Grype report:** ✅ Healthy (No Critical/High vulnerabilities detected)." >> "$OUTPUT_FILE"
    fi
fi

cat <<EOF >> "$OUTPUT_FILE"

---

## 📝 Recent Commits since last release

$COMMITS

## 📥 Artifacts
The release pipeline publishes a release only when the \`.dmg\`, \`.msi\`, \`.AppImage\`, \`.deb\` and \`.rpm\` files each have an Ed25519 signature, with SHA-256 checksums alongside. Those signatures are separate from Apple and Windows code signing: the installers are not signed with an Apple Developer ID, notarized or Authenticode signed.

The CLI and TUI are not part of the downloads: the DMG, Homebrew cask, MSI, AppImage, .deb and .rpm ship the desktop app only. To use them, build them from the v4 folder of the source code, for example \`cargo run -p cli -- doctor\` to check native driver health.
EOF

echo "Release notes successfully generated in $OUTPUT_FILE"
