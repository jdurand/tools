# Makefile for redpill

.PHONY: build build-release build-debug clean install uninstall test doctor preview screensaver check format run help

build: build-release

build-release:
	@echo "Building redpill in release mode..."
	cargo build --release --bins
	@mkdir -p bin
	cp target/release/redpill bin/redpill.new
	mv -f bin/redpill.new bin/redpill
	ln -sf redpill bin/matrix-nap
	ln -sf redpill bin/powernap
	@echo "✓ Built: bin/redpill (matrix-nap and powernap links)"

build-debug:
	@echo "Building redpill in debug mode..."
	cargo build --bins
	@mkdir -p bin
	cp target/debug/redpill bin/redpill.new
	mv -f bin/redpill.new bin/redpill
	ln -sf redpill bin/matrix-nap
	ln -sf redpill bin/powernap
	@echo "✓ Built: bin/redpill (debug)"

clean:
	cargo clean
	rm -rf bin/

install:
	PREFIX="$${PREFIX:-$$HOME/.local/bin}" ./install.sh

uninstall:
	@echo "Removing redpill from $${PREFIX:-$$HOME/.local/bin}..."
	rm -f "$${PREFIX:-$$HOME/.local/bin}/redpill" \
	      "$${PREFIX:-$$HOME/.local/bin}/matrix-nap" \
	      "$${PREFIX:-$$HOME/.local/bin}/powernap"
	@echo "✓ Uninstalled"

test:
	cargo test

doctor: build-release
	./bin/redpill doctor

preview:
	./scripts/preview.sh

screensaver:
	./saver/build.sh

check:
	cargo fmt --check
	cargo clippy --all-targets -- -D warnings
	cargo clippy --manifest-path ../../lib/update/Cargo.toml --all-targets -- -D warnings

format:
	cargo fmt

run: build-release
	./bin/redpill

help:
	@echo "redpill Build System"
	@echo "===================="
	@echo ""
	@echo "Targets:"
	@echo "  build          - Build optimized release binary (default)"
	@echo "  build-debug    - Build debug binary"
	@echo "  clean          - Clean build artifacts"
	@echo "  install        - Install to ~/.local/bin (PREFIX override)"
	@echo "  uninstall      - Remove from ~/.local/bin (PREFIX override)"
	@echo "  test           - Run test suite"
	@echo "  doctor         - Run system compatibility diagnostics"
	@echo "  preview        - Record PTY screenshots and video (macOS)"
	@echo "  screensaver    - Build Redpill.saver macOS screen saver bundle"
	@echo "  check          - Run rustfmt --check and clippy"
	@echo "  format         - Format code with rustfmt"
	@echo "  run            - Build and run redpill"
	@echo "  help           - Show this help message"
