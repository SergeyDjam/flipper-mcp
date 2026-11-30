//! RPC-клиент поверх BLE-транспорта.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::Mutex;
use uuid::Uuid;

use crate::ble::BleTransport;
use crate::error::{FlipperError, Result};
use crate::proto::pb::{main::Content, Main};
use crate::proto::pb_app::{
    AppExitRequest, GetErrorRequest, GetErrorResponse, LockStatusRequest, LockStatusResponse,
    StartRequest,
};
use crate::proto::pb_gui::{
    SendInputEventRequest, StartScreenStreamRequest, StopScreenStreamRequest,
};
use crate::proto::pb_storage::{ListRequest, ListResponse};
use crate::proto::pb_system::{DeviceInfoRequest, DeviceInfoResponse, PingRequest, PingResponse};
use crate::rpc::{decode_with_varint, encode_with_varint, RpcSession};

// ---------------------------------------------------------------------------
// UUID характеристик Serial Service Flipper Zero
// (service 8fe5b3d5-2e7f-4a98-2a48-7acc60fe0000).
// ---------------------------------------------------------------------------
pub const RX_CHAR_UUID: &str = "19ed82ae-ed21-4c9d-4145-228e62fe0000";
pub const TX_CHAR_UUID: &str = "19ed82ae-ed21-4c9d-4145-228e63fe0000";

const RESPONSE_TIMEOUT_MS: u64 = 20_000;
const STORAGE_LIST_RESPONSE_TIMEOUT_MS: u64 = 5_000;
const APP_CACHE_TTL_SECS: u64 = 300;
const ERR_INVALID_PARAMETERS: i32 = 15;
const ERR_APP_CANT_START: i32 = 16;
const ERR_APP_SYSTEM_LOCKED: i32 = 17;
const ERR_APP_NOT_RUNNING: i32 = 21;

/// PB_App_AppState.APP_CLOSED
const APP_STATE_CLOSED: i32 = 0;
/// PB_App_AppState.APP_STARTED
const APP_STATE_STARTED: i32 = 1;

// PB_Gui.InputType
const INPUT_TYPE_PRESS: i32 = 0;
const INPUT_TYPE_RELEASE: i32 = 1;
const INPUT_TYPE_SHORT: i32 = 2;
const INPUT_TYPE_LONG: i32 = 3;
const INPUT_TYPE_REPEAT: i32 = 4;

// Полные последовательности, которые ожидает rpc_gui.c.
const INPUT_SEQ_PRESS: &[i32] = &[INPUT_TYPE_PRESS];
const INPUT_SEQ_RELEASE: &[i32] = &[INPUT_TYPE_RELEASE];
const INPUT_SEQ_SHORT: &[i32] = &[INPUT_TYPE_PRESS, INPUT_TYPE_SHORT, INPUT_TYPE_RELEASE];
const INPUT_SEQ_LONG: &[i32] = &[INPUT_TYPE_PRESS, INPUT_TYPE_LONG, INPUT_TYPE_RELEASE];
const INPUT_SEQ_REPEAT: &[i32] = &[INPUT_TYPE_PRESS, INPUT_TYPE_REPEAT, INPUT_TYPE_RELEASE];

pub struct RpcClient {
    transport: Arc<dyn BleTransport>,
    session: Mutex<RpcSession>,
    rx_uuid: Uuid,
    tx_uuid: Uuid,
    /// MAC-адрес подключённого Flipper. Нужен для переподключения,
    /// если BLE-канал разорвётся посреди сессии.
    device_address: Mutex<Option<String>>,
    /// Локальный журнал: что мы последний раз запускали через app_start.
    /// Не является источником истины о фактическом состоянии экрана.
    current_app: Mutex<Option<String>>,
    app_cache: Mutex<Option<AppCache>>,
    /// Несолиситированные события прошивки: AppStateResponse и ScreenFrame.
    /// Они приходят без command_id, поэтому их нельзя получить через send_main.
    device_state: Mutex<DeviceState>,
}

struct AppCache {
    built_at: Instant,
    by_name: HashMap<String, String>,
}

#[derive(Default)]
struct DeviceState {
    /// Последний PB_App_AppState: 0 = APP_CLOSED, 1 = APP_STARTED.
    last_app_state: Option<i32>,
    last_app_state_at: Option<Instant>,
    /// Последний кадр экрана (1024 байта, 128x64, 1 бит на пиксель).
    last_frame: Option<Vec<u8>>,
    last_frame_at: Option<Instant>,
}

/// Результат запуска приложения.
#[derive(Debug, Clone)]
pub struct AppStartResult {
    /// Полный путь, который был передан в AppStartRequest.
    pub resolved_path: String,
    /// Прошивка действительно сообщила, что лоадер занят приложением.
    pub confirmed_running: bool,
}

/// Результат выхода из приложения.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExitOutcome {
    /// Лоадер уже был свободен — закрывать нечего.
    AlreadyClosed,
    /// Прошивка подтвердила выход: loader_is_locked() == false.
    ConfirmedClosed { via: &'static str },
    /// Прошивка всё ещё считает, что приложение запущено.
    StillRunning,
    /// Не удалось получить состояние лоадера — нельзя утверждать ни то, ни другое.
    Unknown { locked: Option<bool> },
}

#[derive(Debug, Clone)]
pub struct StorageEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u32,
}

/// Статус приложения.
///
/// `device_locked` — это настоящий ответ прошивки на AppLockStatusRequest:
/// `true` означает, что loader занят любым запущенным приложением.
/// `tracked_*` — по-прежнему локальный журнал, но он больше не выдаётся
/// за состояние устройства.
#[derive(Debug, Clone)]
pub struct AppStatus {
    /// Ответ устройства: Some(true) = приложение запущено, Some(false) = нет,
    /// None = запрос не удался.
    pub device_locked: Option<bool>,
    /// По нашей записи приложение запущено.
    pub tracked_running: bool,
    /// Имя приложения по нашей записи.
    pub tracked_name: Option<String>,
    /// Последнее несолиситированное AppStateResponse (0 = closed, 1 = started).
    pub last_app_state: Option<i32>,
    /// Сколько миллисекунд назад пришло последнее AppStateResponse.
    pub last_app_state_age_ms: Option<u128>,
    /// Сколько миллисекунд назад был захвачен последний кадр экрана.
    pub last_frame_age_ms: Option<u128>,
}

impl RpcClient {
    pub fn new(transport: Arc<dyn BleTransport>, device_address: String) -> Self {
        Self {
            transport,
            session: Mutex::new(RpcSession::new()),
            rx_uuid: Uuid::parse_str(RX_CHAR_UUID).unwrap(),
            tx_uuid: Uuid::parse_str(TX_CHAR_UUID).unwrap(),
            device_address: Mutex::new(Some(device_address)),
            current_app: Mutex::new(None),
            app_cache: Mutex::new(None),
            device_state: Mutex::new(DeviceState::default()),
        }
    }

    pub async fn init(&self) -> Result<()> {
        tracing::info!("Initializing BLE RPC client");
        self.transport.subscribe(&self.tx_uuid).await?;
        tokio::time::sleep(Duration::from_millis(500)).await;

        tracing::info!("Draining stale notifications...");
        let mut drained = 0u32;
        loop {
            match self.transport.receive(500).await {
                Ok(data) => {
                    drained += 1;
                    tracing::debug!(bytes = data.len(), "Drained stale packet");
                }
                Err(FlipperError::Timeout(_)) => break,
                Err(e) => {
                    tracing::warn!(error = %e, "Drain receive error");
                    break;
                }
            }
        }
        tracing::info!(count = drained, "Drain complete");

        tracing::info!("BLE RPC session ready");
        Ok(())
    }

    // ------------------------------------------------------------------
    // Переподключение
    // ------------------------------------------------------------------

    fn is_connection_error(e: &FlipperError) -> bool {
        let msg = e.to_string();
        msg.contains("Services failed")
            || msg.contains("not resolved")
            || msg.contains("Not connected")
            || msg.contains("not connected")
            || msg.contains("GATT discovery failed")
            || msg.contains("Notifications stream failed")
    }

    async fn reconnect(&self) -> Result<()> {
        let addr = self
            .device_address
            .lock()
            .await
            .clone()
            .ok_or_else(|| FlipperError::Ble("no device address for reconnect".into()))?;

        tracing::warn!(addr = %addr, "BLE connection lost, reconnecting");

        self.transport.disconnect().await.ok();
        tokio::time::sleep(Duration::from_millis(500)).await;

        self.transport.connect(&addr).await?;
        tokio::time::sleep(Duration::from_millis(500)).await;

        self.transport.discover().await?;
        self.transport.subscribe(&self.tx_uuid).await?;
        tokio::time::sleep(Duration::from_millis(500)).await;

        tracing::info!("Reconnected to {addr}");
        Ok(())
    }

    async fn write_with_reconnect(&self, data: &[u8]) -> Result<()> {
        match self.transport.write(&self.rx_uuid, data).await {
            Ok(()) => Ok(()),
            Err(e) if Self::is_connection_error(&e) => {
                tracing::warn!(error = %e, "Write failed, reconnecting");
                self.reconnect().await?;
                self.transport.write(&self.rx_uuid, data).await
            }
            Err(e) => Err(e),
        }
    }

    async fn receive_with_reconnect(&self, timeout_ms: u64) -> Result<Vec<u8>> {
        match self.transport.receive(timeout_ms).await {
            Ok(data) => Ok(data),
            Err(e) if Self::is_connection_error(&e) => {
                tracing::warn!(error = %e, "Receive failed, reconnecting");
                self.reconnect().await?;
                Err(FlipperError::Rpc(
                    "reconnected, please retry the request".into(),
                ))
            }
            Err(e) => Err(e),
        }
    }

    // ------------------------------------------------------------------
    // Несолиситированные события
    // ------------------------------------------------------------------

    /// Сохраняет push-сообщения, у которых нет command_id.
    ///
    /// Возвращает true, если сообщение было именно таким событием и его
    /// нельзя сопоставлять с ожидаемым ответом.
    async fn capture_unsolicited(&self, response: &Main) -> bool {
        match &response.content {
            Some(Content::AppStateResponse(state)) => {
                let mut st = self.device_state.lock().await;
                st.last_app_state = Some(state.state);
                st.last_app_state_at = Some(Instant::now());
                tracing::info!(
                    state = state.state,
                    state_name = app_state_name(state.state),
                    "Captured unsolicited AppStateResponse"
                );
                true
            }
            Some(Content::GuiScreenFrame(frame)) => {
                let mut st = self.device_state.lock().await;
                st.last_frame = Some(frame.data.clone());
                st.last_frame_at = Some(Instant::now());
                tracing::debug!(bytes = frame.data.len(), "Captured screen frame");
                true
            }
            _ => false,
        }
    }

    // ------------------------------------------------------------------
    // Транспортный уровень
    // ------------------------------------------------------------------

    async fn receive_matching(&self, expected_id: u32) -> Result<Main> {
        let deadline = Instant::now() + Duration::from_millis(RESPONSE_TIMEOUT_MS);

        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(FlipperError::Timeout(expected_id));
            }

            let raw = match self
                .receive_with_reconnect(remaining.as_millis() as u64)
                .await
            {
                Ok(r) => r,
                Err(FlipperError::Timeout(_)) => return Err(FlipperError::Timeout(expected_id)),
                Err(e) => return Err(e),
            };

            let (response, _) = decode_with_varint::<Main>(&raw)?;

            // AppStateResponse / ScreenFrame приходят без валидного command_id.
            // Сохраняем их и не считаем «чужим ответом».
            if self.capture_unsolicited(&response).await {
                continue;
            }

            if response.command_id == expected_id {
                return Ok(response);
            }

            if response.command_id < expected_id {
                tracing::debug!(
                    got = response.command_id,
                    expected = expected_id,
                    "Discarding stale response"
                );
                continue;
            }

            return Err(FlipperError::Rpc(format!(
                "unexpected future command_id: got {}, expected {}",
                response.command_id, expected_id
            )));
        }
    }

    pub async fn send_main(&self, request: Main) -> Result<Main> {
        let bytes = encode_with_varint(&request)?;

        tracing::debug!(
            command_id = request.command_id,
            bytes = bytes.len(),
            "Sending RPC request"
        );

        let chunk_size = crate::rpc::DEFAULT_CHUNK_SIZE;
        for (i, chunk) in bytes.chunks(chunk_size).enumerate() {
            tracing::trace!(chunk = i, size = chunk.len(), "Writing chunk");
            self.write_with_reconnect(chunk).await?;
        }

        let response = self.receive_matching(request.command_id).await?;

        if response.command_status != 0 {
            let content_desc = match &response.content {
                Some(c) => format!("{c:?}"),
                None => "<empty>".into(),
            };
            return Err(FlipperError::Rpc(format!(
                "command failed: status={} ({}) content={}",
                response.command_status,
                status_name(response.command_status),
                content_desc
            )));
        }

        Ok(response)
    }

    /// Отправляет запрос и возвращает ответ, не проверяя `command_status`.
    ///
    /// Нужно для AppLockStatus: в `rpc_app.c` ответ собирается через `malloc`
    /// и `rpc_send_and_release()` без явной установки `command_status`,
    /// поэтому поле может содержать мусор. Семантика ответа — в `locked`.
    async fn send_main_unchecked(&self, request: Main) -> Result<Main> {
        let bytes = encode_with_varint(&request)?;

        tracing::debug!(
            command_id = request.command_id,
            bytes = bytes.len(),
            "Sending RPC request (status unchecked)"
        );

        let chunk_size = crate::rpc::DEFAULT_CHUNK_SIZE;
        for (i, chunk) in bytes.chunks(chunk_size).enumerate() {
            tracing::trace!(chunk = i, size = chunk.len(), "Writing chunk");
            self.write_with_reconnect(chunk).await?;
        }

        self.receive_matching(request.command_id).await
    }

    pub async fn next_command_id(&self) -> u32 {
        self.session.lock().await.next_command_id()
    }

    // ------------------------------------------------------------------
    // SystemPing / DeviceInfo
    // ------------------------------------------------------------------

    pub async fn ping(&self) -> Result<Vec<u8>> {
        let command_id = self.next_command_id().await;
        let request = Main {
            command_id,
            command_status: 0,
            has_next: false,
            content: Some(Content::SystemPingRequest(PingRequest { data: vec![42u8] })),
        };

        let response = self.send_main(request).await?;

        match response.content {
            Some(Content::SystemPingResponse(PingResponse { data })) => Ok(data),
            other => Err(FlipperError::Rpc(format!(
                "unexpected response for ping: {other:?}"
            ))),
        }
    }

    pub async fn device_info(&self) -> Result<DeviceInfo> {
        let command_id = self.next_command_id().await;
        let request = Main {
            command_id,
            command_status: 0,
            has_next: false,
            content: Some(Content::SystemDeviceInfoRequest(DeviceInfoRequest {})),
        };

        let response = self.send_main(request).await?;

        match response.content {
            Some(Content::SystemDeviceInfoResponse(DeviceInfoResponse { key, value })) => {
                let mut device = DeviceInfo::default();
                device.set_pair(&key, &value);
                Ok(device)
            }
            other => Err(FlipperError::Rpc(format!(
                "unexpected response for device_info: {other:?}"
            ))),
        }
    }

    // ------------------------------------------------------------------
    // StorageList
    // ------------------------------------------------------------------

    pub async fn storage_list(&self, path: &str) -> Result<Vec<StorageEntry>> {
        // На Flipper SD-карта смонтирована в /ext; пути вида /sd не существуют.
        // Даём модели понятную подсказку вместо сухого ERROR_STORAGE_INVALID_NAME.
        if path == "/sd" || path.starts_with("/sd/") {
            return Err(FlipperError::Rpc(
                "invalid path: the SD card is mounted at /ext, not /sd".into(),
            ));
        }
        if !path.starts_with('/') {
            return Err(FlipperError::Rpc(format!(
                "invalid path '{path}': an absolute path starting with / is required"
            )));
        }

        let command_id = self.next_command_id().await;
        let request = Main {
            command_id,
            command_status: 0,
            has_next: false,
            content: Some(Content::StorageListRequest(ListRequest {
                path: path.to_string(),
                filter_max_size: 0,
                include_md5: false,
            })),
        };

        tracing::debug!(path = %path, command_id, "storage_list");

        let bytes = encode_with_varint(&request)?;
        let chunk_size = crate::rpc::DEFAULT_CHUNK_SIZE;
        for chunk in bytes.chunks(chunk_size) {
            self.write_with_reconnect(chunk).await?;
        }

        let mut entries: Vec<StorageEntry> = Vec::new();
        let mut seen: HashSet<(String, u32)> = HashSet::new();
        let mut iterations = 0u32;

        loop {
            iterations += 1;
            if iterations > 10_000 {
                return Err(FlipperError::Rpc(
                    "storage_list: too many responses, aborting".into(),
                ));
            }

            let raw = match self
                .receive_with_reconnect(STORAGE_LIST_RESPONSE_TIMEOUT_MS)
                .await
            {
                Ok(r) => r,
                Err(FlipperError::Timeout(_)) => break,
                Err(e) => return Err(e),
            };
            let (response, _) = decode_with_varint::<Main>(&raw)?;

            if self.capture_unsolicited(&response).await {
                continue;
            }

            if response.command_id < command_id {
                tracing::debug!(
                    got = response.command_id,
                    expected = command_id,
                    "Discarding stale response in storage_list"
                );
                continue;
            }

            if response.command_id != command_id {
                return Err(FlipperError::Rpc(format!(
                    "storage_list command_id mismatch: sent {}, got {}",
                    command_id, response.command_id
                )));
            }

            if response.command_status != 0 && response.command_status != 5 {
                return Err(FlipperError::Rpc(format!(
                    "storage_list failed: status={} ({})",
                    response.command_status,
                    status_name(response.command_status)
                )));
            }

            if let Some(Content::StorageListResponse(ListResponse { file })) = response.content {
                for f in file {
                    let key = (f.name.clone(), f.size);
                    if seen.insert(key) {
                        entries.push(StorageEntry {
                            name: f.name,
                            is_dir: f.r#type == 1,
                            size: f.size,
                        });
                    }
                }
            }

            if !response.has_next {
                break;
            }
        }

        tracing::debug!(path = %path, count = entries.len(), "storage_list done");
        Ok(entries)
    }

    // ------------------------------------------------------------------
    // Кеш индекса приложений
    // ------------------------------------------------------------------

    async fn build_app_index(&self) -> Result<HashMap<String, String>> {
        const ROOT: &str = "/ext/apps";

        let mut by_name: HashMap<String, String> = HashMap::new();
        let mut stack = vec![ROOT.to_string()];
        let mut visited: HashSet<String> = HashSet::new();
        let mut dirs_scanned = 0u32;

        while let Some(dir) = stack.pop() {
            if !visited.insert(dir.clone()) {
                continue;
            }
            dirs_scanned += 1;

            let entries = match self.storage_list(&dir).await {
                Ok(e) => e,
                Err(e) => {
                    tracing::warn!(dir = %dir, error = %e, "storage_list failed, skipping");
                    continue;
                }
            };

            for entry in entries {
                let full = format!("{}/{}", dir, entry.name);
                if entry.is_dir {
                    stack.push(full);
                } else if entry.name.to_lowercase().ends_with(".fap") {
                    let stem = entry
                        .name
                        .trim_end_matches(".fap")
                        .trim_end_matches(".FAP")
                        .to_lowercase();
                    by_name.entry(stem).or_insert(full);
                }
            }
        }

        tracing::info!(
            files = by_name.len(),
            dirs = dirs_scanned,
            "App index built"
        );
        Ok(by_name)
    }

    async fn get_app_index(&self) -> Result<HashMap<String, String>> {
        {
            let cache = self.app_cache.lock().await;
            if let Some(c) = cache.as_ref() {
                if c.built_at.elapsed().as_secs() < APP_CACHE_TTL_SECS {
                    tracing::debug!(
                        age_secs = c.built_at.elapsed().as_secs(),
                        files = c.by_name.len(),
                        "Using cached app index"
                    );
                    return Ok(c.by_name.clone());
                }
                tracing::info!("App cache expired, rebuilding");
            }
        }

        let by_name = self.build_app_index().await?;

        {
            let mut cache = self.app_cache.lock().await;
            *cache = Some(AppCache {
                built_at: Instant::now(),
                by_name: by_name.clone(),
            });
        }

        Ok(by_name)
    }

    pub async fn invalidate_app_cache(&self) {
        let mut cache = self.app_cache.lock().await;
        *cache = None;
        tracing::info!("App cache invalidated");
    }

    /// Находит путь к `.fap` по имени.
    ///
    /// Сначала ищет точное совпадение stem, затем — подстроку. Это важно,
    /// потому что модель может попросить "weather", а файл называется
    /// "weather_station.fap". При неоднозначности возвращает кандидатов.
    pub async fn find_app_path(&self, app_name: &str) -> Result<String> {
        let key = app_name.trim().to_lowercase();
        if key.is_empty() {
            return Err(FlipperError::DeviceNotFound(
                "app name is empty; use app_list to find the exact name".into(),
            ));
        }
        let index = self.get_app_index().await?;

        if let Some(path) = index.get(&key) {
            return Ok(path.clone());
        }

        // Встроенные приложения ("NFC", "Infrared", "Sub-GHz") ищутся
        // прошивкой по точному имени; не перехватываем их fuzzy-поиском.
        if is_known_builtin_app(app_name) {
            return Err(FlipperError::DeviceNotFound(format!(
                "app '{app_name}' is a builtin; use its exact name/case"
            )));
        }

        // Нормализуем разделители и раскрываем EN/RU-синонимы:
        // "meteo station", "meteo_station" и "weather" находят
        // meteo_station.fap; "погода" — тоже.
        let aliases = app_query_aliases(app_name);
        let mut matches: Vec<(&String, &String)> = index
            .iter()
            .filter(|(name, _)| app_name_matches(name, &aliases))
            .collect();
        matches.sort_by_key(|(name, _)| (*name).to_owned());

        match matches.as_slice() {
            [] => Err(FlipperError::DeviceNotFound(format!(
                "app '{app_name}' not found under /ext/apps"
            ))),
            [(name, path)] => {
                tracing::info!(
                    requested = %app_name,
                    matched = %name,
                    resolved = %path,
                    "App fuzzy match"
                );
                Ok((*path).clone())
            }
            _ => {
                let names: Vec<&str> = matches.iter().map(|(name, _)| name.as_str()).collect();
                Err(FlipperError::DeviceNotFound(format!(
                    "app '{app_name}' is ambiguous; candidates: {}",
                    names.join(", ")
                )))
            }
        }
    }

    /// Ищет установленные `.fap` по подстроке имени.
    ///
    /// Пустой запрос возвращает первые 100 приложений — удобно, когда модель
    /// не знает точного имени. Возвращает пары `(stem, полный путь)`.
    pub async fn search_apps(&self, query: &str) -> Result<Vec<(String, String)>> {
        let q = query.trim();
        let index = self.get_app_index().await?;
        let aliases = app_query_aliases(q);

        let mut matches: Vec<(String, String)> = index
            .into_iter()
            .filter(|(name, _)| q.is_empty() || app_name_matches(name, &aliases))
            .collect();
        matches.sort_by_key(|(name, _)| name.to_owned());
        matches.truncate(100);

        Ok(matches)
    }

    // ------------------------------------------------------------------
    // AppLockStatus — настоящий ответ устройства
    // ------------------------------------------------------------------

    /// Спросить у прошивки, занят ли лоадер приложением.
    ///
    /// Внутри firmware это `loader_is_locked()` → `loader->app.thread != NULL`.
    /// Работает для ЛЮБОГО приложения, включая обычные .fap, в отличие от
    /// AppExitRequest/AppStateResponse, которые требуют RPC-aware приложения.
    pub async fn lock_status(&self) -> Result<bool> {
        let command_id = self.next_command_id().await;
        let request = Main {
            command_id,
            command_status: 0,
            has_next: false,
            content: Some(Content::AppLockStatusRequest(LockStatusRequest {})),
        };

        let response = self.send_main_unchecked(request).await?;

        match response.content {
            Some(Content::AppLockStatusResponse(LockStatusResponse { locked })) => Ok(locked),
            other => Err(FlipperError::Rpc(format!(
                "unexpected response for lock_status: {other:?}"
            ))),
        }
    }

    /// Читает последнюю ошибку, которую сохранило RPC-aware приложение.
    ///
    /// Для обычных `.fap` обычно возвращает `(0, "")`, потому что они не
    /// регистрируют RPC callback. Команда не требует callback на стороне
    /// прошивки, поэтому безопасна для любого состояния.
    pub async fn get_error(&self) -> Result<(u32, String)> {
        let command_id = self.next_command_id().await;
        let request = Main {
            command_id,
            command_status: 0,
            has_next: false,
            content: Some(Content::AppGetErrorRequest(GetErrorRequest {})),
        };

        let response = self.send_main_unchecked(request).await?;

        match response.content {
            Some(Content::AppGetErrorResponse(GetErrorResponse { code, text })) => Ok((code, text)),
            other => Err(FlipperError::Rpc(format!(
                "unexpected response for app_error: {other:?}"
            ))),
        }
    }

    /// Опрашивает lock_status(), пока состояние не совпадёт с ожидаемым
    /// или не истечёт таймаут. Возвращает последнее известное состояние.
    async fn wait_for_lock_state(&self, want_locked: bool, timeout_ms: u64) -> Option<bool> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let mut last = None;

        loop {
            match self.lock_status().await {
                Ok(v) => {
                    last = Some(v);
                    if v == want_locked {
                        return Some(v);
                    }
                }
                Err(e) => {
                    tracing::debug!(error = %e, "lock_status poll failed");
                }
            }

            if Instant::now() >= deadline {
                return last;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    // ------------------------------------------------------------------
    // AppStart
    //
    // Коды прошивки (см. proto/flipper.proto):
    //   15 ERROR_INVALID_PARAMETERS — неизвестное имя/путь
    //   16 ERROR_APP_CANT_START     — внутренняя ошибка загрузки
    //   17 ERROR_APP_SYSTEM_LOCKED  — уже запущено другое приложение
    //   21 ERROR_APP_NOT_RUNNING    — НЕ «already running» (частая ошибка)
    // ------------------------------------------------------------------
    pub async fn app_start(&self, name: &str, args: &str) -> Result<AppStartResult> {
        let resolved_name = if name.starts_with('/') {
            name.to_string()
        } else {
            match self.find_app_path(name).await {
                Ok(path) => {
                    tracing::info!(requested = %name, resolved = %path, "App path resolved");
                    path
                }
                Err(e) => {
                    let msg = e.to_string();

                    // Неоднозначное имя: вернуть кандидатов вызывающей стороне,
                    // чтобы модель выбрала точный путь, а не гадала.
                    if msg.contains("is ambiguous; candidates:") {
                        tracing::warn!(
                            requested = %name,
                            error = %msg,
                            "App name is ambiguous; returning candidates"
                        );
                        return Err(e);
                    }

                    tracing::warn!(
                        requested = %name,
                        error = %msg,
                        "Could not resolve app path; trying raw name"
                    );
                    name.to_string()
                }
            }
        };

        // Если лоадер уже занят — сначала пытаемся честно закрыть приложение.
        if self.lock_status().await.unwrap_or(false) {
            tracing::warn!("Loader is locked before app_start; attempting app_exit first");
            let _ = self.app_exit().await;
            tokio::time::sleep(Duration::from_millis(300)).await;
        }

        const MAX_ATTEMPTS: u32 = 2;
        let mut last_err: Option<FlipperError> = None;

        for attempt in 1..=MAX_ATTEMPTS {
            let command_id = self.next_command_id().await;
            let request = Main {
                command_id,
                command_status: 0,
                has_next: false,
                content: Some(Content::AppStartRequest(StartRequest {
                    name: resolved_name.clone(),
                    args: args.to_string(),
                })),
            };

            tracing::info!(
                app = %resolved_name,
                command_id,
                attempt,
                "Starting app"
            );

            match self.send_main(request).await {
                Ok(_) => {
                    *self.current_app.lock().await = Some(resolved_name.clone());

                    // Подтверждение — не «status=0», а реальное состояние лоадера.
                    let confirmed_running =
                        self.wait_for_lock_state(true, 3_000).await.unwrap_or(false);

                    tracing::info!(
                        app = %resolved_name,
                        confirmed_running,
                        "AppStartRequest accepted"
                    );

                    return Ok(AppStartResult {
                        resolved_path: resolved_name,
                        confirmed_running,
                    });
                }
                Err(FlipperError::Rpc(msg))
                    if msg.contains(&format!("status={ERR_APP_SYSTEM_LOCKED}"))
                        || msg.contains("ERROR_APP_SYSTEM_LOCKED") =>
                {
                    // Реальная причина: другое приложение заняло лоадер.
                    if attempt < MAX_ATTEMPTS {
                        tracing::warn!(
                            "Flipper is locked by another app — attempting app_exit, then retry"
                        );
                        let _ = self.app_exit().await;
                        tokio::time::sleep(Duration::from_millis(500)).await;
                        *self.current_app.lock().await = None;
                        continue;
                    }
                    last_err = Some(FlipperError::Rpc(msg));
                }
                Err(FlipperError::Rpc(msg))
                    if msg.contains(&format!("status={ERR_INVALID_PARAMETERS}"))
                        || msg.contains("ERROR_INVALID_PARAMETERS")
                        || msg.contains(&format!("status={ERR_APP_CANT_START}"))
                        || msg.contains("ERROR_APP_CANT_START") =>
                {
                    // Это не «занято», повторять бессмысленно.
                    return Err(FlipperError::Rpc(msg));
                }
                Err(e) => return Err(e),
            }
        }

        Err(last_err.unwrap_or_else(|| FlipperError::Rpc("app_start failed after retries".into())))
    }

    // ------------------------------------------------------------------
    // AppExit
    //
    // 1. AppExitRequest работает ТОЛЬКО для RPC-aware приложений
    //    (запущенных с args="RPC" и зарегистрировавших callback).
    //    Для обычного .fap прошивка отвечает 21 ERROR_APP_NOT_RUNNING.
    // 2. Универсальный путь — GUI-кнопка BACK. Прошивка доставляет её
    //    любому приложению через RECORD_INPUT_EVENTS.
    // 3. Подтверждение — не «status=0», а реальный loader_is_locked() == false.
    // ------------------------------------------------------------------
    pub async fn app_exit(&self) -> Result<ExitOutcome> {
        // Быстрая проверка: возможно, закрывать уже нечего.
        match self.lock_status().await {
            Ok(false) => {
                *self.current_app.lock().await = None;
                tracing::info!("app_exit: loader is already unlocked");
                return Ok(ExitOutcome::AlreadyClosed);
            }
            Ok(true) => {}
            Err(e) => {
                tracing::warn!(error = %e, "lock_status failed before app_exit; continuing");
            }
        }

        // 1. Правильный RPC-путь (только RPC-aware приложения).
        let command_id = self.next_command_id().await;
        let request = Main {
            command_id,
            command_status: 0,
            has_next: false,
            content: Some(Content::AppExitRequest(AppExitRequest {})),
        };

        tracing::info!(command_id, "Requesting app exit via AppExitRequest");
        let rpc_aware = match self.send_main(request).await {
            Ok(_) => {
                tracing::info!("AppExitRequest accepted by an RPC-aware app");
                true
            }
            Err(e) => {
                let not_rpc_aware = e
                    .to_string()
                    .contains(&format!("status={ERR_APP_NOT_RUNNING}"));
                tracing::info!(
                    error = %e,
                    not_rpc_aware,
                    "AppExitRequest not applicable (file-launched app or not RPC-aware); \
                     falling back to GUI BACK"
                );
                false
            }
        };

        if rpc_aware {
            match self.wait_for_lock_state(false, 3_000).await {
                Some(false) => {
                    *self.current_app.lock().await = None;
                    tracing::info!("App closed after AppExitRequest (confirmed by loader)");
                    return Ok(ExitOutcome::ConfirmedClosed {
                        via: "AppExitRequest",
                    });
                }
                other => {
                    tracing::warn!(
                        ?other,
                        "AppExitRequest was accepted but loader is still locked"
                    );
                }
            }
        }

        // 2. Универсальный путь: полная последовательность PRESS -> SHORT -> RELEASE.
        for attempt in 1..=3u32 {
            let kind = if attempt < 3 { "short" } else { "long" };
            tracing::info!(attempt, kind, "Sending BACK to exit app");

            if let Err(e) = self.send_input_event("back", kind).await {
                tracing::warn!(error = %e, "BACK failed");
            }

            match self.wait_for_lock_state(false, 2_500).await {
                Some(false) => {
                    *self.current_app.lock().await = None;
                    tracing::info!(attempt, "App closed after BACK (confirmed by loader)");
                    return Ok(ExitOutcome::ConfirmedClosed { via: "BACK" });
                }
                Some(true) => {
                    tracing::warn!(attempt, "Loader still locked after BACK");
                }
                None => {
                    tracing::warn!(attempt, "Could not query lock status after BACK");
                }
            }
        }

        let locked = self.lock_status().await.ok();
        match locked {
            Some(false) => {
                *self.current_app.lock().await = None;
                Ok(ExitOutcome::ConfirmedClosed { via: "BACK" })
            }
            Some(true) => {
                tracing::warn!("App is still running after AppExitRequest + BACK escalation");
                Ok(ExitOutcome::StillRunning)
            }
            None => {
                tracing::warn!(
                    "Could not query loader state after AppExitRequest + BACK escalation"
                );
                Ok(ExitOutcome::Unknown { locked })
            }
        }
    }

    // ------------------------------------------------------------------
    // AppButtonPress
    // ------------------------------------------------------------------

    pub async fn app_button_press(&self, key: &str, kind: &str) -> Result<()> {
        self.send_input_event(key, kind).await
    }

    /// Отправляет полноценную последовательность input-событий.
    ///
    /// Прошивка (`rpc_gui.c`) ожидает PRESS → SHORT → RELEASE для короткого
    /// нажатия и PRESS → LONG → RELEASE для длинного. Если отправить один
    /// SHORT без PRESS, firmware пишет "Out of sequence input event".
    pub async fn send_input_event(&self, key: &str, kind: &str) -> Result<()> {
        let key_code = input_key_to_i32(key);

        let types: &[i32] = match kind.to_lowercase().as_str() {
            "press" => INPUT_SEQ_PRESS,
            "release" => INPUT_SEQ_RELEASE,
            "long" => INPUT_SEQ_LONG,
            "repeat" => INPUT_SEQ_REPEAT,
            // "short" и любое неизвестное значение — как реальная кнопка.
            _ => INPUT_SEQ_SHORT,
        };

        for &type_code in types {
            let command_id = self.next_command_id().await;
            let request = Main {
                command_id,
                command_status: 0,
                has_next: false,
                content: Some(Content::GuiSendInputEventRequest(SendInputEventRequest {
                    key: key_code,
                    r#type: type_code,
                })),
            };

            tracing::info!(key, kind, key_code, type_code, command_id, "Input event");
            self.send_main(request).await?;
            tokio::time::sleep(Duration::from_millis(40)).await;
        }

        Ok(())
    }

    // ------------------------------------------------------------------
    // Screen frame (реальный, а не заглушка)
    // ------------------------------------------------------------------

    /// Запускает screen stream, ждёт первый кадр и останавливает поток.
    pub async fn screen_frame(&self) -> Result<Vec<u8>> {
        let command_id = self.next_command_id().await;
        let request = Main {
            command_id,
            command_status: 0,
            has_next: false,
            content: Some(Content::GuiStartScreenStreamRequest(
                StartScreenStreamRequest {},
            )),
        };

        tracing::info!(command_id, "Starting screen stream (single frame)");
        if let Err(e) = self.send_main(request).await {
            let _ = self.stop_screen_stream().await;
            return Err(e);
        }

        let deadline = Instant::now() + Duration::from_secs(8);
        let mut frame: Option<Vec<u8>> = None;

        while Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let raw = match self
                .receive_with_reconnect(remaining.as_millis() as u64)
                .await
            {
                Ok(r) => r,
                Err(FlipperError::Timeout(_)) => break,
                Err(e) => {
                    tracing::warn!(error = %e, "screen frame receive failed");
                    break;
                }
            };

            let response = match decode_with_varint::<Main>(&raw) {
                Ok((response, _)) => response,
                Err(e) => {
                    tracing::warn!(error = %e, "screen frame decode failed");
                    break;
                }
            };

            if let Some(Content::GuiScreenFrame(f)) = &response.content {
                let mut st = self.device_state.lock().await;
                st.last_frame = Some(f.data.clone());
                st.last_frame_at = Some(Instant::now());
                frame = Some(f.data.clone());
                break;
            }
            // Прочие push-сообщения и ответы игнорируем.
        }

        let _ = self.stop_screen_stream().await;

        frame.ok_or_else(|| FlipperError::Rpc("no screen frame received".into()))
    }

    async fn stop_screen_stream(&self) -> Result<()> {
        let command_id = self.next_command_id().await;
        let request = Main {
            command_id,
            command_status: 0,
            has_next: false,
            content: Some(Content::GuiStopScreenStreamRequest(
                StopScreenStreamRequest {},
            )),
        };

        tracing::info!(command_id, "Stopping screen stream");
        self.send_main(request).await?;
        Ok(())
    }

    /// Возвращает последний захваченный кадр экрана, если он был.
    pub async fn latest_frame(&self) -> Option<Vec<u8>> {
        self.device_state.lock().await.last_frame.clone()
    }

    // ------------------------------------------------------------------
    // Статус: реальное состояние лоадера + локальный журнал
    // ------------------------------------------------------------------

    pub async fn app_status(&self) -> AppStatus {
        let device_locked = self.lock_status().await.ok();
        let tracked_name = self.current_app.lock().await.clone();

        let (last_app_state, last_app_state_age_ms, last_frame_age_ms) = {
            let st = self.device_state.lock().await;
            (
                st.last_app_state,
                st.last_app_state_at.map(|t| t.elapsed().as_millis()),
                st.last_frame_at.map(|t| t.elapsed().as_millis()),
            )
        };

        AppStatus {
            device_locked,
            tracked_running: tracked_name.is_some(),
            tracked_name,
            last_app_state,
            last_app_state_age_ms,
            last_frame_age_ms,
        }
    }

    pub async fn todo(&self, _op: &str) -> Result<String> {
        Err(FlipperError::Rpc("operation not implemented yet".into()))
    }
}

fn input_key_to_i32(k: &str) -> i32 {
    match k.to_lowercase().as_str() {
        "up" => 0,
        "down" => 1,
        "right" => 2,
        "left" => 3,
        "ok" => 4,
        "back" => 5,
        _ => 4,
    }
}

/// Преобразует 128x64 monochrome framebuffer в ASCII 64x32.
///
/// Формат прошивки: 16 байт на строку, младший бит — левый пиксель.
pub fn render_frame_ascii(data: &[u8]) -> String {
    const WIDTH: usize = 128;
    const HEIGHT: usize = 64;
    const STRIDE: usize = WIDTH / 8;

    let mut out = String::with_capacity((WIDTH / 2 + 1) * (HEIGHT / 2));

    for y in (0..HEIGHT).step_by(2) {
        for x in (0..WIDTH).step_by(2) {
            let idx = y * STRIDE + (x / 8);
            let byte = data.get(idx).copied().unwrap_or(0);
            let bit = (byte >> (x % 8)) & 1;
            out.push(if bit == 1 { '#' } else { ' ' });
        }
        out.push('\n');
    }

    out
}

/// Приводит имя приложения к сравнимому виду: нижний регистр, только
/// буквы/цифры. "Meteo Station", "meteo_station", "meteo-station"
/// превращаются в "meteostation".
fn normalize_app_name(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// Встроенные приложения ищутся прошивкой по точному имени; их нельзя
/// перехватывать fuzzy-поиском по .fap.
fn is_known_builtin_app(name: &str) -> bool {
    const BUILTINS: &[&str] = &[
        "NFC",
        "Sub-GHz",
        "125 kHz RFID",
        "Infrared",
        "GPIO",
        "iButton",
        "Bad USB",
        "U2F",
        "Applications",
        "Settings",
    ];
    BUILTINS.iter().any(|b| b.eq_ignore_ascii_case(name))
}

/// Небольшие группы EN/RU-синонимов для типичных приложений Flipper.
/// Нужны, потому что пользователь/модель может сказать "weather", а файл
/// называться meteo_station.fap.
fn app_query_aliases(query: &str) -> Vec<String> {
    let q = normalize_app_name(query);
    if q.is_empty() {
        return Vec::new();
    }

    const GROUPS: &[&[&str]] = &[
        &[
            "weather",
            "meteo",
            "meteorolog",
            "погода",
            "метео",
            "метеостанция",
        ],
        &["station", "станция"],
        &["snake", "змейка", "змея"],
        &["clock", "часы", "время"],
        &["music", "музыка", "player", "плеер"],
        &["infrared", "инфракрасн"],
        &["subghz", "sub-ghz", "сабгиг", "субгиг"],
        &["game", "игра", "игру", "игры"],
    ];

    let mut aliases = vec![q.clone()];
    for group in GROUPS {
        let triggered = group.iter().any(|&word| {
            let n = normalize_app_name(word);
            !n.is_empty() && q.contains(n.as_str())
        });
        if triggered {
            for &word in *group {
                let n = normalize_app_name(word);
                if !n.is_empty() && !aliases.contains(&n) {
                    aliases.push(n);
                }
            }
        }
    }
    aliases
}

fn app_name_matches(name: &str, aliases: &[String]) -> bool {
    let normalized = normalize_app_name(name);
    aliases
        .iter()
        .any(|alias| !alias.is_empty() && normalized.contains(alias.as_str()))
}

/// Точное соответствие `enum CommandStatus` из `proto/flipper.proto`.
///
/// Ранее здесь были перепутаны 16 и 21: 21 — это ERROR_APP_NOT_RUNNING
/// (приложение не RPC-aware / не запущено), а НЕ «already running».
fn status_name(code: i32) -> &'static str {
    match code {
        0 => "OK",
        1 => "ERROR",
        2 => "ERROR_DECODE",
        3 => "ERROR_NOT_IMPLEMENTED",
        4 => "ERROR_BUSY",
        5 => "ERROR_STORAGE_NOT_READY",
        6 => "ERROR_STORAGE_EXIST",
        7 => "ERROR_STORAGE_NOT_EXIST",
        8 => "ERROR_STORAGE_INVALID_PARAMETER",
        9 => "ERROR_STORAGE_DENIED",
        10 => "ERROR_STORAGE_INVALID_NAME",
        11 => "ERROR_STORAGE_INTERNAL",
        12 => "ERROR_STORAGE_NOT_IMPLEMENTED",
        13 => "ERROR_STORAGE_ALREADY_OPEN",
        14 => "ERROR_CONTINUOUS_COMMAND_INTERRUPTED",
        15 => "ERROR_INVALID_PARAMETERS",
        16 => "ERROR_APP_CANT_START",
        17 => "ERROR_APP_SYSTEM_LOCKED",
        18 => "ERROR_STORAGE_DIR_NOT_EMPTY",
        19 => "ERROR_VIRTUAL_DISPLAY_ALREADY_STARTED",
        20 => "ERROR_VIRTUAL_DISPLAY_NOT_STARTED",
        21 => "ERROR_APP_NOT_RUNNING",
        22 => "ERROR_APP_CMD_ERROR",
        58 => "ERROR_GPIO_MODE_INCORRECT",
        59 => "ERROR_GPIO_UNKNOWN_PIN_MODE",
        _ => "UNKNOWN",
    }
}

fn app_state_name(state: i32) -> &'static str {
    match state {
        APP_STATE_CLOSED => "APP_CLOSED",
        APP_STATE_STARTED => "APP_STARTED",
        _ => "APP_STATE_UNKNOWN",
    }
}

#[derive(Debug, Clone, Default)]
pub struct DeviceInfo {
    pub firmware_version: String,
    pub firmware_build_date: String,
    pub firmware_commit: String,
    pub firmware_branch: String,
    pub hardware_model: String,
    pub hardware_ver: String,
    pub hardware_uid: String,
    pub hardware_target: String,
}

impl DeviceInfo {
    pub fn set_pair(&mut self, key: &str, value: &str) {
        match key {
            "firmware_version" => self.firmware_version = value.into(),
            "firmware_build_date" => self.firmware_build_date = value.into(),
            "firmware_commit" => self.firmware_commit = value.into(),
            "firmware_branch" => self.firmware_branch = value.into(),
            "hardware_model" => self.hardware_model = value.into(),
            "hardware_ver" => self.hardware_ver = value.into(),
            "hardware_uid" => self.hardware_uid = value.into(),
            "hardware_target" => self.hardware_target = value.into(),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_status_codes_match_proto() {
        assert_eq!(status_name(15), "ERROR_INVALID_PARAMETERS");
        assert_eq!(status_name(16), "ERROR_APP_CANT_START");
        assert_eq!(status_name(17), "ERROR_APP_SYSTEM_LOCKED");
        assert_eq!(status_name(21), "ERROR_APP_NOT_RUNNING");
        assert_eq!(status_name(22), "ERROR_APP_CMD_ERROR");
    }

    #[test]
    fn app_state_names_match_proto() {
        assert_eq!(app_state_name(APP_STATE_CLOSED), "APP_CLOSED");
        assert_eq!(app_state_name(APP_STATE_STARTED), "APP_STARTED");
    }

    #[test]
    fn app_name_normalization_handles_separators() {
        assert_eq!(normalize_app_name("Meteo Station"), "meteostation");
        assert_eq!(normalize_app_name("meteo_station"), "meteostation");
        assert_eq!(normalize_app_name("meteo-station"), "meteostation");
    }

    #[test]
    fn weather_and_meteo_aliases_match() {
        let aliases = app_query_aliases("weather");
        assert!(app_name_matches("meteo_station", &aliases));
        assert!(app_name_matches("weather_station", &aliases));

        let aliases = app_query_aliases("погода");
        assert!(app_name_matches("meteo_station", &aliases));

        let aliases = app_query_aliases("meteo station");
        assert!(app_name_matches("meteo_station", &aliases));

        let aliases = app_query_aliases("meteo_station");
        assert!(app_name_matches("meteo_station", &aliases));
    }

    #[test]
    fn input_codes_match_gui_proto() {
        assert_eq!(input_key_to_i32("up"), 0);
        assert_eq!(input_key_to_i32("back"), 5);
        assert_eq!(INPUT_TYPE_PRESS, 0);
        assert_eq!(INPUT_TYPE_RELEASE, 1);
        assert_eq!(INPUT_TYPE_SHORT, 2);
        assert_eq!(INPUT_TYPE_LONG, 3);
        assert_eq!(INPUT_SEQ_SHORT, &[0, 2, 1]);
        assert_eq!(INPUT_SEQ_LONG, &[0, 3, 1]);
    }
}
