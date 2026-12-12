export DATE    := $(shell date '+%F')
export COMMIT  := $(shell GIT_CONFIG_GLOBAL=/dev/null git rev-parse --short=8 HEAD)
export VERSION := latest
export DOCKER := $(shell command -v container || command -v docker || echo 'docker')
LABEL = @label() { \
	    if [ -t 1 ]; then \
	        printf '\n\033[38;5;57m─\033[38;5;93m─\033[38;5;129m─ \033[38;5;165m✦\033[0m'; \
	        printf ' \033[1;38;2;255;255;255m%s\033[0m ' "$${*}"; \
	        printf '\033[38;5;39m✦ \033[38;5;33m─\033[38;5;27m─\033[38;5;21m─\033[0m\n'; \
	    else \
	        printf '\n─── ✦ %s ✦ ───\n' "$${*}"; \
	    fi; \
}; label

define PKGBUILD
	$(LABEL) Packaging $(strip $2) '($(strip $3))'
	cp target/$(strip $1)/release/upstate bin/upstate
	zip -rq9 upstate-$(strip $2).zip README.md LICENSE install.sh bin/ etc/ man/ --exclude bin/upstate.sh
	rm bin/upstate
endef

all:
	$(LABEL) Makefile commands 🌈
	@grep -E -A 1 '^#' Makefile | awk 'BEGIN { RS = "--\n"; FS = "\n" }; { sub("#+ +", "", $$1); sub(":.*", "", $$2); printf " · make %-18s- %s\n", $$2, $$1}'
	$(LABEL) Release builds 🚀
	@echo ' · make VERSION=v1.0 build-cross'
	$(LABEL) Related commands 💡
	@echo ' · cargo update -v        - Update dependencies to latest version'
	@echo ' · rustup update --no-self-update'
	@echo '                          - Update Rust toolchain to latest version'

# Cleanup intermediary files
clean:
	$(LABEL) Cleaning build files
	rm -rf target upstate-*.zip

# Run debug version
run:
	$(LABEL) Running debug version
	cargo run

# Build local binary
build:
	$(LABEL) Building local binary
	awk 'FNR == 1 && NR > 1 { print "" } { print }' etc/upstate.toml.d/*.toml > etc/upstate.toml
	cargo build --release

# Build multi-architecture binaries
build-cross:
	$(LABEL) Building multi-architecture binaries
	$(DOCKER) build --pull -f cross-build/Dockerfile \
		--build-arg DATE=$(DATE) \
		--build-arg COMMIT=$(COMMIT) \
		--build-arg VERSION=$(VERSION) \
		-t upstate-cross-build .
	$(DOCKER) run --rm -v $(PWD):/workspace upstate-cross-build
	$(call PKGBUILD, arm-unknown-linux-gnueabihf,   linux-armv6-gnu,  Raspberry Pi 0/1)
	$(call PKGBUILD, armv7-unknown-linux-gnueabihf, linux-armv7-gnu,  Raspberry Pi 2/3)
	$(call PKGBUILD, aarch64-unknown-linux-gnu,     linux-arm64-gnu,  ARMv8/GNU libc)
	$(call PKGBUILD, aarch64-unknown-linux-musl,    linux-arm64-musl, ARMv8/musl)
	$(call PKGBUILD, x86_64-unknown-linux-gnu,      linux-amd64-gnu,  x86-64/GNU libc)
	$(call PKGBUILD, x86_64-unknown-linux-musl,     linux-amd64-musl, x86-64/musl)

# Build Docker image
build-docker:
	$(LABEL) Building Docker image
	$(DOCKER) build --pull . \
		--build-arg DATE=$(DATE) \
		--build-arg COMMIT=$(COMMIT) \
		--build-arg VERSION=$(VERSION)

build-docker-release:
	$(LABEL) Publishing Docker image
	docker buildx build --pull . \
		--build-arg DATE=$(DATE) \
		--build-arg COMMIT=$(COMMIT) \
		--build-arg VERSION=$(VERSION) \
		--platform linux/amd64,linux/arm64 \
		--tag ghcr.io/baraverkstad/upstate:$(VERSION) \
		--push

# Run code test suite
test:
	$(LABEL) Running code test suite
	cargo clippy --all-targets
	cargo fmt --check
	cargo test

test-fix:
	$(LABEL) Fixing code issues
	cargo clippy --fix --allow-dirty --allow-staged
	cargo fmt

# Check for outdated dependencies and toolchain
outdated:
	$(LABEL) Rust toolchain
	@echo "current: $$(rustc --version)"
	@echo "latest:  $$(curl -sf https://raw.githubusercontent.com/rust-lang/rust/master/RELEASES.md | head -1)"
	$(LABEL) Rust dependencies
	@cargo outdated
