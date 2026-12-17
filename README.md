[English](README.md) | [Русский](README.ru.md)

# ANTSDR / HackRF spectrum and rolloff TUI (Rust)

Terminal spectrum analyzer for **ANTSDR E310** (libiio over IP/USB) and **HackRF One** (USB). Shows a live spectrum, saves signal shapes to JSON, compares several saved shapes to evaluate rolloff, and displays an I/Q constellation with manual BPSK/QPSK/8PSK/16APSK/32APSK/CW selection, mismatch hint, SNR and a 0–100% quality score. Interface labels and legend are bilingual (English/Russian). Saved JSON is compatible with the Go implementation.

## Requirements

- Rust 1.88+ (edition 2024)
- `iio_attr` and `iio_readdev` from libiio (for ANTSDR)
- `hackrf_info` and `hackrf_transfer` from `hackrf` / `hackrf-tools` (for HackRF)

## Build

Static builds use the musl target (Linux) and cross-compilation (arm64/Windows):

```sh
make build-all
# outputs: spectrum-rs, spectrum-rs-arm64, spectrum-rs.exe
make build VERSION=0.1.0
```

The Linux binaries are statically linked (no `glibc` dependency). `make build-linux-arm64` needs `aarch64-linux-musl-gcc`; `make build-windows` needs `x86_64-w64-mingw32-gcc`. `--version` prints the build version.

## Releases

Pushing a tag `vX.Y.Z` triggers `.github/workflows/release.yml`, which builds static Linux amd64, Linux arm64 and Windows amd64 binaries and attaches them to the GitHub Release. Locally:

```sh
git tag v0.1.0
git push origin v0.1.0
```

## Run

```sh
./spectrum-rs                      # auto-detect HackRF, fall back to ANTSDR ip:192.168.1.10
./spectrum-rs --version            # print version
./spectrum-rs --freq 950e6 --gain 20
./spectrum-rs --hackrf --rate 10e6 --freq 950e6 --lna 0 --vga 0 --amp
./spectrum-rs --mod 8psk --symbol-rate 0      # manual modulation (default qpsk); press p for constellation
./spectrum-rs --refresh-ms 250             # analysis refresh interval 100..10000 ms ([ / ] in TUI)
./spectrum-rs --modcod qpsk-1/4            # manual modulation + code-rate label
./spectrum-rs compare --dir .      # compare saved *.json shapes
```

Without connection flags the utility checks for HackRF via `hackrf_info`, then tries ANTSDR `ip:192.168.1.10`; on failure it opens the connection menu.

## Keys

| Key | Action |
|---|---|
| `←` / `→`, `h` / `l` | tune RX LO by the selected step |
| `1` / `2` / `3` | tuning step 1 kHz / 1 MHz / 10 MHz |
| `↑` / `↓` | change step (live) or select shape (compare) |
| `-` / `+` | tracking bandwidth −/+ 1 MHz |
| `s` | save signal shape |
| `p` | constellation view (Braille I/Q scatter, Quality %, EVM, SNR, manual modulation and mismatch hint) |
| `m` / `k` | modulation menu (`BPSK/QPSK/8PSK/16APSK/32APSK/CW`) / FEC code-rate label menu |
| `n` | symbol rate (channel width) in MHz, e.g. `3`; `0`/`auto` = auto; `--symbol-rate` |
| `[` / `]` | analysis refresh interval −/+ 100 ms (100..10000 ms) |
| `c` / `u` | connection menu / ANTSDR USB RNDIS `ip:192.168.2.1` |
| `Tab` | switch live / compare |
| `Enter` / `b` | set selected shape as baseline (compare) |
| `r` | reload shapes (compare) |
| `?` / `Esc` | open-close legend / close |
| `q` | quit |

Constellation view uses automatic symbol-rate and timing recovery by default; pass `--symbol-rate HZ` to set it manually. Modulation is selected manually (`m` or `--mod`, default QPSK): BPSK, QPSK, 8PSK, 16APSK, 32APSK and CW. If another modulation fits much better, a colored blinking **Hint/Подсказка** suggests it and the quality score is lowered. **Quality/Качество** is derived from EVM (`100% × (1 − EVM/50%)`, higher is better); **EVM** is the distance to the nearest ideal point (lower is better); **SNR/ОСШ** is `−20·log10(EVM)` dB, shown next to EVM. Code rate (FEC) changes only redundancy and never changes the constellation shape, so it is a manual label (`k` or `--modcod qpsk-1/4`).

## Test

```sh
cargo test
```

## License

Licensed under either of MIT (`LICENSE-MIT`) or Apache-2.0 (`LICENSE-APACHE`) at your option.

## Documentation

- [docs/TUI.md](docs/TUI.md) — full guide (English)
- [docs/TUI.ru.md](docs/TUI.ru.md) — полное руководство (русский)
