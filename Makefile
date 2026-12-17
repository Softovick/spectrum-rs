CARGO ?= cargo
BINARY := spectrum-rs

.PHONY: build build-release build-windows test fmt clean

build: build-release

build-release:
	$(CARGO) build --release

build-windows:
	CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc \
		$(CARGO) build --release --target x86_64-pc-windows-gnu

test:
	$(CARGO) test

fmt:
	$(CARGO) fmt --check

clean:
	$(CARGO) clean
	rm -f $(BINARY) $(BINARY).exe
