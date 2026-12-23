#!/usr/bin/env bash
# install-web.sh - Smart Multiplatform Web Installer for OmniMon v5
# Usage: curl -fsSL https://raw.githubusercontent.com/CAPDESIS/omnimon/main/scripts/install-web.sh | bash
set -euo pipefail

REPO="CAPDESIS/omnimon"
DRY_RUN=0
for arg in "$@"; do
    case "$arg" in
        --dry-run) DRY_RUN=1 ;;
        -h|--help)
            echo "Usage: install-web.sh [--dry-run]"
            echo "  --dry-run  Resolve the asset URL, download and verify its SHA256, but do not install."
            exit 0
            ;;
        *) printf 'Unknown argument: %s\n' "$arg" >&2; exit 2 ;;
    esac
done
API_URL="https://api.github.com/repos/${REPO}/releases/latest"

# --- Colors ---
C='\033[0;36m'
Y='\033[1;33m'
RED='\033[0;31m'
B='\033[1m'
D='\033[2m'
R='\033[0m'

info()  { printf '%b\n' "${C}${B}==> ${R}${B}$1${R}"; }
error() { printf '%b\n' "${RED}${B}Error:${R} $1" >&2; exit 1; }
warn()  { printf '%b\n' "${Y}${B}Warning:${R} $1"; }

info "OmniMon Smart Web Installer (Multiplatform)"
echo ""

OS="$(uname -s)"
ARCH="$(uname -m)"

info "Detected OS: $OS ($ARCH)"
info "Fetching latest v5 release info from GitHub API..."

release_json=$(curl -fsSL "$API_URL" 2>/dev/null) || error "Failed to fetch release info from GitHub API"

# Prefer jq (correct JSON parsing regardless of field order or escapes);
# fall back to grep when jq is absent or broken.
have_jq() { command -v jq >/dev/null 2>&1 && jq --version >/dev/null 2>&1; }

# Extract version tag
extract_tag_name() {
    if have_jq; then
        printf '%s' "$release_json" | jq -r '.tag_name // empty' 2>/dev/null | tr -d '\r'
    else
        printf '%s' "$release_json" | grep -o '"tag_name"[[:space:]]*:[[:space:]]*"[^"]*"' | head -1 | sed 's/.*"tag_name"[[:space:]]*:[[:space:]]*"//;s/"//'
    fi
}
tag_name=$(extract_tag_name) || tag_name=""
if [[ -z "$tag_name" ]]; then
    error "Could not parse release tag from GitHub API"
fi

version="${tag_name#v}"
printf '%b\n' "  ${D}Latest version: ${R}${B}${version}${R}"
echo ""

# Fallback migration check
if [[ -d "$HOME/.local/libexec/macmon" ]] && [[ "$OS" == "Darwin" ]]; then
    warn "Legacy OmniMon v3 detected. The new v5 is a standalone App/DMG."
    warn "You may want to run '~/.local/libexec/macmon/uninstall.sh' to clean up v3 daemons later."
    echo ""
fi

# Prints the first asset URL that ends in the extended regex $1. The match is
# anchored so "x.deb" never selects "x.deb.sig.json". No match prints nothing
# and the caller reports it.
get_asset_url() {
    if have_jq; then
        # Windows builds of jq end lines with CRLF.
        printf '%s' "$release_json" | jq -r '.assets[]?.browser_download_url' | tr -d '\r' | grep -E "(${1})\$" | head -1 || true
    else
        printf '%s' "$release_json" | grep -oE '"browser_download_url"[[:space:]]*:[[:space:]]*"[^"]*('"${1}"')"' | head -1 | sed 's/.*"browser_download_url"[[:space:]]*:[[:space:]]*"//;s/"//' || true
    fi
}

# Picks the macOS DMG for this machine: the Universal build runs on both
# architectures; otherwise fall back to a build named for the detected arch.
get_dmg_url() {
    local url
    url=$(get_asset_url "[^\"]*[Uu]niversal[^\"]*\.dmg")
    if [[ -z "$url" ]]; then
        case "$ARCH" in
            arm64|aarch64) url=$(get_asset_url "[^\"]*(aarch64|arm64|Apple-Silicon)[^\"]*\.dmg") ;;
            x86_64) url=$(get_asset_url "[^\"]*(x64|x86_64|Intel)[^\"]*\.dmg") ;;
        esac
    fi
    printf '%s' "$url"
}

# Downloads SHA256SUMS.txt from the release and verifies the given artifact
# against it. Fails closed: any missing piece (checksum file, entry, or
# checksum tool) aborts the install instead of running unverified binaries.
verify_artifact() {
    local file_path="$1"
    local asset_name="${file_path##*/}"
    local sums_url sums_file expected count actual

    sums_url=$(get_asset_url "SHA256SUMS\.txt")
    if [[ -z "$sums_url" ]]; then
        error "SHA256SUMS.txt not found in latest release. Refusing to install an unverified artifact."
    fi

    sums_file="${TMPDIR_INSTALL}/SHA256SUMS.txt"
    info "Downloading SHA256SUMS.txt to verify ${asset_name}..."
    curl -fsSL -o "$sums_file" "$sums_url" || error "Failed to download SHA256SUMS.txt. Refusing to install an unverified artifact."

    # Parse "<hash>  <name>" / "<hash> *<name>" lines in awk: the name is
    # everything after the first field, so names with spaces match (#152).
    # Rebuilding a sha256sum -c line from a parsed name breaks on spaces.
    expected=$(awk -v n="$asset_name" '
        {
            line = $0
            sub(/^\\/, "", line)
            sp = index(line, " ")
            if (sp == 0) next
            rest = substr(line, sp + 1)
            sub(/^[ \t]+/, "", rest)
            sub(/^\*/, "", rest)
            if (rest == n) print substr(line, 1, sp - 1)
        }' "$sums_file")
    # grep -c exits 1 on zero matches; without `|| true`, set -e would end the
    # script here before the message below.
    count=$(printf '%s\n' "$expected" | grep -c . || true)
    if [[ "$count" -ne 1 ]]; then
        error "Expected exactly one SHA256 entry for ${asset_name} in SHA256SUMS.txt (found ${count}). Refusing to install."
    fi

    expected=$(printf '%s' "$expected" | tr '[:upper:]' '[:lower:]')
    if [[ ! "$expected" =~ ^[0-9a-f]{64}$ ]]; then
        error "Malformed SHA256 entry for ${asset_name} in SHA256SUMS.txt. Refusing to install."
    fi

    info "Verifying SHA256 checksum of ${asset_name}..."
    if command -v sha256sum >/dev/null 2>&1; then
        actual=$(sha256sum "$file_path" | awk '{print $1}')
    elif command -v shasum >/dev/null 2>&1; then
        actual=$(shasum -a 256 "$file_path" | awk '{print $1}')
    else
        error "Neither sha256sum nor shasum is available. Refusing to install an unverified artifact."
    fi
    actual=$(printf '%s' "$actual" | tr '[:upper:]' '[:lower:]')
    if [[ "$actual" != "$expected" ]]; then
        error "SHA256 mismatch for ${asset_name} (expected ${expected}, got ${actual}). Aborting install."
    fi
    info "Checksum OK: ${asset_name}"
}

TMPDIR_INSTALL=$(mktemp -d "${TMPDIR:-/tmp}/omnimon-install.XXXXXXXXXX")
trap 'rm -rf "$TMPDIR_INSTALL"' EXIT

if [[ "$OS" == "Darwin" ]]; then
    info "macOS Environment. Looking for .dmg artifact..."
    asset_url=$(get_dmg_url)
    
    if [[ -z "$asset_url" ]]; then
        error "Could not find a .dmg for ${ARCH} in latest release. Visit: https://github.com/$REPO/releases"
    fi
    
    dmg_path="${TMPDIR_INSTALL}/${asset_url##*/}"
    info "Downloading $asset_url ..."
    curl -fSL -o "$dmg_path" "$asset_url" || error "Failed to download DMG"
    verify_artifact "$dmg_path"
    
    if [[ "$DRY_RUN" -eq 1 ]]; then info "Dry run: verified ${dmg_path##*/}; not mounting."; exit 0; fi
    info "Mounting DMG. Please drag OmniMon to your Applications folder."
    hdiutil attach "$dmg_path"

elif [[ "$OS" == "Linux" ]]; then
    info "Linux Environment. Looking for .deb or .rpm artifact..."
    asset_url=$(get_asset_url "\.deb")
    
    if [[ -z "$asset_url" ]]; then
        asset_url=$(get_asset_url "\.rpm")
        if [[ -z "$asset_url" ]]; then
            error "Could not find .deb or .rpm in latest release. Visit: https://github.com/$REPO/releases"
        fi
    fi

    if [[ "$asset_url" == *.rpm ]]; then
        rpm_path="${TMPDIR_INSTALL}/${asset_url##*/}"
        info "Downloading $asset_url ..."
        curl -fSL -o "$rpm_path" "$asset_url" || error "Failed to download RPM"
        verify_artifact "$rpm_path"
        if [[ "$DRY_RUN" -eq 1 ]]; then info "Dry run: verified ${rpm_path##*/}; not installing."; exit 0; fi
        info "Installing rpm package (requires sudo)..."
        sudo rpm -Uvh "$rpm_path"
        info "OmniMon installed successfully."
        exit 0
    fi

    deb_path="${TMPDIR_INSTALL}/${asset_url##*/}"
    info "Downloading $asset_url ..."
    curl -fSL -o "$deb_path" "$asset_url" || error "Failed to download DEB"
    verify_artifact "$deb_path"
    if [[ "$DRY_RUN" -eq 1 ]]; then info "Dry run: verified ${deb_path##*/}; not installing."; exit 0; fi
    
    info "Installing deb package (requires sudo)..."
    if ! sudo dpkg -i "$deb_path"; then
        # Missing dependencies: let apt fix them, then retry the local .deb,
        # which `apt-get -f` alone does not guarantee to install.
        sudo apt-get install -f -y --no-upgrade || error "apt-get could not resolve the missing dependencies. OmniMon was not installed."
        sudo dpkg -i "$deb_path" || error "dpkg could not install ${deb_path##*/}. OmniMon was not installed."
    fi
    info "OmniMon installed successfully."

elif [[ "$OS" == *"MINGW"* ]] || [[ "$OS" == *"CYGWIN"* ]] || [[ "$OS" == *"MSYS"* ]]; then
    info "Windows Environment. Looking for .msi artifact..."
    asset_url=$(get_asset_url "\.msi")
    
    if [[ -z "$asset_url" ]]; then
        error "Could not find .msi in latest release. Visit: https://github.com/$REPO/releases"
    fi
    
    exe_path="${TMPDIR_INSTALL}/${asset_url##*/}"
    info "Downloading $asset_url ..."
    curl -fSL -o "$exe_path" "$asset_url" || error "Failed to download EXE"
    verify_artifact "$exe_path"
    if [[ "$DRY_RUN" -eq 1 ]]; then info "Dry run: verified ${exe_path##*/}; not installing."; exit 0; fi
    
    info "Launching installer..."
    # Run msiexec in the foreground: the EXIT trap deletes the download, so a
    # detached installer would lose its file. MSYS2_ARG_CONV_EXCL stops Git
    # Bash and MSYS2 from rewriting /i into a drive path (Cygwin ignores it).
    MSYS2_ARG_CONV_EXCL='*' msiexec /i "$(cygpath -w "$exe_path")" \
        || error "msiexec ended with code $?. If it asked for a restart, OmniMon is installed; otherwise run the .msi from https://github.com/$REPO/releases"

else
    error "Operating System '$OS' is not automatically supported by this script. Download binaries from: https://github.com/$REPO/releases"
fi

echo ""
info "Transition to OmniMon v5 Complete!"
