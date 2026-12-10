.PHONY: dev build-all test-all setup

# Start the app in development mode
dev:
	@echo "Starting OmniMon in development mode..."
	export PATH="$$HOME/.cargo/bin:$$PATH" && cd apps/desktop && bun run tauri dev || cargo run --bin desktop

# Build all workspace binaries in release mode.
# The desktop app is built with the Tauri CLI: plain `cargo build` compiles it in
# dev mode (no embedded frontend, devUrl http://localhost:1420), which is not
# distributable. Everything else in the workspace is built with cargo.
build-all:
	@echo "Building workspace crates (release), excluding the desktop shell..."
	cargo build --workspace --release --exclude omnimon-desktop
	@echo "Building desktop app with embedded frontend (tauri build)..."
	export PATH="$$HOME/.cargo/bin:$$PATH" && cd apps/desktop && bun install --frozen-lockfile && bun run tauri build --no-bundle

# Run formatting, linting, and tests across the workspace
test-all:
	@echo "Checking formatting..."
	cargo fmt --check
	@echo "Running linter (clippy)..."
	cargo clippy --workspace --all-targets -- -D warnings
	@echo "Running tests..."
	cargo test --workspace -- --test-threads=1

# Run the setup script
setup:
	@./setup-dev.sh
