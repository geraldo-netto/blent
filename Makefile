.PHONY: all build build-usb-helper build-helper install clean run android edid status stop list dist setup-system publish release-metadata

VERSION = 1.2.3

CARGO = cargo
ifeq ($(origin CARGO_TARGET_DIR),command line)
override export CARGO_TARGET_DIR := $(value CARGO_TARGET_DIR)
else
export CARGO_TARGET_DIR := $(if $(value BLENT_RELEASE_TARGET),$(value BLENT_RELEASE_TARGET),$(value CURDIR)/target)
endif
ifneq ($(origin EVDI_OUTPUT),undefined)
override export EVDI_OUTPUT := $(value EVDI_OUTPUT)
endif
payload_field = $(shell sed -n 's/^$(1)=//p' packaging/linux-payload.conf)
evdi_output = $(if $(value EVDI_OUTPUT),$(value EVDI_OUTPUT),$(call payload_field,BLENT_DISPLAY_HELPER))
# T220: forward the parallel jobserver on real builds; keep -n/-q/-t inert.
# https://doc.rust-lang.org/rustc/jobserver.html
make_mode = $(firstword -$(MAKEFLAGS))
recursive_prefix = $(if $(or $(findstring n,$(make_mode)),$(findstring q,$(make_mode)),$(findstring t,$(make_mode))),,+)
# T291: direct MAKE expansion marks an entire conditional recursive, even -n/-t.
# Expand indirectly and explicitly share the jobserver only for real builds.
recursive_make = $(MAKE)
CC = gcc
ADB = adb
# Release bundles pin the same libevdi as the portable build. Override its path when needed.
LIBEVDI ?= $(shell $(CC) -print-file-name=$(call payload_field,BLENT_EVDI_LIBRARY))
BIN_DIR = $(value HOME)/.local/bin
# Keep literal user paths out of shell evaluation.
quote = '$(subst ','"'"',$(1))'

all: build

# Generic -O3 (no -march=native): release binaries must run on any x86-64 CPU
build-helper:
	$(recursive_prefix)$(recursive_make) -C host/evdi CC=$(call quote,$(CC)) OUTPUT=$(call quote,$(evdi_output))
	@echo "✓ EVDI helper built"

build-usb-helper:
	$(recursive_prefix)$(recursive_make) -C host/accessory CC=$(call quote,$(CC)) OUTPUT="$$(realpath -m -- "$$CARGO_TARGET_DIR/release/$(call payload_field,BLENT_USB_HELPER)")"

.PHONY: build-audio
build-audio build: build-helper build-usb-helper
	$(recursive_prefix)python3 packaging/appimage/rust_build.py $(call quote,$(CARGO))$(if $(filter build-audio,$@), --audio)
	@printf '✓ Binaries: %s/blent and blent-gui\n' "$$CARGO_TARGET_DIR/release"

# Pass the same target to the installer, including a Make command-line override.
.PHONY: install-audio
install-audio install: export BLENT_INSTALL_BIN_DIR = $(BIN_DIR)
install: build
install-audio: build-audio
install-audio install:
	BLENT_RELEASE_TARGET="$$CARGO_TARGET_DIR" bash scripts/install.sh $(if $(filter install-audio,$@),--with-audio )--user-install "$$BLENT_INSTALL_BIN_DIR"

# One-time system setup (needs sudo): pre-create an EVDI device at boot so
# the daemon never needs root, and load the required modules.
setup-system:
	sudo bash scripts/setup-system.sh packaging

run: build
	sudo sh scripts/setup-evdi.sh
	sudo modprobe -q uinput || true
	"$$CARGO_TARGET_DIR/release/blent" start

.PHONY: android-once android-install
android-once: android

android:
	cd android && ./gradlew assembleDebug $(if $(filter android-once,$(MAKECMDGOALS)),--no-daemon)
	@echo "✓ APK: android/app/build/outputs/apk/debug/app-debug.apk"

android-install: android
	$(ADB) install -r -g android/app/build/outputs/apk/debug/app-debug.apk
	@echo "✓ APK installed on device"

edid:
	mkdir -p edid
	cargo run --offline --locked -p blent-config --bin blent-edid -- 2960 1848 60 edid/s9ultra.bin
	@echo "✓ EDID generated: edid/s9ultra.bin"

list:
	"$$CARGO_TARGET_DIR/release/blent" list-displays

status:
	"$$CARGO_TARGET_DIR/release/blent" status

stop:
	"$$CARGO_TARGET_DIR/release/blent" stop

# Release tarball: prebuilt binaries + installer. Upload to GitHub releases
# together with the release APK (android/app/build/outputs/apk/release/).
# Publish a complete release: builds everything, refuses if any of the five
# files is missing, uploads to a draft, verifies digests, then publishes.
# Usage: GH_TOKEN=... make publish NOTES=path/to/notes.md
publish:
	./scripts/publish-release.sh $(call quote,$(value NOTES))

# Write VERSION and the release date into the website, llms.txt, sitemap and
# CITATION.cff. Usage: make release-metadata DATE=2026-09-15 (default: today)
release-metadata:
	./scripts/update-release-metadata.sh $(VERSION) $(or $(DATE),$(shell date +%F))

.PHONY: dist-selected dist-local dist-local-build

dist:
	$(recursive_prefix)bash scripts/release-lock.sh $(recursive_make) dist-selected

dist-selected:
	@# Portable binaries (built against Debian 12 glibc) when the build
	@# container exists; otherwise a local build, which only runs on
	@# distributions at least as new as this machine.
	@$(recursive_prefix)build_container="$${BLENT_BUILD_CONTAINER:-blent-build}"; \
	if distrobox list 2>/dev/null | grep -Fq " $$build_container "; then \
		./scripts/build-release.sh && ./packaging/build-packages.sh; \
	else \
		echo "!! no $$build_container container: building locally (NOT portable — see scripts/build-release.sh)"; \
		$(recursive_make) dist-local; \
	fi

dist-local:
	$(recursive_prefix)bash scripts/release-lock.sh $(recursive_make) dist-local-build

dist-local-build: build
	rm -rf dist/blent-$(VERSION)
	./scripts/stage-linux-bundle.sh "$$CARGO_TARGET_DIR/release" $(call quote,$(if $(filter /%,$(firstword $(evdi_output))),$(evdi_output),host/evdi/$(evdi_output))) $(call quote,$(LIBEVDI)) dist/blent-$(VERSION)
	./android/gradlew -p android assembleRelease -q
	python3 scripts/verify-release-apk.py android/app/build/outputs/apk/release/app-release.apk
	cp android/app/build/outputs/apk/release/app-release.apk dist/blent-$(VERSION)/blent.apk
	./scripts/archive-linux-bundle.sh dist/blent-$(VERSION)
	@echo "✓ Release: dist/blent-$(VERSION)-linux-x86_64.tar.gz"

clean:
	$(CARGO) clean --target-dir $(call quote,$(CURDIR)/target)
	rm -f host/evdi/$(call payload_field,BLENT_DISPLAY_HELPER)
	rm -rf host/evdi/.native host/accessory/.native
	rm -rf dist
	@echo "✓ Cleaned"
