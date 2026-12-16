[English](README.md) | [Русский](README.ru.md)

# ANTSDR / HackRF — TUI для спектра и сравнения rolloff (Rust)

Терминальный анализатор спектра для **ANTSDR E310** (libiio по IP/USB) и **HackRF One** (USB). Показывает живой спектр, сохраняет форму сигнала в JSON, сравнивает несколько сохранённых форм для оценки rolloff и строит созвездие PSK I/Q с автоопределением BPSK/QPSK/8PSK. Подписи интерфейса и легенда двуязычные (английский/русский). Сохранённый JSON совместим с реализацией на Go.

## Требования

- Rust 1.88+ (edition 2024)
- `iio_attr` и `iio_readdev` из libiio (для ANTSDR)
- `hackrf_info` и `hackrf_transfer` из `hackrf` / `hackrf-tools` (для HackRF)

## Сборка

```sh
cargo build --release
```

Кросс-сборка Windows из Linux:

```sh
CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc \
  cargo build --release --target x86_64-pc-windows-gnu
```

## Запуск

```sh
./target/release/antsdr-tui                      # автоопределение HackRF, иначе ANTSDR ip:192.168.1.10
./target/release/antsdr-tui --freq 950e6 --gain 20
./target/release/antsdr-tui --hackrf --rate 10e6 --freq 950e6 --lna 0 --vga 0 --amp
./target/release/antsdr-tui --mod auto --symbol-rate 0   # PSK автоопределение; p — созвездие
./target/release/antsdr-tui --modcod qpsk-1/4            # ручной modcod (модуляция + код-рейт)
./target/release/antsdr-tui compare --dir .      # сравнить сохранённые *.json
```

Без флагов подключения утилита проверяет HackRF через `hackrf_info`, затем пробует ANTSDR `ip:192.168.1.10`; при ошибке открывается меню подключения.

## Клавиши

| Клавиша | Действие |
|---|---|
| `←` / `→`, `h` / `l` | перестроить RX LO на выбранный шаг |
| `1` / `2` / `3` | шаг перестройки 1 кГц / 1 МГц / 10 МГц |
| `↑` / `↓` | сменить шаг (live) или выбрать форму (compare) |
| `-` / `+` | полоса отслеживания −/+ 1 МГц |
| `s` | сохранить форму сигнала |
| `p` | созвездие PSK (I/Q Braille-график, EVM, порядок/уверенность) |
| `m` / `k` | меню выбора модуляции (`AUTO/QPSK/8PSK/BPSK`) / меню код-рейта FEC |
| `c` / `u` | меню подключения / ANTSDR USB RNDIS `ip:192.168.2.1` |
| `Tab` | переключить live / compare |
| `Enter` / `b` | назначить выбранную форму базовой (compare) |
| `r` | перечитать формы (compare) |
| `?` / `Esc` | открыть-закрыть легенду / закрыть |
| `q` | выход |

В созвездии символьная скорость и тактирование определяются автоматически; `--symbol-rate HZ` задаёт скорость вручную. Автоопределение поддерживает BPSK, QPSK и 8PSK. Код-рейт (FEC) по одному созвездию не определяется — это ручная метка (`k` или `--modcod qpsk-1/4`).

## Тесты

```sh
cargo test
```

## Документация

- [docs/TUI.md](docs/TUI.md) — full guide (English)
- [docs/TUI.ru.md](docs/TUI.ru.md) — полное руководство (русский)
