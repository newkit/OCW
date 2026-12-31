# Open Cycling World – developer tasks (Linux).
# `make help` lists the targets.

# Use the rustup toolchain even if ~/.cargo/bin is not on PATH (Debian's
# system Rust is too old for Bevy 0.20).
export PATH := $(HOME)/.cargo/bin:$(PATH)
# On the build machines scripts/remote.sh sets OCW_CARGO_SHIM: its cargo
# (one build directory per feature set, spec §11.2) stays first.
ifneq ($(OCW_CARGO_SHIM),)
export PATH := $(OCW_CARGO_SHIM):$(PATH)
endif

CARGO ?= cargo
WASM_CRATES := -p ocw-core -p ocw-auth -p ocw-account-api -p ocw-sim -p ocw-protocol -p ocw-world -p ocw-voice -p ocw-sky -p ocw-weather -p ocw-devices -p ocw-worldstore -p ocw-audio -p ocw-edit -p ocw-map -p ocw-xr
# The browser app (spec §14 Phase 10): wasm-bindgen-cli must be the version
# of the wasm-bindgen crate in Cargo.lock.
WASM_BINDGEN_VERSION := $(shell awk '/^name = "wasm-bindgen"$$/ { getline; gsub(/version = |"/, ""); print; exit }' Cargo.lock)
WEB_PORT ?= 8080
# make web-serve's address: 127.0.0.1, or 0.0.0.0 for the LAN (no secure context there: see the README).
WEB_BIND ?= 127.0.0.1
# Voice chat (spec §7): the LiveKit SDK's bindings need clang >= 21. Per platform:
# Debian `make deps-llvm-debian`, Fedora clang + clang-devel + lld (`make deps-linux-fedora`),
# macOS working Command Line Tools (Apple clang; `make deps-macos` tests the headers),
# Windows LLVM (`make deps-windows`, LIBCLANG_PATH). scripts/find-clang.sh finds the
# compiler pair (clang++-NN >= 21 or clang++ >= 21; it also compiles <algorithm>).
# With one installed, `build` and `release` include the desktop's `voice` feature;
# without it they build as before. VOICE=0 turns it off, VOICE=1 insists on it.
VOICE ?= $(if $(shell scripts/find-clang.sh -q >/dev/null 2>&1 && echo y),1,0)
ifeq ($(VOICE),1)
VOICE_ENV := $(shell scripts/find-clang.sh)
VOICE_FEATURES := --features ocw-desktop/voice
endif
# Build: compiler, Bevy (audio, input, windowing), btleplug (D-Bus), GLib / GIO
# headers for the voice feature (webrtc-sys always needs them on Linux).
# Run/test: Vulkan driver + vulkaninfo, BlueZ, headless displays (Xvfb, weston),
# ffmpeg for videos, rsync/git for scripts/remote.sh. FUSE 2 (to run
# AppImages such as appimagetool) comes separately in deps-linux-debian:
# libfuse2t64 on Debian 13 / Ubuntu 24.04, libfuse2 before.
APT_PACKAGES := build-essential pkg-config curl git git-lfs rsync \
	libasound2-dev libudev-dev libwayland-dev libxkbcommon-dev libxkbcommon-x11-0 \
	libdbus-1-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
	mesa-vulkan-drivers vulkan-tools bluez \
	xvfb xauth weston ffmpeg libglib2.0-dev
# The same for Fedora / RHEL (dnf). ffmpeg is handled separately in
# deps-linux-fedora: Fedora's ffmpeg-free conflicts with RPM Fusion's ffmpeg.
DNF_PACKAGES := gcc gcc-c++ pkgconf-pkg-config curl git git-lfs rsync \
	alsa-lib-devel systemd-devel wayland-devel libxkbcommon-devel libxkbcommon-x11-devel \
	dbus-devel libX11-devel libXcursor-devel libXrandr-devel libXi-devel libxcb-devel \
	mesa-vulkan-drivers vulkan-tools bluez \
	xorg-x11-server-Xvfb xorg-x11-xauth weston fuse-libs glib2-devel \
	clang clang-devel lld
# The same for Arch / Manjaro (pacman); the Vulkan driver depends on the GPU
# (vulkan-radeon, vulkan-intel, nvidia-utils), mesa covers OpenGL.
PACMAN_PACKAGES := base-devel pkgconf curl git git-lfs rsync \
	alsa-lib systemd-libs wayland libxkbcommon libxkbcommon-x11 \
	dbus libx11 libxcursor libxrandr libxi libxcb \
	mesa vulkan-icd-loader vulkan-tools bluez bluez-utils \
	xorg-server-xvfb xorg-xauth weston ffmpeg fuse2 glib2
# VR (spec §14 Phase 11, 11D): the Khronos OpenXR loader and Monado, the
# open-source OpenXR runtime (BSL-1.0), whose simulated headset lets the VR
# tests run without hardware. Only for VR work and its tests; not part of
# `make deps`. Debian 13 names (marge, 2026-11-15: monado-service 25.0.0,
# libopenxr-loader1 1.1.47).
VR_APT_PACKAGES := libopenxr-loader1 libopenxr1-monado monado-service
VR_DNF_PACKAGES := openxr-libs monado
VR_PACMAN_PACKAGES := openxr monado
# The runtime manifest the loader picks when no other runtime is active.
MONADO_RUNTIME_JSON := /usr/share/openxr/1/openxr_monado.json
# Linux distribution family from /etc/os-release (ID, then ID_LIKE):
# debian (Debian, Ubuntu, Mint, …), fedora (Fedora, RHEL, Rocky, Alma, …),
# arch (Arch, Manjaro, EndeavourOS, …), or unknown.
OS_RELEASE_IDS := $(shell . /etc/os-release 2>/dev/null; echo $$ID $$ID_LIKE)
ifneq ($(filter debian ubuntu,$(OS_RELEASE_IDS)),)
  LINUX_FAMILY := debian
else ifneq ($(filter fedora rhel centos,$(OS_RELEASE_IDS)),)
  LINUX_FAMILY := fedora
else ifneq ($(filter arch archlinux manjaro,$(OS_RELEASE_IDS)),)
  LINUX_FAMILY := arch
else
  LINUX_FAMILY := unknown
endif
# Clang for the voice feature (LiveKit's webrtc-sys, spec §7) needs a newer
# version than Debian / Ubuntu ship (Debian 13: clang 19): installed from the
# LLVM project's apt repository (https://apt.llvm.org) by deps-llvm-debian.
LLVM_VERSION ?= 21
LLVM_APT_KEY_URL ?= https://apt.llvm.org/llvm-snapshot.gpg.key
LLVM_APT_KEYRING ?= /etc/apt/keyrings/apt.llvm.org.asc
LLVM_PACKAGES := clang-$(LLVM_VERSION) lld-$(LLVM_VERSION) libclang-$(LLVM_VERSION)-dev
# appimagetool for scripts/build-appimage.sh (user-level download, no sudo).
APPIMAGETOOL ?= $(HOME)/.local/bin/appimagetool
APPIMAGETOOL_URL ?= https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-$(shell uname -m).AppImage
SCREENSHOT ?= /tmp/ocw.jpg
SCREENSHOT_WAYLAND ?= /tmp/ocw-wayland.jpg
VIDEO ?= /tmp/ocw.mp4
HDR_SHOT_OUT ?= target/hdr-shot
VIDEO_WAYLAND ?= /tmp/ocw-wayland.mp4

.DEFAULT_GOAL := help
.PHONY: help test-colour test-colour-scripts test-look test-look-scripts test-web-update workshop-web workshop-web-serve workshop-web-preview test-workshop-web test-workshop-webkit test-workshop-phone-memory test-portrait test-web-start test-web-room-image test-web-trust test-web-routes test-web-gpx test-shared-library-route test-web-regions test-studio-planners version version-next version-bump test-release-version test-world-patches test-two-pass-scripts test-kiosk-macos test-merge-check check-nightly check-trace deps-strace release-latest release-check release-prepare release-publish dashboard-install dashboard-uninstall art-gather art-sheets art-render art-diary art-publish art-collect art-check test-art art-install-timer art-uninstall-timer art-timer-status deps deps-linux deps-linux-packages deps-linux-debian deps-llvm-debian deps-linux-fedora deps-linux-arch deps-linux-unknown deps-appimage deps-blender test-blender models-diff deps-windows deps-macos deps-rust deps-sccache deps-sccache-windows deps-windows-installer build release lint fmt fmt-check \ test-ride-phone-memory test-ride-phone-regions test-ride-phone-regions-long test-web-riders-memory test-web-workshop-forward
	clippy check run server materials materials-web deploy-test clean clean-test-output macos-app \
	test test-unit test-wasm test-web-build test-web test-web-echo test-web-xr web-xr web-preview-xr test-web-webgl2 test-web-gpu test-web-webkit test-web-light test-web-touch test-web-junction test-web-here test-web-look test-web-text-entry test-web-pointer test-web-first-screen test-web-log test-web-console test-web-vr-box test-web-bisect test-web-ios test-ride-phone-textures test-web-voice-hud deps-webkit test-web-world test-stream-http test-regions-http test-web-unicorn test-web-multiplayer test-net-profiles test-web-rejoin test-web-ant test-web-ble test-web-hr test-web-ble-emulation test-web-ble-real test-web-audio test-web-voice test-web-livekit test-voice-live test-relaunchkit test-voice-bundled test-host-voice test-voice-live test-kiosk test-kiosk-windows web web-serve web-worlds web-remote web-preview web-preview-site web-preview-worlds test-web-preview deps-web deps-browser deps-vr deps-vr-linux deps-vr-linux-debian deps-vr-linux-fedora deps-vr-linux-arch deps-vr-linux-unknown deps-vr-windows deps-vr-macos test-web-readme test-remote build-profile remote-gc remote-gc-branch janitor-plan windows-move-toolchain test-screenshot test-screenshot-wayland test-smoke test-video test-video-wayland \
	test-multiplayer test-multiplayer-local test-scenes test-scenes-list test-vr-monado test-vr-wivrn \
	test-hdr-shot fit-colour compare-looks test-perf test-perf-gpu test-perf-scripts bench-tick perf-baseline test-web-perf test-web-perf-webkit test-soak soak-timer-install soak-timer-uninstall \
	wasm screenshot screenshot-wayland smoke video video-wayland

help: ## Show this help
	@grep -E '^[a-z0-9-]+:.*## ' $(MAKEFILE_LIST) | \
		awk 'BEGIN {FS = ":.*## "}; {printf "  \033[36m%-23s\033[0m %s\n", $$1, $$2}'
	@echo "  Deprecated aliases (removed later): wasm, screenshot, screenshot-wayland, smoke, video, video-wayland"
	@echo "  -> test-wasm, test-screenshot, test-screenshot-wayland, test-smoke, test-video, test-video-wayland"

# Platform detection for `make deps` (Windows: GNU make from Git Bash/MSYS2).
ifeq ($(OS),Windows_NT)
  PLATFORM := windows
else ifeq ($(shell uname -s),Darwin)
  PLATFORM := macos
else
  PLATFORM := linux
endif

deps: deps-$(PLATFORM) ## Install everything for this platform (Linux, Windows or macOS)

deps-linux: deps-linux-packages deps-rust deps-nextest deps-appimage ## Linux: system packages (detects Debian/Ubuntu, Fedora, Arch; sudo) + Rust + cargo-nextest + appimagetool

deps-linux-packages: deps-linux-$(LINUX_FAMILY) ## Linux: only the system packages for this distribution (sudo)
	@echo "For GPU access without a desktop session (remote/benchmark machines): sudo usermod -aG render,video \$$USER"

deps-linux-debian: ## Linux: Debian / Ubuntu packages (apt), incl. clang from apt.llvm.org (deps-llvm-debian)
	sudo apt-get update
	sudo apt-get install -y $(APT_PACKAGES)
	sudo apt-get install -y libfuse2t64 || sudo apt-get install -y libfuse2
	$(MAKE) deps-llvm-debian

deps-llvm-debian: ## Linux: clang, lld, libclang (LLVM_VERSION, default 21) from the LLVM apt repository (Debian / Ubuntu; sudo)
	@set -e; . /etc/os-release; codename=$${VERSION_CODENAME:-}; \
	if [ -z "$$codename" ]; then echo "No VERSION_CODENAME in /etc/os-release" >&2; exit 1; fi; \
	if [ "$$codename" = sid ]; then path=unstable; suite=llvm-toolchain-$(LLVM_VERSION); \
	else path=$$codename; suite=llvm-toolchain-$$codename-$(LLVM_VERSION); fi; \
	if ! curl --proto '=https' --tlsv1.2 -fsSI "https://apt.llvm.org/$$path/dists/$$suite/Release" >/dev/null; then \
		echo "apt.llvm.org has no $$suite for $$codename: install clang >= $(LLVM_VERSION) by hand" >&2; exit 1; fi; \
	sudo install -d -m 0755 "$(dir $(LLVM_APT_KEYRING))"; \
	curl --proto '=https' --tlsv1.2 -fsSL "$(LLVM_APT_KEY_URL)" | sudo tee "$(LLVM_APT_KEYRING)" >/dev/null; \
	echo "deb [signed-by=$(LLVM_APT_KEYRING)] https://apt.llvm.org/$$path/ $$suite main" | \
		sudo tee /etc/apt/sources.list.d/llvm-$(LLVM_VERSION).list >/dev/null; \
	sudo apt-get update; \
	sudo apt-get install -y $(LLVM_PACKAGES); \
	clang-$(LLVM_VERSION) --version | head -n 1

deps-linux-fedora: ## Linux: Fedora / RHEL packages (dnf; unavailable ones are skipped)
	sudo dnf install -y --skip-unavailable $(DNF_PACKAGES)
	@# Any ffmpeg will do (videos): keep an installed one (e.g. RPM Fusion's,
	@# which conflicts with Fedora's ffmpeg-free), else prefer RPM Fusion's.
	@if command -v ffmpeg >/dev/null 2>&1; then echo "ffmpeg already installed: $$(command -v ffmpeg)"; \
	elif dnf repolist --enabled 2>/dev/null | grep -qi rpmfusion-free; then sudo dnf install -y ffmpeg; \
	else sudo dnf install -y ffmpeg-free; fi

deps-linux-arch: ## Linux: Arch / Manjaro packages (pacman; add your GPU's Vulkan driver)
	sudo pacman -S --needed --noconfirm $(PACMAN_PACKAGES)

deps-linux-unknown:
	@echo "Unknown Linux distribution (/etc/os-release ID / ID_LIKE). Run one of" >&2
	@echo "  make deps-linux-debian | deps-linux-fedora | deps-linux-arch" >&2
	@echo "or install the equivalents of these Debian packages by hand:" >&2
	@echo "  $(APT_PACKAGES)" >&2
	@exit 1

# Blender (spec 14 Phase 15, 15G Q4): the official release tarball, pinned by
# version and SHA-256 in scripts/deps-blender.sh (the one place), into
# ~/.local/opt/blender-X.Y.Z with ~/.local/bin/blender; for test-blender and
# the .blend sources on marge. A tool only: nothing of it is linked or shipped.
deps-blender: ## Linux x64: the pinned Blender LTS to ~/.local/opt/blender-X.Y.Z + ~/.local/bin/blender (SHA-256 checked, no sudo, idempotent; prints the version; spec 15G Q4)
	scripts/deps-blender.sh

deps-appimage: ## Linux: appimagetool to ~/.local/bin (no sudo; used by scripts/build-appimage.sh)
	@if [ -x "$(APPIMAGETOOL)" ]; then echo "appimagetool already installed: $(APPIMAGETOOL)"; exit 0; fi; \
	set -e; mkdir -p "$(dir $(APPIMAGETOOL))"; \
	echo "Downloading $(APPIMAGETOOL_URL)"; \
	curl --proto '=https' --tlsv1.2 -fsSL -o "$(APPIMAGETOOL).download" "$(APPIMAGETOOL_URL)"; \
	chmod +x "$(APPIMAGETOOL).download"; \
	if ! APPIMAGE_EXTRACT_AND_RUN=1 "$(APPIMAGETOOL).download" --version; then \
		echo "The downloaded appimagetool does not run: $(APPIMAGETOOL).download" >&2; exit 1; fi; \
	mv "$(APPIMAGETOOL).download" "$(APPIMAGETOOL)"; \
	echo "Installed $(APPIMAGETOOL)"

deps-vr: deps-vr-$(PLATFORM) ## VR (Phase 11): the OpenXR loader and a runtime for this platform (Linux: Monado; sudo)

deps-vr-linux: deps-vr-linux-$(LINUX_FAMILY) ## VR on Linux: OpenXR loader + Monado (its simulated headset runs the VR tests without hardware; sudo)
	@command -v monado-service >/dev/null 2>&1 || { echo "monado-service not found after the install" >&2; exit 1; }
	@if [ -f $(MONADO_RUNTIME_JSON) ]; then echo "Monado runtime: $(MONADO_RUNTIME_JSON)"; \
	else echo "No $(MONADO_RUNTIME_JSON): set XR_RUNTIME_JSON to Monado's openxr_monado.json" >&2; fi
	@echo "Active OpenXR runtime: $$(readlink -f /etc/xdg/openxr/1/active_runtime.json 2>/dev/null || echo 'none set (the loader then needs XR_RUNTIME_JSON)')"

deps-vr-linux-debian:
	sudo apt-get install -y $(VR_APT_PACKAGES)

deps-vr-linux-fedora:
	sudo dnf install -y --skip-unavailable $(VR_DNF_PACKAGES)

deps-vr-linux-arch:
	sudo pacman -S --needed --noconfirm $(VR_PACMAN_PACKAGES)

deps-vr-linux-unknown:
	@echo "Unknown Linux distribution: install the OpenXR loader and Monado by hand (Debian names: $(VR_APT_PACKAGES))" >&2
	@exit 1

# WiVRn (spec 14 Phase 11, the WiVRn row): PC VR from Linux to a Meta Quest
# over Wi-Fi or USB. The Flathub Flatpak for this user (no root; the server
# and the Quest app from the Meta Horizon store must be the same release –
# both follow WiVRn's releases, 26.11 on 2026-12-16; Fedora's own `wivrn`
# package lagged at 26.9). Never set as the active OpenXR runtime:
# scripts/vr-wivrn.sh picks it per run with XR_RUNTIME_JSON.
WIVRN_FLATPAK := io.github.wivrn.wivrn
deps-vr-wivrn: ## VR on Linux to a Meta Quest (Wi-Fi / USB): the WiVRn server from Flathub for this user (no root), then its status; scripts/vr-wivrn.sh run rides
	@command -v flatpak >/dev/null 2>&1 || { echo "flatpak is missing: sudo apt install flatpak (Debian) / sudo dnf install flatpak (Fedora)" >&2; exit 1; }
	flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
	@if flatpak info --user $(WIVRN_FLATPAK) >/dev/null 2>&1; then flatpak update --user -y --noninteractive $(WIVRN_FLATPAK); \
	else flatpak install --user -y --noninteractive flathub $(WIVRN_FLATPAK); fi
	@systemctl is-active --quiet avahi-daemon || echo "avahi-daemon is not running: the Quest finds the PC by mDNS (sudo systemctl enable --now avahi-daemon), or use USB" >&2
	@command -v adb >/dev/null 2>&1 || echo "adb is missing (only for the USB mode): sudo apt install adb (Debian) / sudo dnf install android-tools (Fedora)"
	scripts/vr-wivrn.sh status

deps-vr-windows: ## VR on Windows: prints what to install (the Meta Quest Link app is not on winget)
	@echo "Install the Meta Quest Link app (https://www.meta.com/help/quest/pcvr/) and set it as the active OpenXR runtime;"
	@echo "the OpenXR loader comes with it. SteamVR is the alternative runtime."

deps-vr-macos: ## VR on macOS: none (no OpenXR runtime for macOS, spec §14 Phase 11)
	@echo "No VR on macOS: there is no OpenXR runtime for it (spec §14 Phase 11)."

deps-windows: ## Windows: Git, VS Build Tools (C++), rustup via winget + Rust toolchain
	winget install --id Git.Git -e --accept-source-agreements --accept-package-agreements
	winget install --id Microsoft.VisualStudio.2022.BuildTools -e --accept-source-agreements --accept-package-agreements \
		--override "--quiet --wait --norestart --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
	winget install --id Rustlang.Rustup -e --accept-source-agreements --accept-package-agreements
	winget install --id LLVM.LLVM -e --accept-source-agreements --accept-package-agreements
	rustup show active-toolchain || rustup toolchain install
	@echo "Open a new terminal so PATH includes rustup, Git, LLVM and the MSVC tools."

deps-macos: ## macOS: Xcode Command Line Tools + ffmpeg (Homebrew; prints how to get it if missing) + Rust toolchain
	@xcode-select -p >/dev/null 2>&1 || { xcode-select --install; \
		echo "Finish the Command Line Tools installer, then run 'make deps-macos' again."; exit 1; }
	@ffmpeg=$$(command -v ffmpeg || ls /opt/homebrew/bin/ffmpeg /usr/local/bin/ffmpeg 2>/dev/null | head -n 1); \
		brew=$$(command -v brew || ls /opt/homebrew/bin/brew /usr/local/bin/brew 2>/dev/null | head -n 1); \
		if [ -n "$$ffmpeg" ]; then echo "ffmpeg found: $$ffmpeg"; \
		elif [ -n "$$brew" ]; then "$$brew" install ffmpeg || \
			echo "brew install ffmpeg failed (Homebrew owned by another user?): run it as the Homebrew admin user."; \
		else echo "Homebrew not found: skipping ffmpeg (only needed for video recording, key V)."; \
		echo "To record videos, install Homebrew (asks for an admin password), then ffmpeg:"; \
		echo '  /bin/bash -c "$$(curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh)"'; \
		echo '  brew install ffmpeg'; fi
	@echo '#include <algorithm>' | clang++ -x c++ -fsyntax-only - >/dev/null 2>&1 || { \
		echo "The Command Line Tools cannot compile C++ ('algorithm' file not found): the voice build needs them."; \
		echo "Fix (run yourself): sudo rm -rf /Library/Developer/CommandLineTools && xcode-select --install"; }
	$(MAKE) deps-rust
	$(MAKE) deps-nextest

deps-rust: ## Linux/macOS: rustup (if missing) + the pinned toolchain incl. wasm target
	@command -v rustup >/dev/null 2>&1 || \
		curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | \
		sh -s -- -y --no-modify-path --default-toolchain none
	rustup show active-toolchain || rustup toolchain install
	@echo "Toolchain ready. Add ~/.cargo/bin to PATH (e.g. '. \"\$$HOME/.cargo/env\"' in ~/.profile) to use cargo outside make."

# sccache (spec §11.2): a compiler cache on each build machine, shared by
# all its checkouts (every agent worktree has its own checkout and target/),
# so a new checkout takes the dependencies (Bevy, …) from the cache instead
# of compiling them. scripts/remote.sh uses it when ~/.local/bin/sccache
# exists (OCW_SCCACHE=0 turns it off). The release binary is pinned by
# version and SHA-256 (mozilla/sccache GitHub release, Apache-2.0).
SCCACHE_VERSION := 0.18.0
SCCACHE_BIN ?= $(HOME)/.local/bin/sccache
SCCACHE_SHA256_x86_64-unknown-linux-musl := 45f1447fbe231e3037bde351ef70677dd212216c8d62ae7ca409fecc4d6acc89
SCCACHE_SHA256_aarch64-apple-darwin := 308184519b646f5125289e8515b36f6ca65a13a041923994aebe702348674e8e
SCCACHE_SHA256_x86_64-pc-windows-msvc := 8965c74d5e8a225244f741e18ad2f3f504f48228dc1bac948fc22761a348363d

deps-sccache-windows: ## Windows build machine MACHINE (run from here): sccache $(SCCACHE_VERSION), MSVC build (pinned, SHA-256 checked) to %USERPROFILE%\.local\bin
	@[ -n "$(MACHINE)" ] || { echo "usage: make deps-sccache-windows MACHINE=<windows machine>" >&2; exit 2; }
	scripts/remote.sh $(MACHINE) run 'powershell -NoProfile -ExecutionPolicy Bypass -File scripts/install-sccache.ps1 -Version $(SCCACHE_VERSION) -Sha256 $(SCCACHE_SHA256_x86_64-pc-windows-msvc)'

deps-windows-installer: ## Windows build machine MACHINE (run from here): WiX 5.0.2 and a portable .NET SDK for the installer (scripts/install-wix.ps1: pinned, SHA-256 checked, no administrator; spec 11.7)
	@[ -n "$(MACHINE)" ] || { echo "usage: make deps-windows-installer MACHINE=<windows machine>" >&2; exit 2; }
	scripts/remote.sh $(MACHINE) run 'powershell -NoProfile -ExecutionPolicy Bypass -File scripts/install-wix.ps1'

deps-sccache: ## Linux x86_64 / macOS arm64: sccache $(SCCACHE_VERSION) (pinned, SHA-256 checked) to ~/.local/bin (no sudo; used by scripts/remote.sh)
	@set -e; case "$$(uname -s)-$$(uname -m)" in \
		Linux-x86_64) t=x86_64-unknown-linux-musl; sum=$(SCCACHE_SHA256_x86_64-unknown-linux-musl) ;; \
		Darwin-arm64) t=aarch64-apple-darwin; sum=$(SCCACHE_SHA256_aarch64-apple-darwin) ;; \
		*) echo "no pinned sccache build for $$(uname -sm)" >&2; exit 1 ;; esac; \
	if "$(SCCACHE_BIN)" --version 2>/dev/null | grep -qx "sccache $(SCCACHE_VERSION)"; then \
		echo "sccache $(SCCACHE_VERSION) already installed: $(SCCACHE_BIN)"; exit 0; fi; \
	tmp=$$(mktemp -d); trap 'rm -rf "$$tmp"' EXIT; name=sccache-v$(SCCACHE_VERSION)-$$t; \
	curl --proto '=https' --tlsv1.2 -fsSL -o "$$tmp/$$name.tar.gz" \
		"https://github.com/mozilla/sccache/releases/download/v$(SCCACHE_VERSION)/$$name.tar.gz"; \
	got=$$( (sha256sum "$$tmp/$$name.tar.gz" 2>/dev/null || shasum -a 256 "$$tmp/$$name.tar.gz") | cut -d' ' -f1); \
	[ "$$got" = "$$sum" ] || { echo "sccache download: SHA-256 $$got, expected $$sum" >&2; exit 1; }; \
	tar -xzf "$$tmp/$$name.tar.gz" -C "$$tmp"; \
	mkdir -p "$(dir $(SCCACHE_BIN))"; install -m 755 "$$tmp/$$name/sccache" "$(SCCACHE_BIN)"; \
	"$(SCCACHE_BIN)" --version

# cargo-nextest (spec 11.2 *Faster merges*): the test runner of
# scripts/merge-check.sh's test halves (one process per test, all of them in
# parallel; doctests still run with cargo test --doc). A dev tool installed
# with rustup's cargo; `make check` and `cargo test` do not need it, and
# merge-check.sh falls back to cargo test where it is missing.
deps-nextest: ## cargo-nextest for scripts/merge-check.sh (cargo install --locked, no sudo; skipped when installed)
	@if $(CARGO) nextest --version >/dev/null 2>&1; then $(CARGO) nextest --version; \
	else $(CARGO) install cargo-nextest --locked && $(CARGO) nextest --version; fi

build: ## Debug build of all crates and apps (with voice if clang-21 is installed)
	$(VOICE_ENV) $(CARGO) build --workspace $(VOICE_FEATURES)

release: ## Optimized build of ocw-desktop and ocw-server (with voice if clang-21 is installed)
	$(VOICE_ENV) $(CARGO) build --release -p ocw-desktop -p ocw-server $(VOICE_FEATURES)

# Tests are the test-* targets (spec §11.4): test-unit, test-wasm and
# test-kiosk need no display, GPU or other machine; test-screenshot*,
# test-smoke and test-video* run the desktop app headlessly (Linux);
# test-multiplayer uses the build machines of config/machines.toml.
test: test-unit ## All unit and integration tests (= test-unit; no hardware, network or GPU)

test-unit: ## Run all unit and integration tests (cargo test --workspace; and the browser app's WebXR module, feature webxr)
	$(CARGO) test --workspace
	$(CARGO) test -p ocw-web --features webxr --lib webxr
	scripts/test-world-patches.sh
	python3 scripts/test_two_pass.py
	python3 scripts/test_ocw_kiosk_macos.py
	python3 scripts/test_flash_detect.py
	python3 scripts/test_workshop_scene_check.py
	python3 scripts/test_hdr_shot.py
	python3 scripts/test_colour_grade.py
	python3 scripts/test_colour_fit.py
	python3 scripts/test_compare_looks.py
	python3 scripts/test_look_diff.py
	python3 scripts/test_earth_place.py
	python3 scripts/test_web_xr_start.py
	python3 scripts/test_web_junction.py
	python3 scripts/test_web_old_maps.py
	python3 scripts/test_web_light_rules.py
	python3 scripts/test_web_log_store.py
	python3 scripts/test_web_first_vertex.py
	python3 scripts/test_ocw_profile.py
	python3 scripts/test_ocw_monitor.py
	python3 scripts/test_windows_installer.py

fmt: ## Format all code
	$(CARGO) fmt --all

fmt-check: ## Check formatting
	$(CARGO) fmt --all -- --check

clippy: ## Lint; warnings are errors (as in CI)
	$(CARGO) clippy --workspace --all-targets -- -D warnings

lint: fmt-check clippy ## fmt-check + clippy

# Warnings are errors in the wasm builds of the check, as on GitHub (ci.yml's
# RUSTFLAGS "-D warnings"; spec 11.2): code only native code uses is unused
# there and no native check sees it. cargo's build.warnings, not RUSTFLAGS:
# that would replace .cargo/config.toml's +simd128 and rebuild everything.
test-wasm test-web-build: export CARGO_BUILD_WARNINGS := deny

test-wasm: ## Check that the core crates (and the server lib) build for wasm32-unknown-unknown (spec §3.5)
	$(CARGO) check $(WASM_CRATES) --target wasm32-unknown-unknown
	$(CARGO) check -p ocw-server --lib --target wasm32-unknown-unknown

test-web-build: ## Build the browser app for wasm32, the WebGPU, the WebGL 2 and the WebXR build (spec §14 Phase 10, B7; Phase 14 14I; CI: part of check), and the workshop app's WebGPU and WebGL 2 builds (spec 14 Phase 4, 4Q)
	$(CARGO) build -p ocw-web --target wasm32-unknown-unknown --features webgpu
	$(CARGO) build -p ocw-web --target wasm32-unknown-unknown --features webgl2
	$(CARGO) build -p ocw-web --target wasm32-unknown-unknown --features webgl2,webxr
	$(CARGO) build -p ocw-workshop --target wasm32-unknown-unknown --features webgpu
	$(CARGO) build -p ocw-workshop --target wasm32-unknown-unknown --features webgl2

deps-web: ## The browser app's tools: wasm-bindgen-cli matching Cargo.lock (cargo install, no sudo)
	@if [ "$$(wasm-bindgen --version 2>/dev/null)" = "wasm-bindgen $(WASM_BINDGEN_VERSION)" ]; then \
		echo "wasm-bindgen $(WASM_BINDGEN_VERSION) installed"; \
	else $(CARGO) install wasm-bindgen-cli --version $(WASM_BINDGEN_VERSION) --locked; fi

web: ## Build the browser app into target/web/ (the `web-release` profile; WEB_PROFILE=dev for a debug build)
	scripts/build-web.sh

web-xr: ## The browser app with its WebXR build too (spec §14 Phase 14, 14I W1): target/web/ with ocw_web_webxr.js (WebGL 2 + feature webxr, the page's ?xr=1)
	WEB_GPU="webgpu webgl2 webxr" scripts/build-web.sh

WORKSHOP_PORT ?= 8081
workshop-web: ## The workshop app (spec 14 Phase 4, 4Q: the workshop and dressing room on their own) into target/web-workshop/: its WebGPU and WebGL 2 builds, page and logo; sizes in sizes.txt (the `web-release` profile; WEB_PROFILE=dev for a debug build)
	WEB_APP=workshop scripts/build-web.sh

workshop-web-serve: ## Serve target/web-workshop/ on http://$(WEB_BIND):$(WORKSHOP_PORT)/ (WORKSHOP_PORT, WEB_BIND); fails without a build (make workshop-web)
	scripts/web-serve.py --port $(WORKSHOP_PORT) --bind $(WEB_BIND) --dir target/web-workshop

workshop-web-preview: ## The workshop app's public build into target/web-preview-workshop/ (fat LTO, wasm-opt -Oz); make web-preview-site publishes it under workshop/
	WEB_APP=workshop scripts/build-web.sh --preview

test-ride-phone-memory: web ## The full ride app's phone memory (spec 14 Phase 10, 10G *Phone memory budget*): headless WebKit as an iPhone (430 x 932 at 3, WebGL 2) on a short Hills ride - fails above 80 MB of GPU memory (the peak included) or 240 MB of wasm memory; pictures and samples into test-output/ride-memory/ (WebKit: a Debian machine, marge)
	scripts/test-ride-phone-memory.py --out test-output/ride-memory --check

test-ride-phone-regions: web ## The streamed worlds' memory on a phone (spec 14 Phase 10, 10G *Where a phone's memory goes*): the ride of test-ride-phone-memory on the streamed Liechtenstein, Black Forest and Tenerife maps, and a start in a dense village, a minute each - fails above 240 MB of wasm memory or 80 MB of graphics memory (the peak included) in one of them; pictures and samples into test-output/ride-memory/ (WebKit: a Debian machine, marge)
	scripts/test-ride-phone-memory.py --out test-output/ride-memory --seconds 60 --region liechtenstein --region blackforest --region blackforest-village --region tenerife --materials off --check

test-ride-phone-regions-long: web ## test-ride-phone-regions for 10 minutes in each region, a sample every 10 s (by hand: over half an hour)
	scripts/test-ride-phone-memory.py --out test-output/ride-memory --seconds 600 --every 10 --region liechtenstein --region blackforest --region blackforest-village --region tenerife --materials off --check

test-ride-phone-textures: ## The material library's memory on a phone (spec 4.6 *The browser's texture set*): the ride of test-ride-phone-memory on the streamed Liechtenstein, Black Forest and Tenerife maps, 3 minutes each - fails when the textures are not drawn, take more than 6 MB, or the ride passes the budget of test-ride-phone-regions with them (make materials-web web first)
	scripts/test-ride-phone-memory.py --out test-output/ride-memory --seconds 180 --region liechtenstein --region blackforest --region tenerife --check

test-web-riders-memory: web ## The browser ride's memory per other rider on a phone (spec 14 Phase 10, 10G *Other riders' memory*): headless WebKit as an iPhone 15 (390 x 844 at 3, WebGL 2, Low) with 0, 10, 20, 40 and again 0 in-page bots - fails above 0.6 MB of heap or 0.5 MB of GPU memory per rider at 40, more than 9 full avatars, or memory not given back when they left; samples into test-output/riders-memory/ (WebKit: a Debian machine, marge)
	scripts/test-web-riders-memory.py --out test-output/riders-memory --check

test-web-workshop-forward: ## The ride app's workshop deep link (open=workshop|mirror|dressing-room) goes to /ride/workshop/ with its query and #signin= fragment; a plain /ride/ stays (spec 4Q, D1 (a); the page only, no build needed)
	scripts/test-web-workshop-forward.py

test-workshop-web: workshop-web ## Headless Chromium (muted) on the workshop app, WebGPU and WebGL 2: starts into the workshop, the garage, the dressing room and the jersey designer; signed out a purchase and a kit change kept over a reload, signed in at the fake issuer (crates/ocw-test-issuer, loopback) a purchase and a kit change reaching the account; varied riders and bikes; screenshots into test-output/workshop-web/
	scripts/test-workshop-web.py --out test-output/workshop-web

test-workshop-webkit: workshop-web ## On an Apple silicon Mac, watch eight WebKit dressing-room runs for missing rider parts or floor (make deps-webkit, spec 14 Phase 10, 10G). Pictures and counts go to test-output/workshop-webkit/
	python3 scripts/test-workshop-webkit.py --out test-output/workshop-webkit

test-workshop-phone-memory: workshop-web ## The workshop app's phone memory (spec 14 Phase 4, 4Q *The phone's memory*): headless WebKit as an iPhone (430 x 932 at 3, WebGL 2) on the dressing-room path – fails above 60 MB of GPU memory (the peak included) or 150 MB of wasm memory, or on a WebGL 2 cluster warning; pictures and samples into test-output/workshop-memory/ (WebKit: a Debian machine, marge)
	scripts/diag-workshop-memory.py --devices iphone --check --out test-output/workshop-memory

web-serve: ## Serve target/web/ (and its worlds/, with range requests) on http://$(WEB_BIND):$(WEB_PORT)/ (COOP/COEP headers; WEB_PORT, WEB_BIND=0.0.0.0 for the LAN); fails without a build
	scripts/web-serve.py --port $(WEB_PORT) --bind $(WEB_BIND)

web-remote: ## Build the browser app on build machine MACHINE (make web; WORLDS=1: also make web-worlds) and fetch the page into target/web/ here (no cargo output, no private keys)
	@[ -n "$(MACHINE)" ] || { echo "usage: make web-remote MACHINE=<build machine> [WORLDS=1]" >&2; exit 2; }
	WORLDS=$(WORLDS) scripts/web-remote.sh $(MACHINE)

deps-browser: ## The browser tests' browser: pinned Chromium (scripts/browsers.json, SHA-256 checked) into ~/.cache/ocw/browsers/ (no sudo; Linux x64, macOS arm64, Windows x64)
	python3 scripts/web_browser.py fetch

PLAYWRIGHT_VENV ?= $(HOME)/.cache/ocw/playwright-venv
PLAYWRIGHT_VERSION ?= 1.65.2
IOS_MINUTES ?= 5
deps-webkit: ## Safari's engine for test-web-webkit: Playwright $(PLAYWRIGHT_VERSION) and its WebKit build in a venv ($(PLAYWRIGHT_VENV); no sudo; Linux needs WebKit's libraries, which Debian 13 has)
	python3 -m venv $(PLAYWRIGHT_VENV)
	$(PLAYWRIGHT_VENV)/bin/pip install -q playwright==$(PLAYWRIGHT_VERSION)
	$(PLAYWRIGHT_VENV)/bin/python -m playwright install webkit

# The pilot package (git-ignored data/): a branch checkout of scripts/remote.sh
# (REPO_PATH-BRANCH) finds it in the main checkout next to it.
WEB_WORLD_PKGS ?= $(firstword $(wildcard data/pilot/liechtenstein.ocwpkg ../OCW/data/pilot/liechtenstein.ocwpkg) data/pilot/liechtenstein.ocwpkg)
web-worlds: ## Publish world packages for the web dev server into target/web/worlds/, signed by a dev root in target/web-keys/ (WEB_WORLD_PKGS)
	scripts/publish-web-worlds.sh $(WEB_WORLD_PKGS)

web-preview: ## The public preview's build into target/web-preview/ (spec §14 Phase 10 B8a): fat LTO, wasm-opt -Oz (pinned binaryen), only the web preview's signing root trusted, no LiveKit
	scripts/build-web.sh --preview

web-preview-xr: ## The WebXR preview build into target/web-preview-xr/ (spec §14 Phase 14, 14I Q6 (a): published at /xr/ by web-preview-site): WebGL 2 + feature webxr, the preview's trust and size options
	WEB_GPU=webxr WEB_OUT=target/web-preview-xr scripts/build-web.sh --preview

web-preview-site: ## Assemble the preview's site into target/web-preview-site/ (config.json, credits.html, the signed worlds of target/web-preview-worlds/release/ or a downloaded web-preview-worlds release; PREVIEW_WORLDS); with target/web-preview-xr/ (make web-preview-xr) the WebXR build under xr/; with target/web-preview-workshop/ (make workshop-web-preview) the workshop app under workshop/
	scripts/web-preview-site.py --worlds $(PREVIEW_WORLDS) --max-mb $(PREVIEW_MAX_MB) --build-id "$(PREVIEW_BUILD_ID)" $(if $(wildcard target/web-preview-xr/ocw_web_webxr_bg.wasm),--xr-build target/web-preview-xr) $(if $(wildcard target/web-preview-workshop/ocw_workshop_bg.wasm),--workshop-build target/web-preview-workshop)

web-preview-worlds: ## On marge only (the preview's keys): sign the preview's worlds, publish them and upload them to the pre-release web-preview-worlds
	scripts/publish-preview-worlds.sh --upload

test-web-preview: ## Headless Chromium on the preview: the assembled site (PREVIEW_SITE, served as a public page) or the live one (PREVIEW_URL=https://newkit.github.io/OCW/); start page, Hills, Liechtenstein from the preview root, dev trust ignored, WebGL 2, credits
	scripts/test-web-preview.py $(if $(PREVIEW_URL),--url $(PREVIEW_URL),--site $(PREVIEW_SITE)) --out test-output/web-preview

ROOM_IMAGE_URL ?=
ROOM_IMAGE_ROOMS ?= auto
test-web-room-image: ## Does every room's ride show a picture? (spec 11.4; opt-in: it joins a real server) ROOM_IMAGE_URL=https://ocw-test.newk.it/ride/: each room of the site's start list (ROOM_IMAGE_ROOMS=auto, or a list; earth:LAT/LON[:ROUTE] rides the site's earth alone) in Chromium WebGL 2 / WebGPU and WebKit as the iPhone – the page's screenshot and the canvas read back judged blank or not 2, 10 and 20 s after the start cover went (at most 90 s), WebKit room joins skipped (no WebTransport), the main loop's gaps, console and failed requests; into test-output/web-room-image/
	@test -n "$(ROOM_IMAGE_URL)" || { echo "ROOM_IMAGE_URL=https://…/ride/ is needed (it joins that site's server)"; exit 2; }
	python3 scripts/test-web-room-image.py --url $(ROOM_IMAGE_URL) --rooms $(ROOM_IMAGE_ROOMS)

test-web: web ## Headless Chromium on WebGPU: load the web app, ride, screenshot into test-output/web/; then the echo test page with a fake microphone (test-web-echo)
	scripts/test-web.py --out test-output/web
	scripts/test-web-echo.py --out test-output/web-echo

test-web-echo: web ## The echo test page (spec 7.1.14) in headless Chromium with a fake microphone (a test file: speech-like bursts, one clipped): the microphone opens with the page, level in dBFS, peak hold, clip and speaking lamps, waveform, the threshold, record and play back, the server test without a server and with a simulated Echo bot (round trip), desktop and iPhone portrait; into test-output/web-echo/
	scripts/test-web-echo.py --out test-output/web-echo

# A published map for XR_STREAMED=1 (signed with the web preview's key).
XR_STREAMED ?=
XR_STREAMED_WORLD ?= https://ocw-files.newk.it/worlds/earth/root.json%2347.141,9.521
test-web-xr: $(if $(XR_STREAMED),web-preview-xr,web-xr) ## Headless Chromium with the Immersive Web Emulation Runtime (iwer, Quest 1 profile): Enter VR, a stereo frame of the test route, head tracking, the copy into a framebuffer, exit (14I W1); eyes and the emulated view into test-output/web-xr/; XR_STREAMED=1: the same on a published streamed map with the preview build (needs the internet; never part of check)
	scripts/test-web-xr.py --out test-output/web-xr$(if $(XR_STREAMED),-streamed --dir target/web-preview-xr --query 'world=$(XR_STREAMED_WORLD)&free=1&bots=0')

test-web-webgl2: web ## Headless Chromium without WebGPU: the page falls back to the WebGL 2 build (ride, menus, fps); then WebGPU High vs WebGL 2 Low, same view, and the Graphics page (B7); the GPU choice and the WebGPU fallback (test-web-gpu); into test-output/web/
	scripts/test-web.py --out test-output/web --gpu webgl2
	scripts/test-web-webgl2.py --out test-output/web
	scripts/test-web-gpu.py --out test-output/web

test-web-gpu: web ## Headless Chromium: the page's GPU choice (ocw-gpu.js rules), injected WebGPU failures fall back to WebGL 2 and draw, the remembered failure, gpu=webgpu, Safari on an iPhone takes WebGL 2 (B7, the iOS 26 report); into test-output/web/
	scripts/test-web-gpu.py --out test-output/web

test-web-light: web ## The light version of phones and tablets (spec 14 Phase 10, 10G; Playwright, make deps-webkit): the real page in WebKit (iPhone, iPad, Safari on a Mac) and Chromium (Android, Quest, touch laptops, Chrome, Firefox) by every way into a ride, pages the browser closed, the last card; then real rides of an iPhone and an Android phone with pictures; into test-output/web-light/
	scripts/test-web-light.py --out test-output/web-light

test-web-webkit: web ## WebKit (Safari's engine, Playwright; make deps-webkit): Safari 26 with WebGPU takes the WebGL 2 build – an iPhone 15's start page and ride (portrait and landscape: the safe areas, touch taps and a held side, the manifest, the wake lock; spec 3.2.3 TS4; the phone layout, the menu and hide buttons and the faster / slower zones, spec 3.2, 3.2.3), Safari on macOS with the desktop HUD unchanged; rides and draws (B7); a mid-size world (Liechtenstein, make web-worlds when its package is here) loaded as the reporting iPhone with the stages in the page log and the wasm memory under a bound, 20 s into the ride its mesh buffers under a bound (10G); into test-output/web/
	@if [ ! -f target/web/worlds/liechtenstein/latest ] && [ -f "$(WEB_WORLD_PKGS)" ]; then $(MAKE) web-worlds; fi
	scripts/test-web-webkit.py --out test-output/web

test-web-start: web ## The browser app's start (spec 14 Phase 10, 10G *Start cover*): headless Chromium rides the Hills – the start cover stays until the frames settle (at the latest 8 s after ready), the rider does not move before, a page that keeps stuttering opens at the max wait; frame-time traces into test-output/web-start/ (scripts/test-web-start.py --url URL for the page before, --chart BEFORE AFTER for the chart)
	scripts/test-web-start.py --out test-output/web-start

test-web-touch: web ## The on-screen touch controls (spec 3.2.3 *The on-screen controls*; Playwright, make deps-webkit): WebKit as an iPhone / iPad and Chromium as an Android phone / tablet (430 x 932, 932 x 430, 820 x 1180, 1180 x 820, touch emulation) ride the Hills on the virtual trainer – the menu button and the hide button (the eye), no stop / − / + buttons, a tap at the top of the screen is faster and at the bottom slower (held: the ramp; no step for drags, pinches, the notch), hidden controls are not drawn and still work (remembered over a reload), the menu by touch (Settings → Controls → Touch and unicorn mode, the ‹ › arrows, Back, a text field through the page's text bar), the page log's panel switches the zones off; screenshots and a screen video of the phone's touch session into test-output/web-touch/
	scripts/test-web-touch.py --out test-output/web-touch

test-web-junction: web ## The choice at a junction is never covered (spec 2.2.1), with the app (Playwright, make deps-webkit): WebKit and Chromium on phones 320 to 430 px wide, one turned, a tablet and a desktop window, 2 to 6 exits (`dev.junction`), every element of the page switched on: nothing but the canvas over the arrows, a tap on each arrow chooses it; the page alone is in `make test-unit`
	python3 scripts/test_web_junction.py --app target/web --shots test-output/web-junction

# A signed test map under target/web/worlds/ or WEB_PHONE_SITE (test files only).
WEB_PHONE_SITE ?=
test-web-here: export WEB_FEATURES = preview
test-web-here: web ## Where I am (spec 3.2.9; Playwright, make deps-webkit): the location button with a made-up location on a phone – off, searching, on, moving, off, another region in the same page, refused, no answer, no https, a location to 3 km, a place without a map, a ride with others (needs target/release/ocw-server) – and that no request, log line or stored value holds the location; screenshots into test-output/web-here/ (scripts/test-web-here.py --engine webkit for Safari's engine)
	python3 scripts/test-web-here.py --out test-output/web-here $(if $(WEB_PHONE_SITE),--site "$(WEB_PHONE_SITE)")

test-web-look: export WEB_FEATURES = preview
test-web-look: web ## Look around with the phone (spec 3.2.9; Playwright, make deps-webkit): an Android phone and an iPhone held in made-up directions – the sun must be in the picture where the phone points, in all four screen turns, tilted and overhead; a finger's correction, the permission refused, no compass, no sensors, half a turn in half a second – and no direction in a request, log line or stored value; screenshots into test-output/web-look/ (scripts/test-web-look.py --engine webkit for Safari's engine)
	python3 scripts/test-web-look.py --out test-output/web-look $(if $(WEB_PHONE_SITE),--site "$(WEB_PHONE_SITE)")

test-web-text-entry: web ## The menu's text fields on a phone (spec 3.2.1 *Text fields*; Playwright, make deps-webkit): WebKit as an iPhone in portrait (390 x 844) – a tap on Where to ride's search row focuses the page's input at once (the on-screen keyboard; a search keyboard), typed text reaches the field, a tap on Back leaves it, a place typed in place with the arrow keys (↑ ↓ turn the cursor letter, → next) and searched with Enter; screenshots into test-output/web-text-entry/
	scripts/test-web-text-entry.py --out test-output/web-text-entry

test-web-pointer: web ## The mouse at fractional pixel ratios (10G *Pixel ratio*; Playwright, make deps-webkit + `playwright install firefox` in its venv, xvfb-run): Firefox at 1.25 / 1.5 / 1.75 (layout.css.devPixelsPerPx) and Chromium at 1.25, Medium (uncapped) and Low (capped at 1x) – no "could not set cursor position", every menu row lit under the mouse, Settings and a value row's arrows by click, the camera turned by a drag and zoomed by the wheel, also while a page field has the keyboard focus; into test-output/web-pointer/
	xvfb-run -a -s "-screen 0 2560x1440x24" scripts/test-web-pointer.py --out test-output/web-pointer --engines firefox --ratios 1.25,1.5,1.75
	scripts/test-web-pointer.py --out test-output/web-pointer --engines chromium --ratios 1.25 --label chromium

test-web-console: web ## The console button in the ride's button row and the start page's "Open console" box (spec 14 Phase 10, 10G; Playwright, Chromium at 390 x 844 and 1280 x 800): the third button opens and closes the page's log panel, the box persists and opens a ride with the panel; the log's icon buttons in the row at 320 to 430 px, upright and sideways, both hands, HUD 75 to 150 %, each by touch; into test-output/web-console/
	scripts/test-web-console.py --out test-output/web-console

test-web-vr-box: web-xr ## The start page's "VR" box (spec 14 Phase 10, 10G; Phase 14, 14I; Playwright, Chromium at 1280 x 800 and 390 x 844): under "Open console", its links, remembered, disabled with its reason (no VR version on the site, no WebXR, no headset); a ride opened through it loads the WebXR build from xr/ or beside the page and enters VR in an emulated Quest 3; pictures into test-output/web-vr-box/
	scripts/test-web-vr-box.py --out test-output/web-vr-box

test-web-first-screen: web ## The calm first screen of a ride (spec 3.2 *Calm first screen*; Playwright, make deps-webkit): Chromium and WebKit, a first visit in windows of 1280 x 800 and 1920 x 1080 and on a phone upright and sideways – one short key line for a few seconds and every key on F1, the Devices box folded into its button (opened by a click, or by itself when a remembered trainer does not come back – on a phone and in a small window words at the button instead), the sound's hint over no number and no button from 320 x 568 to 2560 x 1440, "Show log" gone when a slow start ends in a ride and kept after an error, no build name in the loading title; into test-output/web-first-screen/
	scripts/test-web-first-screen.py --out test-output/web-first-screen

test-web-log: web ## The page log (spec 14 Phase 10, 10G *The page log*; Playwright, make deps-webkit): WebKit as an iPhone 15 and Chromium as an Android phone – ?log=1 shows the panel before the wasm with the environment header and every line (the page's, the app's Rust lines, uncaught errors, rejections), Copy, Download, the ring buffer, the load before after a reload (and after a load killed without pagehide), five taps on the version stamp, "Show log" on the too-old, blocked-wasm and no-GPU screens, the module's download broken once (aborted, half the bytes: progress, "trying again (2/3)", it rides) and always (Start failed with Try again); into test-output/web-log/
	scripts/test-web-log.py --out test-output/web-log

test-web-bisect: web ## The bisect switches and the early page log (spec 14 Phase 10, 10G *Bisecting a phone's crash*; Playwright, make deps-webkit): WebKit as the reporting iPhone (430 x 932 at 3) and Chromium as an Android phone ride the Hills on WebGL 2 at Low with each switch (nosee, noarrays, plain, noshadow, nomsaa, nosky, noegui, novoice, noaudio, pipelines=serial, frames=N, ios=safe): it draws, the log has the pipeline compiles, the first frames' times and the memory samples, each early line at once in sessionStorage, the switched-off shaders never compile, no LiveKit SDK for a solo ride, a killed load's last sign of life; into test-output/web-bisect/
	scripts/test-web-bisect.py --out test-output/web-bisect

test-web-voice-hud: web ## Headless Chromium, a desktop window and an iPhone 15 in portrait (without and with safe areas): the voice status panel (spec 7.1.13) in made-up states (`dev.voice_hud`) - hidden without voice, not in a call, mic off / on and speaking, others speaking, I hear nobody, failed, reconnecting; directly under the top-right lines with 1, 2, 3 lines and a notice, inside the safe area; display.voice_hud off / compact / full; into test-output/voice-hud/
	scripts/test-web-voice-hud.py --out test-output/voice-hud $(VOICE_HUD_ARGS)

test-web-ios: web ## WebKit iPhone 15 (Playwright; make deps-webkit): a long Hills ride (IOS_MINUTES, 5) with the page hidden and shown every minute, then the WebGL context lost while hidden (the app stops, the ride loads again once) and again (a message, no second reload) – the iPhone restarts of 2026-11-22 (spec 14 Phase 10 B7); memory every 5 s (wasm + all WebGL memory, render targets included) against the phone budget of v5.42 (test routes 200 MB, worlds 450 MB, peak and end of the ride); worlds: scripts/test-web-ios.py --world ID --route NAME --deaths; into test-output/web-ios/
	scripts/test-web-ios.py --out test-output/web-ios --minutes $(IOS_MINUTES)

PREVIEW_WORLDS ?= target/web-preview-worlds/release
# The build id the page log shows ("page build:", config.json "build"): the commit (OCW_BUILD_ID, which remote.sh and the deploy kit set where there is no .git; else scripts/build-id.sh; else "unknown") and the date. Override: PREVIEW_BUILD_ID=text (no "·").
PREVIEW_BUILD_ID ?= $(or $(OCW_BUILD_ID),$(shell scripts/build-id.sh),unknown) $(shell date +%F)
PREVIEW_SITE ?= target/web-preview-site
# The largest site for our own server (scripts/release-site.sh). GitHub Pages
# holds 1000 MB: its workflow leaves the texture set out.
PREVIEW_MAX_MB ?= 1300
PREVIEW_URL ?=
WEB_WORLD ?= liechtenstein
WEB_WORLD_ROUTE ?= vaduz-malbun
test-web-world: web web-worlds ## Headless Chromium: stream $(WEB_WORLD) from the dev server, ride $(WEB_WORLD_ROUTE), teleport, reload from the OPFS cache; screenshots into test-output/web/
	scripts/test-web.py --out test-output/web --world $(WEB_WORLD) --route $(WEB_WORLD_ROUTE) --seconds 15 --teleport 6 --time noon

test-web-regions: web ## Headless Chromium: World → Regions (spec 4.7.4 R-2) by keys – the dropdowns (Germany, Regierungsbezirk Freiburg, the district list, Landkreis Lörrach), the ready-made regions, a globe click outside the built areas, no downloads in the browser yet (R-4); screenshots into test-output/web-regions/
	scripts/test-web-regions.py --out test-output/web-regions

test-web-routes: web ## Headless Chromium: Navi -> Routes in the browser (spec 2.7 Q1 (a)): the package's and a local route library's routes (signed by a throwaway test key), a library route fetched, checked, kept and ridden with ?route=<library id>, again offline; screenshots into test-output/web/
	scripts/test-web-routes.py --out test-output/web --package $(firstword $(WEB_WORLD_PKGS))

test-web-gpx: web ## Headless Chromium: the browser's GPX import (spec 2.7 stage 3) on the signed test grid data/s3d/grid-q11/d7 (marge): Navi -> Routes -> Import GPX ..., the file chooser with a made-up GPX on its roads, the preview (blocks, report, map, name), ridden with ?route=gpx:KEY, listed after a reload; GPU=webgl2 for the WebGL 2 build; screenshots into test-output/DATE/gpx-import-web/
	scripts/test-web-gpx.py --gpu $(or $(GPU),webgpu)

test-shared-library-route: ## A shared ride on a route of a local route library (spec 2.7 Q2 (a)): ocw-server with a bot, the desktop host sends the matched edge list, everyone rides it; the host's picture into test-output/shared-library-route/ (PACKAGE=data/pilot/liechtenstein.ocwpkg)
	scripts/test-shared-library-route.sh $(or $(PACKAGE),data/pilot/liechtenstein.ocwpkg) test-output/shared-library-route

test-web-update: web ## Headless Chromium: a grid root that needs a newer app (min_app 999.1) shows "This world needs Open Cycling World 999.1 or newer – please update" on the loading screen (spec 4.7.5 E4a); screenshot into test-output/web/
	scripts/test-web-update.py --out test-output/web

test-web-trust: web ## Headless Chromium: a world signed by a throwaway user key opens the trust dialog (spec §4.7 User keys): fingerprint, Cancel focused, declined, trusted, remembered; screenshots into test-output/web/
	scripts/test-web-trust.py --out test-output/web --package $(firstword $(WEB_WORLD_PKGS))

test-web-unicorn: web web-worlds ## Headless Chromium: unicorn mode over $(WEB_WORLD) from $(WEB_WORLD_ROUTE)'s start (spec §14 Phase 13 G5): G, +, inspection, a pin, the menu row, landing; screenshots into test-output/web/
	scripts/test-web.py --out test-output/web --world $(WEB_WORLD) --route $(WEB_WORLD_ROUTE) --seconds 8 --no-reload --god --time noon

test-web-multiplayer: web ## Headless Chromium joins ocw-server over WebTransport with ocw-bot riders (QUIC + WebTransport), rides 30 s; screenshot, timing into test-output/web/
	$(CARGO) build --release -p ocw-server -p ocw-bot
	scripts/test-web-multiplayer.py --out test-output/web --seconds 30

test-net-profiles: web ## The multiplayer ride over ocw-bot relay with every network profile (bots, browser, desktop; spec 6.2.1 N12): the measured table into test-output/web/net-profiles-*.md
	$(CARGO) build --release -p ocw-server -p ocw-bot -p ocw-desktop
	scripts/test-net-profiles.py --out test-output/web --seconds 60

test-web-rejoin: web ## Headless Chromium (desktop and phone) rides on ocw-server, the server stops and comes back: "Reconnecting …" while riding on offline, then the page rejoins by itself (spec 6.2 *Rejoin*); screenshots into test-output/web-rejoin/
	$(CARGO) build --release -p ocw-server
	scripts/test-web-rejoin.py --out test-output/web-rejoin

test-web-ant: web ## ANT+ over WebUSB without hardware (spec 14 Phase 17 A5): headless Chromium with a fake navigator.usb speaking the simulated stick's bytes – Add an ANT+ stick, the key typed and kept in the page's storage only (no request carries it), the search finds a strap and a power meter, both ride, unplug / replug, reload; no WebUSB (#nousb); then WebKit (make deps-webkit): the row explains why; into test-output/web-ant/
	scripts/test-web-ant.py --out test-output/web-ant
	scripts/test-web-ant.py --out test-output/web-ant --engine webkit

.PHONY: test-web-ble-webkit
test-web-ble-webkit: web ## WebKit with a simulated Safari extension, strap and trainer (make deps-webkit)
	python3 scripts/test-web-ble-webkit.py --out test-output/web

test-web-ble: web ## Headless Chromium with a fake Web Bluetooth FTMS trainer + HR strap: connect by click, power from the device, SIM / ERG writes, drop + reconnect, reload, no-Bluetooth fallback; screenshots into test-output/web/
	scripts/test-web-ble.py --out test-output/web --mode fake

test-web-hr: web ## Headless Chromium, Settings -> Heart-rate sensor with a fake Web Bluetooth strap: Discover, the chooser by Enter, paired and kept, its heart rate over the trainer's, phone portrait, reload, forget, no Web Bluetooth (spec 3.4.2); screenshots into test-output/web/
	scripts/test-web-ble.py --out test-output/web --mode hr

test-web-ble-emulation: web ## Headless Chromium's own Web Bluetooth with a simulated KICKR (DevTools BluetoothEmulation + DeviceAccess): chooser, connect, discovery, Wahoo control writes
	scripts/test-web-ble.py --out test-output/web --mode emulation

BLE_DEVICE ?= KICKR
test-web-ble-real: web ## Headless Chromium rides the real trainer in range ($(BLE_DEVICE), marge's KICKR) over BlueZ: the chooser answered over DevTools, SIM, ERG
	scripts/test-web-ble.py --out test-output/web --mode real --device $(BLE_DEVICE) --seconds 20

BRIDGE_DEVICES ?=
BRIDGE_SECONDS ?= 120
test-bridge: web web-worlds ## The sensor bridge end to end (spec 14 Phase 10, 10D.2): the desktop shares its devices ($(BRIDGE_DEVICES): a devices file, e.g. marge's KICKR; default the virtual trainer), headless Chromium pairs by the code and rides $(WEB_WORLD_ROUTE) $(BRIDGE_SECONDS) s; latency, control, screenshots into test-output/bridge/
	scripts/test-bridge.py --out test-output/bridge --seconds $(BRIDGE_SECONDS) --world $(WEB_WORLD) --route $(WEB_WORLD_ROUTE) $(if $(BRIDGE_DEVICES),--devices-file $(BRIDGE_DEVICES))

test-stream-http: ## The streamed world over HTTP end to end (spec 4.7.4 S-2, 4.7.1 W1; on marge: the preview-signed worlds and key): a local files site with a signed catalogue, Keep for offline of a region, a ride online with the network cut mid-ride, the region ridden offline to its edge; screenshots (X11, Wayland), a video and logs into test-output/DAY/stream-http/
	scripts/test-stream-http.sh
test-regions-http: ## World → Download worlds over HTTP end to end (spec 4.7.4 R-2 on S-2; on marge: the preview-signed worlds and key): a local files site, the Regions page downloads a ready-made region from it, the kept chunks checked on disk, the world then ridden with its tiles from the kept region; screenshots (X11, Wayland) and logs into test-output/DAY/regions-http/
	scripts/test-regions-http.sh

test-portrait: ## The rider's portrait (spec 9.2.1 P1): three seeded looks rendered by ocw-portrait on lavapipe, each three times (the same pixels), against the golden images (≤ 2 % of the pixels off by > 8 levels); times and peak memory and the worker's hand-over against a fake accounts service (UPDATE=1: new golden images; marge, leela)
	CARGO="$(CARGO)" scripts/test-portrait.sh

test-web-audio: web ## Headless Chromium: the game sound locked until a click (autoplay rule), then the mixer's chunks scheduled through Web Audio with sound in them; a volume kept over a reload; screenshots into test-output/web/
	scripts/test-web-audio.py --out test-output/web --part audio

test-web-voice: web ## Headless Chromium joins ocw-server (voice tokens, Echo rider) over WebTransport with an ocw-bot; a fake LiveKit in the page: token, call, M / Shift+M, speakers, drop, rejoin, echo test on the fake microphone, reload
	$(CARGO) build --release -p ocw-server -p ocw-bot
	scripts/test-web-audio.py --out test-output/web --part voice

LIVEKIT_SERVER ?= livekit-server
test-web-livekit: web ## Three headless browser riders in a real `livekit-server --dev` room (the real livekit-client; skipped without the binary): join (muted, heard by no one), see and hear each other, mute, a block both ways (spec §7.1.7 Q9), range (a far rider not sent nor heard, refused) and Who hears me / Voice room (§7.1.7 Q6, Q8)
	$(CARGO) build --release -p ocw-server -p ocw-bot
	scripts/test-web-audio.py --out test-output/web --part livekit --livekit-server $(LIVEKIT_SERVER)

test-voice-livekit: ## The LiveKit Rust backend against its own livekit-server on free loopback ports: two riders and two desktop VoiceControllers see and hear each other, mute, leave; three controllers: a block holds both ways (§7.1.7 Q9), the game server's range and Who hears me hold (§7.1.7 Q6, Q8) (spec §7.1.8; skipped without the binary; needs clang-21 on Linux)
	CC=clang-21 CXX=clang++-21 OCW_LIVEKIT_SERVER=$(if $(filter livekit-server,$(LIVEKIT_SERVER)),,$(LIVEKIT_SERVER)) $(CARGO) test -p ocw-voice --features livekit --test livekit_two_participants --test backend_events -- --nocapture

test-voice-bundled: ## `ocw-server --listen` starts the bundled livekit-server by itself (secret only in its environment); two headless riders get grants and hear each other; three riders: a block holds both ways (§7.1.7 Q9); range and Who hears me over QUIC (§7.1.7 Q6, Q8); SIGKILL of the server ends it (spec §7.1, V1; skipped without the binary)
	scripts/test-voice-bundled.sh $(LIVEKIT_SERVER)

test-host-voice: ## Ride -> Host a ride (headless app) starts the bundled livekit-server through the shared launcher; two headless riders get grants and join the room; it ends with the app (spec §7.1, V2; skipped without the binary)
	scripts/test-host-voice.sh $(LIVEKIT_SERVER)

test-echo-server: ## The echo test page's Test via server (spec 7.1.14) against a real Echo bot: ocw-server --echo-bot with its bundled livekit-server, the desktop app (voice build, headless) alone on it with a made-up microphone in the call, the echo participant as the Echo bot; the returned level and the round trip measured, a screenshot (skipped without the binary; needs clang-21 on Linux); into test-output/echo-server/
	scripts/test-echo-server.sh $(LIVEKIT_SERVER)

test-voice-live: ## The desktop app (voice build, headless) joins an `ocw-server` with its bundled livekit-server as a rider: grant, room, microphone published, heard by the echo participant (spec §7.1.8; skipped without the binary; needs clang-21 on Linux)
	scripts/test-voice-live.sh $(LIVEKIT_SERVER)

test-web-readme: deps-browser ## The README's browser walkthrough in a fresh clone: deps-web, web, web-worlds, web-serve, every README URL in the pinned browser; screenshots + verdict into test-output/web/readme-<time>/ (README_FLAGS="--keep --reuse-target": quicker reruns)
	scripts/test-web-readme.py --out test-output/web $(README_FLAGS)

test-kiosk: ## Test the kiosk script with a fake app (no display or build needed)
	scripts/test-kiosk.sh

# The model files' tools (spec 14 Phase 15, 15D / 15F). MODELS limits the
# round trip to manifest patterns (MODELS="bikes/* wear/helmet-*").
MODELS ?=
test-blender: ## Blender round trip of every model file (spec 15F): Blender imports and re-exports it with the README's preset, `model import` takes it back, `model diff` must be empty; summary into test-output/blender-roundtrip/ (skipped without Blender: make deps-blender, on marge); also the deps-blender and models-diff script tests
	scripts/test-deps-blender.sh
	CARGO="$(CARGO)" scripts/test-models-diff.sh
	CARGO="$(CARGO)" scripts/blender-roundtrip.py $(if $(MODELS),--only $(MODELS))

BASE ?= main
models-diff: ## The structural diff (`ocw-assets model diff`) of the model files changed against BASE (default main; committed, uncommitted and new files, the manifest); MACHINE=marge: git here, the diff there (spec 15D)
	@if [ -n "$(MACHINE)" ]; then \
		set -e; d=target/models-diff; rm -rf $$d; \
		scripts/models-diff.sh --base $(BASE) --stage $$d/stage >/dev/null; \
		tar -cf $$d/stage.tar -C $$d/stage .; \
		scripts/remote.sh $(MACHINE) put $$d/stage.tar target/models-diff; \
		scripts/remote.sh $(MACHINE) run 'scripts/models-diff.sh --staged target/models-diff/stage.tar'; \
	else CARGO="$(CARGO)" scripts/models-diff.sh --base $(BASE); fi

test-kiosk-windows: ## The Windows VR kiosk script (scripts/ocw-kiosk.ps1): PowerShell parse check and its selftest on MACHINE (default Win11Builder; no app started)
	OCW_REMOTE_JOBS=2 scripts/remote.sh $(or $(MACHINE),Win11Builder) run '$$ProgressPreference = "SilentlyContinue"; Set-ExecutionPolicy -Scope Process Bypass -Force; foreach ($$f in "scripts\ocw-kiosk.ps1","scripts\win-gui-run.ps1","scripts\vr-soak.ps1") { $$e = $$null; [void][Management.Automation.Language.Parser]::ParseFile((Resolve-Path $$f), [ref]$$null, [ref]$$e); if ($$e) { $$e | ForEach-Object { "$$f : $$($$_.Extent.StartLineNumber): $$($$_.Message)" }; exit 1 } else { "parse ok: $$f" } }; & .\scripts\ocw-kiosk.ps1 selftest'

test-vr-monado: ## VR: `ocw-desktop --vr` (vr build) against Monado's simulated headset, headless (spec §14 Phase 11 X1; skipped while Monado and the OpenXR loader are not installed)
	scripts/test-vr-monado.sh

test-vr-wivrn: ## VR: WiVRn without a headset – scripts/vr-wivrn.sh's logic with stubs, then the server starts, answers on D-Bus, listens on 9757, is on mDNS, and the OpenXR loader loads it by XR_RUNTIME_JSON (that part skipped while WiVRn or the loader is missing)
	scripts/test-vr-wivrn-script.sh
	scripts/vr-wivrn.sh check

remote-gc: ## Build machines: dry run of the cleanup rules – stale checkouts' target/, old checkouts, leftovers, per class with reasons (GC=1 deletes; MACHINES="a b" limits; the janitor does it daily)
	GC=$(GC) scripts/remote-gc.sh $(MACHINES)

remote-gc-branch: ## Cleanup on merge: copy BRANCH's test-output/ to deb, then delete its whole checkout on every reachable build machine (dry run; GC=1 does it)
	@[ -n "$(BRANCH)" ] || { echo "usage: make remote-gc-branch BRANCH=<branch> [GC=1]" >&2; exit 2; }
	GC=$(GC) scripts/remote-gc.sh --branch $(BRANCH) $(MACHINES)

janitor-plan: ## Dry run of the dashboard's disk janitor on every reachable machine: what the routine pass and each disk threshold would delete
	python3 tools/build-dashboard/dashboard.py --janitor-plan --no-record

windows-move-toolchain: ## Windows MACHINE: dry run of moving CARGO_HOME, RUSTUP_HOME, sccache from C: to B:\toolchain (APPLY=1 moves)
	@[ -n "$(MACHINE)" ] || { echo "usage: make windows-move-toolchain MACHINE=<windows machine> [APPLY=1]" >&2; exit 2; }
	scripts/remote.sh $(MACHINE) run 'powershell -NoProfile -ExecutionPolicy Bypass -File scripts/windows-move-toolchain.ps1 $(if $(APPLY),-Apply)'

test-remote: ## Test remote.sh's build-slot order, tree snapshot and sync, the build-log parser and the web scripts (web-serve, web_browser, the README walkthrough's parser; no machine needed)
	scripts/test-remote.sh

# Build profile (spec §11.2): clean, no-op and incremental builds of the main
# cargo commands on MACHINE, with cargo's --timings reports, fetched into
# test-output/build-profile/. Takes about 45 min on marge (one build slot).
BUILD_PROFILE_LABEL ?= $(or $(MACHINE),marge)-$(shell date +%Y%m%d-%H%M)
build-profile: ## Profile clean/no-op/incremental builds on MACHINE (default marge) into test-output/build-profile/
	scripts/remote.sh $(or $(MACHINE),marge) run 'scripts/build-profile.sh --label $(BUILD_PROFILE_LABEL)'
	scripts/remote.sh $(or $(MACHINE),marge) fetch test-output/build-profile test-output

check: lint test-unit test-wasm test-web-build ## fmt, clippy, tests, wasm, web build (CI also runs the smoke tests)

merge-check: ## The full check split across the build machines in parallel, from the coordinator (scripts/merge-check.sh; MERGE=1 for a merge agent's check; spec 11.2)
	scripts/merge-check.sh $(if $(filter 1,$(MERGE)),--merge)

test-two-pass-scripts: ## Unit tests of the world build driver's helpers (scripts/two-pass/: the piece plan of every region config, the piece machines, the configs; spec 4.7 *One build driver*)
	python3 scripts/test_two_pass.py

test-kiosk-macos: ## Unit tests of the macOS kiosk (scripts/ocw-kiosk-macos.sh: the LaunchAgent's plist, the atomic build swap, the muted command line; spec 11.3)
	python3 scripts/test_ocw_kiosk_macos.py

test-merge-check: ## Unit tests of scripts/merge_check.py, check_fingerprints.py and check_trace.py, merge_queue.py (the test halves, the plan, the skip rule, the crate fingerprints, the traced run, the skip-bug alarm, the merge queue)
	python3 scripts/test_merge_check.py
	python3 scripts/test_find_clang.py
	python3 scripts/test_check_fingerprints.py
	python3 scripts/test_check_trace.py
	python3 scripts/test_sweep_target.py
	python3 scripts/test_build_trends.py
	python3 scripts/test_cargo_timing.py
	python3 scripts/test_spec_version.py
	python3 scripts/test_merge_queue.py
	python3 tools/build-dashboard/test_merge_queue_runner.py

# Stage 2 of "merge checks run only what changed" (spec 11.2 *Only what
# changed*): no timer – the coordinator starts them (nightly / weekly).
check-nightly: ## The nightly full run without skipping at origin/main (one Linux machine + the Mac's parts), with the skip-bug alarm (scripts/check-nightly.sh run; spec 11.2)
	scripts/check-nightly.sh run

check-trace: ## The traced weekly full test run at origin/main: fails on a file a crate's tests read that tools/checks/test-inputs.toml does not list (scripts/check-nightly.sh trace; spec 11.2)
	scripts/check-nightly.sh trace

deps-strace: ## Linux: strace for make check-trace (the system's, else the pinned release built into ~/.local, no sudo)
	scripts/deps-strace.sh

run: ## Start the desktop client (needs a display)
	$(CARGO) run -p ocw-desktop

server: ## Run the headless server for 10 s with 3 test riders
	$(CARGO) run -p ocw-server -- --bots 3 --seconds 10 --fast

.PHONY: test-profile-live test-monitor-live
test-monitor-live: ## Check continuous video, live telemetry and replay on loopback under Xvfb
	$(CARGO) build -p ocw-desktop -p ocw-server
	env -u WAYLAND_DISPLAY WGPU_BACKEND=vulkan WGPU_ADAPTER_NAME=llvmpipe \
		xvfb-run -a -s '-screen 0 960x540x24' python3 scripts/test_ocw_profile_live.py --video --seconds 120

test-profile-live: ## Attach to both native apps on loopback under Xvfb, then check the offline report
	$(CARGO) build -p ocw-desktop -p ocw-server
	env -u WAYLAND_DISPLAY WGPU_BACKEND=vulkan WGPU_ADAPTER_NAME=llvmpipe \
		xvfb-run -a -s '-screen 0 960x540x24' python3 scripts/test_ocw_profile_live.py

test-screenshot: ## Headless smoke test on X11 (Xvfb); writes $(SCREENSHOT)
	.claude/skills/run-ocw/drive.sh shot $(SCREENSHOT)

test-screenshot-wayland: ## Headless smoke test on Wayland (weston); writes $(SCREENSHOT_WAYLAND)
	.claude/skills/run-ocw/drive.sh shot-wayland $(SCREENSHOT_WAYLAND)

test-hdr-shot: ## The HDR capture (spec 11.4) on a GPU or software Vulkan: known radiance round-trips, capture and screenshot are the same frame, the offline emulator makes the screenshot from the capture (max 1/255), also through every tonemapper and grade of the fitter; writes $(HDR_SHOT_OUT)
	mkdir -p $(HDR_SHOT_OUT)
	python3 scripts/colour_fit.py test-table $(HDR_SHOT_OUT)/table.ktx2
	OCW_HDR_OUT=$(abspath $(HDR_SHOT_OUT)) OCW_HDR_TABLE=$(abspath $(HDR_SHOT_OUT))/table.ktx2 $(CARGO) test -p ocw-render --test hdr_shot_gpu --test colour_look_gpu --test sky_light_gpu -- --ignored --test-threads=1
	python3 scripts/hdr_shot.py compare $(HDR_SHOT_OUT)/synthetic.ocwhdr
	python3 scripts/hdr_shot.py compare-all --table BlenderFilmic=$(HDR_SHOT_OUT)/table.ktx2 $(HDR_SHOT_OUT)/chart-*.ocwhdr

test-smoke: test-screenshot test-screenshot-wayland test-relaunch ## Both desktop smoke tests (X11 and Wayland) and the relaunch test

test-relaunch: ## The desktop app stays in the foreground across its restarts (adapter retry, R): same process, exit code, Ctrl+C, no leftover (X11, Xvfb; spec 3.2 *Launch and restart*)
	scripts/test-relaunch.sh

test-video: ## Record a smooth 6 s test ride (X11, frame capture); writes $(VIDEO)
	.claude/skills/run-ocw/drive.sh video $(VIDEO)

test-video-wayland: ## Same on Wayland (weston); writes $(VIDEO_WAYLAND)
	.claude/skills/run-ocw/drive.sh video-wayland $(VIDEO_WAYLAND)

test-scenes: ## Render scripts/scenes.toml headlessly (Wayland) into test-output/scenes/ (ONLY=glob,..., WORLD=pkg, REMOTE=machine)
	scripts/render-scenes.sh $(if $(ONLY),--only '$(ONLY)') $(if $(WORLD),--world '$(WORLD)') $(if $(REMOTE),--remote $(REMOTE))

test-scenes-list: ## List the scenes of scripts/scenes.toml
	scripts/render-scenes.sh --list
# Frame-rate tests (spec 11.4.2 S6 / S7 / S9): the fixed scenes of
# scripts/perf-scenes.toml with the app's frame-time recorder, three runs
# and their median against tests/perf-baselines/ (warn only, 11.4.2 Q3).
# On a real GPU (marge, the Mac, Win11Builder) the absolute rules, on
# lavapipe the relative ones. PERF_ARGS passes more (--only valley, --runs 5).
PERF_MACHINE ?= $(or $(MACHINE),$(shell hostname -s))
test-perf: ## Frame-rate tests on the fixed scenes (spec 11.4.2 S6): 3 runs each with the frame-time recorder, the rules and the baselines (tests/perf-baselines/); into test-output/perf/DATE/; MACHINE=name, PERF_ARGS=...
	$(CARGO) build --release -p ocw-desktop
	scripts/test-perf.py --machine $(PERF_MACHINE) $(PERF_ARGS)

test-perf-gpu: ## What the GPU has left (spec 11.4.2 GPU pass times): each scene once for 45 s without the frame cap at 1080p and 1440p, the GPU's ms per pass; waits at most 2 min for a quiet machine, else marks the run; MACHINE=name, PERF_ARGS="--only town"
	$(CARGO) build --release -p ocw-desktop
	scripts/test-perf.py --machine $(PERF_MACHINE) --uncapped --size 1920x1080,2560x1440 --runs 1 --seconds 45 --max-wait 120 --beside-work --no-pictures $(PERF_ARGS)

test-colour: ## Colour reference test (spec 11.4.5): the shots the user graded rendered on a GPU machine and measured against the edits; into test-output/colour/RUN/; COLOUR_ARGS="--before DIR --only 'snow-*' --machine M"
	scripts/test-colour.sh $(COLOUR_ARGS)

compare-looks: ## The colour looks of scripts/colour-looks/ side by side in the game (spec 11.4.5): the graded shots and eight more places on a GPU build machine, the distance to the user's edits, the game against the emulator → test-output/looks/; LOOKS_ARGS="--looks today,tony --sets more"
	scripts/compare-looks.sh $(LOOKS_ARGS)

fit-colour: ## Fit the colour grade to the user's graded pictures (spec 11.4.5): captures the reference shots on a GPU build machine, fits, scores and draws the previews → test-output/colour-fit/; COLOUR_FIT_ARGS="--reuse RUN" fits again without new captures
	scripts/fit-colour.sh $(COLOUR_FIT_ARGS)

test-colour-scripts: ## Unit tests of the colour reference test (colour_grade.py; numpy and Pillow for the pixel tests)
	python3 scripts/test_colour_grade.py
	python3 scripts/test_colour_fit.py
	python3 scripts/test_compare_looks.py

# The look-regression suite (spec 11.4 *Look suite*, realism plan T3): the
# fixed shots of scripts/look-shots.toml rendered for two trees on one GPU
# machine and compared (SSIM, Delta E 2000, the picture statistics, the
# ride video's flashes); into test-output/look/RUN/. LOOK_ARGS passes more
# (--only 'bf-*', --x11, --machine leela, --no-video).
HEAD ?= HEAD
test-look: ## Look-regression suite (spec 11.4 *Look suite*): BASE=REF (default main) and HEAD=REF (default HEAD) rendered on a GPU machine, compared shot by shot (look_diff.py); into test-output/look/RUN/; LOOK_ARGS=...
	scripts/test-look.sh --base $(BASE) --head $(HEAD) $(LOOK_ARGS)

test-look-scripts: ## Unit tests of the look suite's scripts (look_diff.py, look_suite.py; numpy for the pixel tests)
	python3 scripts/test_look_diff.py
	python3 scripts/test_earth_place.py

test-perf-scripts: ## Unit tests of the frame-rate scripts (perf_baseline.py: medians, majority, bands, baselines)
	python3 scripts/test_perf_scripts.py
	python3 scripts/test_bench_summary.py
	cd scripts && python3 test_perf_ab.py

bench-tick: ## Tick, broadcast and client-view benches (realism plan T4b) on this machine: median / p95 µs at 50 / 200 / 500 riders into test-output/bench/DATE/ (compare: scripts/bench_summary.py compare BEFORE AFTER); BENCH_LABEL=name
	scripts/bench-tick.sh

perf-baseline: ## Write new baselines (spec 11.4.2 Q7: only when asked, commit them with the reason): MACHINE=name REASON="why" [PERF_ARGS="--only valley"]; 5 runs each
	@[ -n "$(REASON)" ] || { echo "REASON=\"why the baseline changes\" is needed" >&2; exit 2; }
	$(CARGO) build --release -p ocw-desktop
	scripts/test-perf.py --machine $(PERF_MACHINE) --runs 5 --write-baseline "$(REASON)" $(PERF_ARGS)

test-web-perf: web ## The browser's frame rate (spec 11.4.2 S7): Chromium on WebGPU and WebGL 2 rides the Hills, window.ocw.frames() and the page's rAF times, 3 runs, the baselines; the graph and a saved report; into test-output/perf/DATE/
	scripts/test-web-perf.py --machine $(PERF_MACHINE) $(PERF_ARGS)

test-web-perf-webkit: web ## The same in WebKit (Playwright, make deps-webkit; the Mac)
	scripts/test-web-perf.py --engine webkit --machine $(PERF_MACHINE) $(PERF_ARGS)

SOAK_MINUTES ?= 30
test-soak: ## The soak (spec 11.4.2 S9): SOAK_MINUTES (30 nightly, 60 before a release) through Tenerife with day / night, weather and a world switch; drift and memory rules, screenshots and a video; headless only (never a kiosk screen, Q8)
	$(CARGO) build --release -p ocw-desktop
	scripts/test-perf.py --soak --only soak --runs 1 --seconds $$(( $(SOAK_MINUTES) * 60 )) --machine $(PERF_MACHINE) $(PERF_ARGS)

soak-timer-install: ## Install and enable the nightly soak (03:00 on marge, from this coordinator; spec 11.4.2 Q4) as a systemd user timer – only when the user wants it
	mkdir -p $(HOME)/.config/systemd/user
	sed 's|@REPO@|$(CURDIR)|g' scripts/systemd/ocw-soak.service > $(HOME)/.config/systemd/user/ocw-soak.service
	cp scripts/systemd/ocw-soak.timer $(HOME)/.config/systemd/user/ocw-soak.timer
	systemctl --user daemon-reload
	systemctl --user enable --now ocw-soak.timer

soak-timer-uninstall: ## Remove the nightly soak's timer
	-systemctl --user disable --now ocw-soak.timer
	rm -f $(HOME)/.config/systemd/user/ocw-soak.service $(HOME)/.config/systemd/user/ocw-soak.timer
	systemctl --user daemon-reload

test-multiplayer: ## Server + kiosk on marge, ocw-bot riders on the other build machines over QUIC (spec §11.4.1)
	scripts/test-multiplayer.sh

MP_LOCAL := target/mp-local
test-multiplayer-local: ## ocw-server + 3 ocw-bot riders on this machine (loopback QUIC) and the verdict
	$(CARGO) build -p ocw-server -p ocw-bot
	@set -e; mkdir -p $(MP_LOCAL); rm -f $(MP_LOCAL)/*.log $(MP_LOCAL)/stats.json; \
	target/debug/ocw-server --listen 127.0.0.1:47899 --bots 1 --seconds 25 \
		--stats-file $(MP_LOCAL)/stats.json >$(MP_LOCAL)/server.log 2>&1 & server=$$!; \
	sleep 2; \
	target/debug/ocw-bot --server 127.0.0.1:47899 --insecure-dev --riders 3 --seconds 0 \
		>$(MP_LOCAL)/bot.log 2>&1 || true; \
	wait $$server; \
	target/debug/ocw-bot verdict --server-stats $(MP_LOCAL)/stats.json --processes 1 \
		--riders-per-process 3 $(MP_LOCAL)/bot.log

# Deprecated names of the test targets (kept for a while; not in `help`).
wasm screenshot screenshot-wayland smoke video video-wayland:
	@echo "make $@ is deprecated: use make test-$@" >&2
	@$(MAKE) --no-print-directory test-$@

materials: ## Fetch the material library (pinned CC0 textures → KTX2) into assets/materials/ (spec §4.6)
	scripts/fetch-materials.sh

materials-web: ## The browser app's texture set (ASTC, ETC2, BC) from the same pins into assets/materials-web/ (spec 4.6); make web and web-preview put it into the page
	scripts/fetch-materials.sh --web

deploy-test: ## Build on MACHINE (default marge) and deploy for its kiosk (scripts/ocw-kiosk.sh)
	scripts/deploy-test.sh $(or $(MACHINE),marge)

# macOS app bundle (spec §11.3).
macos-app: ## macOS: Open Cycling World.app + DMG + zip in target/macos (ad-hoc signed)
	scripts/build-macos-app.sh

clean: ## Remove build artefacts
	$(CARGO) clean

clean-test-output: ## Delete the archived screenshots and videos in test-output/
	rm -rf test-output

# Art project: the OCW Build Diary moved to its own repository on 2026-11-15,
# https://github.com/newkit/OCW-ART (a checkout next to this one, ../OCW-ART).
# The old targets only say where they went; art-uninstall-timer still works,
# to stop a collector timer that was installed from this checkout.
ART_MOVED = gather sheets render diary publish collect check install-timer timer-status
OCW_ART ?= $(abspath $(CURDIR)/../OCW-ART)
USER_UNITS = $(HOME)/.config/systemd/user

$(addprefix art-,$(ART_MOVED)) test-art:
	@t='$@'; t=$${t#art-}; [ "$$t" != test-art ] || t=test; \
	  echo "The art project moved to https://github.com/newkit/OCW-ART: run 'make $$t' in its checkout ($(OCW_ART))." >&2; exit 1

art-uninstall-timer: ## Art: stop and remove the art collector's systemd user timer (the collector lives in OCW-ART now)
	-systemctl --user disable --now ocw-art-collect.timer
	-systemctl --user stop ocw-art-collect.service
	rm -f $(USER_UNITS)/ocw-art-collect.service $(USER_UNITS)/ocw-art-collect.timer
	systemctl --user daemon-reload
	@echo "Removed. Install it from OCW-ART: make -C $(OCW_ART) install-timer"

dashboard-install: ## Install and start the build dashboard as a systemd user service (port 8765, starts at login) and the 15-minute timer that keeps its open questions current
	mkdir -p $(HOME)/.config/systemd/user
	sed 's|@REPO@|$(CURDIR)|g' tools/build-dashboard/ocw-build-dashboard.service > $(HOME)/.config/systemd/user/ocw-build-dashboard.service
	systemctl --user daemon-reload
	systemctl --user enable --now ocw-build-dashboard.service
	systemctl --user restart ocw-build-dashboard.service
	sed 's|@REPO@|$(CURDIR)|g' tools/build-dashboard/ocw-spec-questions.service > $(HOME)/.config/systemd/user/ocw-spec-questions.service
	cp tools/build-dashboard/ocw-spec-questions.timer $(HOME)/.config/systemd/user/ocw-spec-questions.timer
	systemctl --user daemon-reload
	systemctl --user enable --now ocw-spec-questions.timer
	@echo "Dashboard: http://localhost:8765/  (start at boot without login: sudo loginctl enable-linger $$USER)"

dashboard-uninstall: ## Stop and remove the build dashboard user service
	-systemctl --user disable --now ocw-build-dashboard.service
	-systemctl --user disable --now ocw-spec-questions.timer
	rm -f $(HOME)/.config/systemd/user/ocw-build-dashboard.service $(HOME)/.config/systemd/user/ocw-spec-questions.service $(HOME)/.config/systemd/user/ocw-spec-questions.timer
	systemctl --user daemon-reload

# --- Versions and GitHub releases (spec §11.3) ------------------------------
# Every GitHub release increments the patch version (0.2.0 -> 0.2.1,
# spec §11.3 v2.49): `make release-prepare`
# bumps [workspace.package] version in Cargo.toml (inherited by every crate)
# and the workspace crates in Cargo.lock, commits "Release X.Y.Z" and pushes;
# build the release binaries from that commit; `make release-publish` tags
# vX.Y.Z and creates the GitHub release. VERSION_ROOT points the version
# targets at another checkout (tests). Release tags: vX.Y.Z. A test build of
# a branch, like the realism branch's of 2026-12-26, is X.Y.Z-realism.N
# (PART=realism counts N up), above main's numbers; it is never the latest
# release and main's next number ignores it.
VERSION_ROOT ?= $(CURDIR)
PART ?= patch
GH_REPO ?= newkit/OCW
version_of = sed -n '/^\[workspace\.package\]/,/^\[/s/^version *= *"\([0-9.]*\(-[a-z]*\.[0-9]*\)\{0,1\}\)".*/\1/p' $(1)/Cargo.toml | head -1
# Highest X.Y.Z of the GitHub release tags; tags with a suffix (vX.Y.Z-realism.N) do not count.
latest_release = gh release list -R $(GH_REPO) --limit 200 --json tagName -q '.[].tagName' 2>/dev/null | sed -n 's/^v\([0-9]*\.[0-9]*\.[0-9]*\)$$/\1/p' | sort -t. -k1,1n -k2,2n -k3,3n | tail -1
# Shell function n A B: is A a higher X.Y.Z than B?
newer = n() { [ "$$1" != "$$2" ] && [ "$$(printf '%s\n%s\n' "$$1" "$$2" | sort -t. -k1,1n -k2,2n -k3,3n | tail -1)" = "$$1" ]; }

version: ## Print the workspace version
	@$(call version_of,$(VERSION_ROOT))

release-latest: ## Print the latest GitHub release's X.Y.Z (test builds X.Y.Z-realism.N do not count)
	@$(latest_release)

version-next: ## Print the version after a bump (PART=patch|minor|major, default patch; realism: X.Y.Z-realism.N)
	@full=$$($(call version_of,$(VERSION_ROOT))); cur=$${full%%-*}; a=$${cur%%.*}; r=$${cur#*.}; b=$${r%%.*}; c=$${r#*.}; \
	case "$(PART)" in major) echo "$$((a+1)).0.0";; minor) echo "$$a.$$((b+1)).0";; patch) echo "$$a.$$b.$$((c+1))";; \
	realism) case "$$full" in *-realism.*) echo "$$cur-realism.$$(($${full##*.}+1))";; *) echo "$$a.$$((b+1)).0-realism.1";; esac;; \
	*) echo "PART: major|minor|patch|realism" >&2; exit 2;; esac

version-bump: ## Bump the workspace version in Cargo.toml and Cargo.lock (PART=patch|minor|major|realism, default patch)
	@set -e; root='$(VERSION_ROOT)'; cur=$$($(call version_of,$$root)); \
	nv=$$($(MAKE) -s --no-print-directory version-next VERSION_ROOT="$$root" PART=$(PART)); \
	members=$$(for m in $$(find "$$root/apps" "$$root/crates" "$$root/services" "$$root/tools" -name Cargo.toml -not -path '*/target/*' 2>/dev/null); do \
	  if grep -q '^version\.workspace *= *true' "$$m"; then sed -n 's/^name *= *"\([^"]*\)".*/\1/p' "$$m" | head -1; fi; done); \
	awk -v cur="$$cur" -v nv="$$nv" '/^\[/ { sec = $$0 } sec == "[workspace.package]" && $$0 ~ "^version *= *\"" cur "\"" { sub(cur, nv) } { print }' \
	  "$$root/Cargo.toml" > "$$root/Cargo.toml.tmp" && mv "$$root/Cargo.toml.tmp" "$$root/Cargo.toml"; \
	if [ -f "$$root/Cargo.lock" ]; then \
	  awk -v cur="$$cur" -v nv="$$nv" -v list="$$members" 'BEGIN { n = split(list, a, "\n"); for (i = 1; i <= n; i++) ws[a[i]] = 1 } \
	    /^name = "/ { name = $$0; sub(/^name = "/, "", name); sub(/".*/, "", name) } \
	    /^version = "/ && (name in ws) && $$0 == "version = \"" cur "\"" { $$0 = "version = \"" nv "\"" } { print }' \
	    "$$root/Cargo.lock" > "$$root/Cargo.lock.tmp" && mv "$$root/Cargo.lock.tmp" "$$root/Cargo.lock"; \
	fi; \
	[ "$$($(call version_of,$$root))" = "$$nv" ] || { echo "version bump failed" >&2; exit 1; }; echo "$$nv"

test-release-version: ## Test the version bump of GitHub releases on a copy of the manifests
	scripts/test-release-version.sh

test-world-patches: ## Test which world patches the build scripts take (worlds/<region>/patches/, spec 16H Q10; no build)
	scripts/test-world-patches.sh

test-studio-planners: ## OCW Studio's planners against our own BRouter (spec 16H Q22 (a); on marge): segments built from our OSM extract and SRTM tiles (cached), the server only during the test, a planned Vaduz - Malbun checked against the Liechtenstein package (settings: config/brouter-test.example.conf)
	scripts/brouter-test-server.sh run env OCW_BROUTER_LIVE=1 $(CARGO) test -p ocw-studio -- brouter --nocapture

release-check: ## Show the version, the latest GitHub release and the next release version
	@cur=$$($(call version_of,.)); last=$$($(latest_release)); $(newer); \
	echo "Cargo.toml version: $$cur"; echo "latest release:     $${last:-none}"; \
	if [ -n "$$last" ] && ! n "$$cur" "$$last"; then echo "next release:       $$($(MAKE) -s --no-print-directory version-next) (make release-prepare)"; \
	else echo "next release:       $$cur (prepared: build it, then make release-publish DIR=... NOTES=...)"; fi

release-prepare: ## Bump the patch version for the next GitHub release, commit "Release X.Y.Z" and push (then build from that commit)
	@set -e; [ "$$(git rev-parse --abbrev-ref HEAD)" = main ] || { echo "not on main" >&2; exit 1; }; \
	[ -z "$$(git status --porcelain --untracked-files=no)" ] || { echo "uncommitted changes" >&2; exit 1; }; \
	git fetch -q origin main; [ "$$(git rev-parse HEAD)" = "$$(git rev-parse origin/main)" ] || { echo "main is not origin/main" >&2; exit 1; }; \
	cur=$$($(call version_of,.)); last=$$($(latest_release)); $(newer); \
	if [ -n "$$last" ] && n "$$cur" "$$last"; then echo "version $$cur is already above the latest release $$last"; \
	else nv=$$($(MAKE) -s --no-print-directory version-bump PART=patch); git add Cargo.toml Cargo.lock; \
	  git commit -q -m "Release $$nv" -m "Bumps the workspace version for the GitHub release v$$nv (every release increments the patch version, spec §11.3)."; \
	  git push -q origin main; cur=$$nv; fi; \
	echo "version: $$cur"; echo "commit:  $$(git rev-parse --short HEAD)  (build the release binaries from this commit)"

release-publish: ## Tag vX.Y.Z, create the GitHub release (pre-release), move the tag `latest` to it and point the README's latest-release link at it: make release-publish DIR=assets NOTES=notes.md
	@set -e; [ -d "$(DIR)" ] && [ -f "$(NOTES)" ] || { echo "usage: make release-publish DIR=... NOTES=..." >&2; exit 2; }; \
	cur=$$($(call version_of,.)); case "$$cur" in *-*) echo "$$cur is a test build: tag it and create its pre-release by hand, latest and the README stay (spec 11.3)" >&2; exit 1;; esac; last=$$($(latest_release)); $(newer); \
	if [ -n "$$last" ] && ! n "$$cur" "$$last"; then echo "version $$cur is not above the latest release $$last: make release-prepare first" >&2; exit 1; fi; \
	tag="v$$cur"; commit=$$(git rev-parse HEAD); \
	if git rev-parse -q --verify "refs/tags/$$tag" >/dev/null; then commit=$$(git rev-list -n1 "$$tag"); \
	else git tag -a "$$tag" -m "Open Cycling World $$cur" "$$commit"; git push -q origin "$$tag"; fi; \
	(cd "$(DIR)" && sha256sum -- $$(ls | grep -v '^SHA256SUMS$$') > SHA256SUMS); \
	gh release create "$$tag" -R $(GH_REPO) --target "$$commit" --prerelease --title "Open Cycling World $$cur (development build)" --notes-file "$(NOTES)" "$(DIR)"/*; \
	git tag -f latest "$$commit" && git push -q -f origin refs/tags/latest; \
	sed -i -E 's#\[latest release \([0-9.]+\)\]\(https://github.com/$(GH_REPO)/releases/tag/v[0-9.]+\)#[latest release ('"$$cur"')](https://github.com/$(GH_REPO)/releases/tag/'"$$tag"')#g' README.md; \
	if ! git diff --quiet -- README.md; then git commit -q -m "README: the latest release is $$tag" -- README.md && git push -q origin main; fi; \
	echo "tag latest -> $$tag ($$commit); README links $$tag"
