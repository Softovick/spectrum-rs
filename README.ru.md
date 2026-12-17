[English](README.md) | [Русский](README.ru.md)

# ANTSDR / HackRF — TUI для спектра и сравнения rolloff (Rust)

Терминальный анализатор спектра для **ANTSDR E310** (libiio по IP/USB) и **HackRF One** (USB). Показывает живой спектр, сохраняет форму сигнала в JSON, сравнивает несколько сохранённых форм для оценки rolloff и строит созвездие PSK I/Q с ручным выбором BPSK/QPSK/8PSK/16APSK/32APSK/CW, подсказкой о несовпадении, ОСШ и оценкой качества 0–100%. Подписи интерфейса и легенда двуязычные (английский/русский). Сохранённый JSON совместим с реализацией на Go.

## Требования

- Rust 1.88+ (edition 2024)
- `iio_attr` и `iio_readdev` из libiio (для ANTSDR)
- `hackrf_info` и `hackrf_transfer` из `hackrf` / `hackrf-tools` (для HackRF)

## Сборка

Статические сборки используют musl (Linux) и кросс-компиляцию (arm64/Windows):

```sh
make build-all
# файлы: spectrum-rs, spectrum-rs-arm64, spectrum-rs.exe
make build VERSION=0.1.0
```

Linux-бинарники статические (без зависимости от `glibc`). Для `make build-linux-arm64` нужен `aarch64-linux-musl-gcc`, для `make build-windows` — `x86_64-w64-mingw32-gcc`. `--version` печатает версию сборки.

## Релизы

Пуш тега `vX.Y.Z` запускает `.github/workflows/release.yml`, который собирает статические бинарники Linux amd64, Linux arm64 и Windows amd64 и прикрепляет их к GitHub Release. Локально:

```sh
git tag v0.1.0
git push origin v0.1.0
```

## Запуск

```sh
./spectrum-rs                      # автоопределение HackRF, иначе ANTSDR ip:192.168.1.10
./spectrum-rs --version            # версия сборки
./spectrum-rs --freq 950e6 --gain 20
./spectrum-rs --hackrf --rate 10e6 --freq 950e6 --lna 0 --vga 0 --amp
./spectrum-rs --mod 8psk --symbol-rate 0      # ручной выбор модуляции (по умолчанию qpsk); p — созвездие
./spectrum-rs --refresh-ms 250             # период опроса 100..10000 мс ([ / ] в TUI)
./spectrum-rs --modcod qpsk-1/4            # ручной modcod (модуляция + код-рейт)
./spectrum-rs compare --dir .      # сравнить сохранённые *.json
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
| `p` | созвездие (I/Q Braille-график, Quality %, EVM, ОСШ, ручная модуляция и подсказка) |
| `m` / `k` | меню модуляции (`BPSK/QPSK/8PSK/16APSK/32APSK/CW`) / метка код-рейта FEC |
| `[` / `]` | период опроса/анализа −/+ 100 мс (100..10000 мс) |
| `c` / `u` | меню подключения / ANTSDR USB RNDIS `ip:192.168.2.1` |
| `Tab` | переключить live / compare |
| `Enter` / `b` | назначить выбранную форму базовой (compare) |
| `r` | перечитать формы (compare) |
| `?` / `Esc` | открыть-закрыть легенду / закрыть |
| `q` | выход |

В созвездии символьная скорость и тактирование определяются автоматически; `--symbol-rate HZ` задаёт скорость вручную. Модуляция выбирается вручную (`m` или `--mod`, по умолчанию QPSK): BPSK, QPSK, 8PSK, 16APSK, 32APSK и CW. Если другая модуляция подходит заметно лучше, цветная мигающая **Hint/Подсказка** подсказывает её, а оценка качества занижается. **Quality/Качество** вычисляется по EVM (`100% × (1 − EVM/50%)`, больше — лучше); **EVM** — расстояние до ближайшей идеальной точки (меньше — лучше); **SNR/ОСШ** — `−20·log10(EVM)` дБ, показывается рядом с EVM. Код-рейт FEC меняет только избыточность и не меняет форму созвездия, поэтому это ручная метка (`k` или `--modcod qpsk-1/4`).

## Тесты

```sh
cargo test
```

## Лицензия

Лицензировано на условиях MIT (`LICENSE-MIT`) или Apache-2.0 (`LICENSE-APACHE`) на выбор.

## Документация

- [docs/TUI.md](docs/TUI.md) — full guide (English)
- [docs/TUI.ru.md](docs/TUI.ru.md) — полное руководство (русский)
