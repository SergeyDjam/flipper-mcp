# flipper-zero-mcp

MCP-сервер для Flipper Zero по BLE + RPC, с опциональным чат-режимом через
Ollama (tool calling).

## Сборка

```bash
cargo build --release --features real-ble
```

## Запуск

```bash
# MCP по stdio
RUST_LOG=debug ./target/release/flipper-zero-mcp --config ./config.toml

# Чат-режим (Ollama получает tools и сам вызывает их)
RUST_LOG=debug ./target/release/flipper-zero-mcp --config ./config.toml \
  --chat "Запусти snake, нажми OK, затем выйди и подтверди статус"
```

## Контракт результатов инструментов

`app_start`, `app_exit` и `app_status` подтверждают состояние **запросом к
устройству** (`AppLockStatus` → `loader_is_locked()`), а не фактом доставки
команды:

| Префикс | Значение |
|---|---|
| `CONFIRMED:` | устройство подтвердило результат |
| `STILL_RUNNING:` | устройство всё ещё видит запущенное приложение |
| `NOT_CONFIRMED:` / `UNKNOWN:` | запрос отправлен, но состояние не подтверждено |
| `OK:` / `SENT:` | только доставка команды |
| `ERROR:` | ошибка, смотрите код статуса |

Правило для LLM: утверждать «приложение закрыто» можно только после
`CONFIRMED:` от `app_exit`.

## Жизненный цикл приложения

Подробно: [docs/LIFECYCLE.md](docs/LIFECYCLE.md).

Коротко:

- `AppExitRequest` закрывает только RPC-aware приложения (запущенные с
  `args="RPC"`). Для обычных `.fap` используется GUI `BACK`
  (`PRESS → SHORT → RELEASE`), а результат проверяется через `AppLockStatus`.
- `app_list(query)` ищет установленные `.fap` по подстроке; `app_start`
  сначала ищет точное имя, затем подстроку (`weather` → `weather_station.fap`).
- `AppStateResponse`, `GetError`, `DataExchange` доступны только RPC-aware
  приложениям.
- Имя запущенного приложения по RPC получить нельзя — только `locked: bool`.
- `screen_frame` возвращает реальный кадр 128×64 в виде ASCII 64×32.

## Сборка без системного `protoc`

`build.rs` сначала пытается использовать системный `protoc` (как в RPM-сборке),
а если его нет — встроенный `protoc` из `protoc-bin-vendored`. Поэтому GitHub
Actions и минимальные chroot не требуют `protobuf-compiler`. Если переменная
`PROTOC` задана, используется указанный бинарник.

## Линковка libdbus / libsystemd

`bluer` использует `dbus 0.9`. По умолчанию он линкует системный
`libdbus-1`, который в некоторых rpmbuild/chroot собран с systemd и требует
`libsystemd.so.0`. В проекте включена фича `dbus/vendored`: libdbus 1.14.4
собирается из исходников статически и без systemd. Нужен только C-компилятор
(`gcc`/`cc`).

Если вы отключите `vendored`, установите в сборочном окружении
`dbus-devel`/`libdbus-1-dev` и `systemd-devel`/`libsystemd-dev`.

После переключения с системного libdbus на vendored рекомендуется
`cargo clean`, чтобы старый линк `-ldbus-1` не остался в кэше.

## Устойчивость tool loop

Если Ollama отклоняет tool call (например, GLM забыл обязательный аргумент
`key`), сервер не падает: он отправляет модели корректирующее сообщение и
повторяет запрос до 3 раз. После этого возвращается честный финальный ответ
с описанием ошибки, а не `Error: tool loop failed`.

## Ограничения

- Логи обычных `.fap` по RPC недоступны; используйте `screen_frame`,
  файлы на SD или RPC-режим приложения.
- Меню `Apps` не занимает `loader->app.thread`, поэтому `app_status` может
  показывать `IDLE`, пока меню открыто.
