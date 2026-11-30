# Управление жизненным циклом приложения по BLE/RPC

Документ фиксирует, что реально умеет прошивка Flipper Zero, и как проект
использует это без USB, CLI и перезагрузки устройства.

## Почему `AppExitRequest` не закрывает обычные `.fap`

В прошивке (`applications/services/rpc/rpc_app.c`) обработчик
`app_exit_request` выглядит так:

```c
if(rpc_app->callback) {
    // отправить приложению событие RpcAppEventTypeAppExit
} else {
    // ERROR_APP_NOT_RUNNING
}
```

`rpc_app->callback` появляется только у приложения, которое:

1. запущено с аргументом `"RPC"` (ядро подменяет его на `"RPC <указатель>"`);
2. само вызвало `rpc_system_app_set_callback()`.

Обычная игра (`snake.fap`, `gameoflife.fap`), запущенная с пустыми `args`,
callback не регистрирует. Поэтому `AppExitRequest` возвращает
`ERROR_APP_NOT_RUNNING` (21) и **ничего не закрывает**.

То же ограничение действует для `AppButtonPressRequest`,
`AppButtonReleaseRequest`, `DataExchangeRequest`, `GetErrorRequest` и
`AppLoadFileRequest` — все они требуют RPC-aware приложения.
`AppStateResponse` (APP_STARTED / APP_CLOSED) тоже приходит только от таких
приложений.

## Коды статусов (важно)

Соответствие взято из `proto/flipper.proto`:

| Код | Имя | Значение |
|----:|-----|----------|
| 15 | `ERROR_INVALID_PARAMETERS` | неизвестное имя/путь приложения |
| 16 | `ERROR_APP_CANT_START` | внутренняя ошибка загрузки |
| 17 | `ERROR_APP_SYSTEM_LOCKED` | уже запущено другое приложение |
| 21 | `ERROR_APP_NOT_RUNNING` | приложение не RPC-aware / не запущено |
| 22 | `ERROR_APP_CMD_ERROR` | ошибка выполнения команды приложением |

Раньше в `status_name()` коды 16 и 21 были перепутаны, из-за чего
`status=21` трактовался как «already running». Это исправлено.

## Что даёт настоящий статус

`AppLockStatusRequest` → `AppLockStatusResponse { locked }`.

Внутри прошивки это `loader_is_locked()` → `loader->app.thread != NULL`.
Флаг истинен для **любого** запущенного приложения, включая обычные `.fap`.
Это единственный универсальный запрос состояния по RPC.

Ограничение: имя запущенного приложения по RPC получить нельзя.
`loader_get_application_name()` есть в прошивке, но не проброшен в RPC.

## Как теперь работает `app_start`

1. Если `lock_status == true`, сначала вызывается `app_exit` (эскалация).
2. Отправляется `AppStartRequest` с полным путём к `.fap`.
3. Успех подтверждается не `status=0`, а опросом `AppLockStatus`:
   `locked == true` → `CONFIRMED`, иначе `NOT_CONFIRMED`.
4. `status=17` → одна попытка закрыть приложение и повторить запуск.
   `status=15/16` → ошибка без бессмысленных повторов.

## Как теперь работает `app_exit`

1. Если `lock_status == false` → `AlreadyClosed`.
2. `AppExitRequest` (для RPC-aware приложений); ожидание `locked == false`.
3. Для обычных `.fap`: GUI-кнопка `BACK` в виде полной последовательности
   `PRESS → SHORT → RELEASE` (прошивка ожидает именно её).
4. До трёх попыток: `short`, `short`, `long`, после каждой — опрос
   `AppLockStatus` до `locked == false`.
5. Результат:
   - `CONFIRMED` — прошивка подтвердила, что лоадер свободен;
   - `STILL_RUNNING` — прошивка всё ещё видит запущенное приложение;
   - `UNKNOWN` — состояние лоадера получить не удалось.

Закрытие подтверждается реальным состоянием устройства, а не фактом
доставки команды.

## Логи и состояние приложения

Универсального RPC-канала логов для обычных `.fap` нет. Доступно:

- `screen_frame` — реальный кадр 128×64 (screen streaming), возвращается
  как ASCII 64×32; подходит для визуальной проверки состояния;
- `AppStateResponse` — только для RPC-aware приложений (сохраняется и
  показывается в `app_status`);
- `app_error` (`GetErrorRequest`) — последняя ошибка RPC-aware приложения;
- `DataExchangeRequest` — обмен данными с RPC-aware приложением (пока не
  выставлен отдельным tool);
- `storage_read` — если приложение само пишет логи на SD-карту.

## Поиск приложения

`app_start("weather")` сначала ищет точное совпадение stem `.fap`, затем
нормализованное совпадение: пробелы, `_` и `-` игнорируются, поэтому
`meteo station`, `meteo_station` и `meteo-station` — одно и то же.
Дополнительно раскрываются небольшие EN/RU-синонимы: `weather` ↔ `meteo` ↔
`погода`, поэтому `weather` находит `meteo_station.fap`. Если совпадений
несколько — возвращает список кандидатов. Инструмент `app_list(query)`
показывает установленные `.fap` по тому же принципу; пустой запрос — первые 100.

Это важно для LLM: модель часто просит «weather», хотя файл называется
`weather_station.fap`, и раньше получала `ERROR_APP_NOT_FOUND`.

## Ограничения

- Имя запущенного приложения по RPC недоступно (только `locked: bool`).
- Меню `Apps` не занимает `loader->app.thread`, поэтому `app_status` может
  показывать `IDLE`, пока открыто меню. Для выхода из него достаточно `BACK`.
- `screen_frame` кратковременно включает поток кадров и затем выключает его,
  чтобы не забивать BLE-канал.
