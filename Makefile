CARGO ?= cargo
BINARY := spectrum-rs
VERSION ?= 0.1.0
MUSL_TARGET ?= x86_64-unknown-linux-musl
ARM64_TARGET ?= aarch64-unknown-linux-musl
ARM64_LINKER ?= aarch64-linux-musl-gcc
WIN_TARGET ?= x86_64-pc-windows-gnu

.PHONY: build build-all build-release build-static build-linux build-linux-arm64 build-windows test fmt clean

build: build-release

build-all: build-linux build-linux-arm64 build-windows

build-release: build-linux

build-static: build-linux

build-linux:
	SPECTRUM_VERSION=$(VERSION) $(CARGO) build --release --target $(MUSL_TARGET)
	cp target/$(MUSL_TARGET)/release/$(BINARY) $(BINARY)

build-linux-arm64:
	SPECTRUM_VERSION=$(VERSION) CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=$(ARM64_LINKER) \
		$(CARGO) build --release --target $(ARM64_TARGET)
	cp target/$(ARM64_TARGET)/release/$(BINARY) $(BINARY)-arm64

build-windows:
	SPECTRUM_VERSION=$(VERSION) CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc \
		$(CARGO) build --release --target $(WIN_TARGET)
	cp target/$(WIN_TARGET)/release/$(BINARY).exe $(BINARY).exe

test:
	$(CARGO) test

fmt:
	$(CARGO) fmt --check

clean:
	$(CARGO) clean
	rm -f $(BINARY) $(BINARY)-arm64 $(BINARY).exe
